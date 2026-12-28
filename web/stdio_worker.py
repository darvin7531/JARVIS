"""Single-threaded supervisor for one disposable stdio server at a time."""
import ctypes
import errno
import json
import os
from pathlib import Path
import re
import secrets
import select
import signal
import socket
import subprocess
import sys
import tempfile

import seccomp

sys.path.insert(0, '/opt/web')
from stdio_bridge import LIMIT, REQUEST, SOCKET, encode

COMMANDS = {
    'server.py': ['/usr/bin/python3', '-SEBu', 'server.py'],
    'server.js': ['/usr/bin/node', '--max-old-space-size=96', 'server.js'],
}


def sandbox():
    # Same UID as the supervisor: deny signals, ptrace, socket creation and
    # filesystem mutation, even across exec. Only threads may be created.
    policy = seccomp.SyscallFilter(defaction=seccomp.ERRNO(errno.EPERM))
    for name in '''read write readv writev pread64 close close_range fstat newfstatat stat lstat
            statx statfs fstatfs access faccessat faccessat2 lseek readlink readlinkat getdents64
            dup dup2 dup3 fcntl ioctl pipe pipe2 poll ppoll select pselect6 epoll_create1 epoll_ctl
            epoll_wait epoll_pwait epoll_pwait2 eventfd2 futex set_robust_list set_tid_address
            mmap munmap mprotect mremap madvise brk arch_prctl rseq rt_sigaction rt_sigprocmask
            rt_sigreturn sigaltstack restart_syscall getrandom getcwd chdir fchdir getpid getppid
            gettid getuid geteuid getgid getegid getresuid getresgid getgroups getrlimit getrusage uname sysinfo
            sched_getaffinity sched_yield clock_gettime clock_getres gettimeofday time nanosleep
            clock_nanosleep execve exit exit_group'''.split():
        policy.add_rule(seccomp.ALLOW, name)
    for name, arg in [('open', 1), ('openat', 2)]:
        mask = os.O_ACCMODE | os.O_CREAT | os.O_TRUNC | os.O_APPEND
        policy.add_rule(seccomp.ALLOW, name, seccomp.Arg(arg, seccomp.MASKED_EQ, mask, 0))
    policy.add_rule(seccomp.ALLOW, 'prlimit64', seccomp.Arg(0, seccomp.EQ, 0))
    for operation in (15, 16):  # PR_SET_NAME, PR_GET_NAME
        policy.add_rule(seccomp.ALLOW, 'prctl', seccomp.Arg(0, seccomp.EQ, operation))
    # Node needs pthreads. Make glibc fall back to clone, where we can check CLONE_THREAD.
    policy.add_rule(seccomp.ERRNO(errno.ENOSYS), 'clone3')
    policy.add_rule(seccomp.ALLOW, 'clone', seccomp.Arg(0, seccomp.MASKED_EQ, 0x10000, 0x10000))
    return policy


def protocol(proc, conn, call):
    def send(method, params):
        message = {'jsonrpc': '2.0', 'method': method, 'params': params}
        if method != 'notifications/initialized':
            message['id'] = secrets.token_hex(16)
        if select.select([conn], [], [], 0)[0]:
            raise ValueError()  # Disconnected panel or unexpected second request.
        proc.stdin.write(encode(message) + b'\n')
        proc.stdin.flush()
        if 'id' not in message:
            return
        remaining = LIMIT
        while remaining:
            line = proc.stdout.readline(remaining + 1)
            if not line.endswith(b'\n') or len(line) > remaining:
                raise ValueError()
            remaining -= len(line)
            result = _reply(line.decode(), message['id'])
            if result is not None:
                return result
        raise ValueError()

    info = send('initialize', {'protocolVersion': _VERSIONS[0], 'capabilities': {},
                               'clientInfo': {'name': 'JARVIS', 'version': '17'}})
    if info['protocolVersion'] not in _VERSIONS or not isinstance(info['capabilities']['tools'], dict):
        raise ValueError()
    send('notifications/initialized', {})
    tools, cursors = {}, set()
    params = {}
    while True:
        page = send('tools/list', params)
        if not isinstance(page['tools'], list):
            raise ValueError()
        for item in page['tools']:
            name, description, schema = item['name'], item.get('description', ''), item['inputSchema']
            if (not isinstance(name, str) or not name or len(name) > 128 or name in tools
                    or not isinstance(description, str) or not isinstance(schema, dict)
                    or schema.get('type') != 'object' or len(tools) >= 128):
                raise ValueError()
            tools[name] = dict(name=name, description=description, inputSchema=schema)
        if 'nextCursor' not in page:
            break
        cursor = page['nextCursor']
        if not isinstance(cursor, str) or not cursor or cursor in cursors or len(cursors) >= 7:
            raise ValueError()
        cursors.add(cursor)
        params = {'cursor': cursor}
    discovered = list(tools.values())
    if len(encode(discovered)) > LIMIT:
        raise ValueError()
    if call is None:
        return discovered
    if encode(tools[call['name']]) != encode(call['tool']):
        raise ValueError()
    result = send('tools/call', {'name': call['name'], 'arguments': call['arguments']})
    if result.get('isError', False) is not False or not isinstance(result['content'], list):
        raise ValueError()
    parts = []
    for block in result['content']:
        if block['type'] != 'text' or not isinstance(block['text'], str):
            raise ValueError()
        parts.append(block['text'])
    text = '\n'.join(parts)
    if not parts or len(text.encode()) > 65536:
        raise ValueError()
    return text


def run(conn, package, call):
    entry, files = package['entry'], package['files']
    if (set(package) != {'entry', 'files'} or entry not in COMMANDS or not isinstance(files, dict)
            or entry not in files or len(files) > 48 or len(encode(package)) > LIMIT):
        raise ValueError()
    if call is not None and (set(call) != {'name', 'arguments', 'tool'}
            or not isinstance(call['arguments'], dict) or len(encode(call['arguments'])) > 16384):
        raise ValueError()
    with tempfile.TemporaryDirectory(dir='/tmp') as folder:
        for name, text in files.items():
            if (not re.fullmatch(r'[A-Za-z0-9._-]{1,128}', name) or name in ('.', '..')
                    or not isinstance(text, str) or '\x00' in text):
                raise ValueError()
            (Path(folder) / name).write_bytes(text.encode())
        with subprocess.Popen(COMMANDS[entry], cwd=folder, env={'LANG': 'C.UTF-8', 'PATH': '/usr/bin:/bin'},
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                start_new_session=True, preexec_fn=policy.load) as proc:
            try:
                signal.alarm(6)
                return protocol(proc, conn, call)
            finally:
                signal.alarm(0)
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait(timeout=1)


def timeout(*_):
    raise TimeoutError()


def serve():
    os.umask(0o077)
    signal.signal(signal.SIGALRM, timeout)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    # Hide supervisor descriptors and memory from the same-UID interpreter via /proc.
    if os.getpid() != 1 or not os.getuid() or ctypes.CDLL(None).prctl(4, 0, 0, 0, 0):
        raise SystemExit('Requires a private container and PR_SET_DUMPABLE=0')
    with socket.socket(socket.AF_UNIX) as server:
        Path(SOCKET).unlink(missing_ok=True)
        server.bind(SOCKET)
        server.listen(1)
        while True:
            conn, _ = server.accept()
            with conn:
                try:
                    conn.settimeout(1)
                    signal.alarm(2)  # A per-read timeout alone permits an endless trickle.
                    try:
                        with conn.makefile('rb') as stream:
                            line = stream.readline(REQUEST + 1)
                    finally:
                        signal.alarm(0)
                    if not line.endswith(b'\n'):
                        continue
                    request = json.loads(line.decode(), object_pairs_hook=_unique)
                    if set(request) != {'package', 'call'}:
                        continue
                    reply = encode(run(conn, **request))
                    if len(reply) <= LIMIT:
                        conn.sendall(reply + b'\n')
                except (OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError,
                        subprocess.SubprocessError):
                    continue  # Fail closed without logging package data or arguments.


if __name__ == '__main__':
    if sys.argv[1:] == ['health']:
        with socket.socket(socket.AF_UNIX) as probe:
            probe.settimeout(1)
            probe.connect(SOCKET)
    else:
        from mcp_remote import _reply, _unique, _VERSIONS
        policy = sandbox()
        serve()
