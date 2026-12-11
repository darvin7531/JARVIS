#!/usr/bin/env python3
"""Root-owned provisioner for the disposable Actions network namespace only."""
import json
import os
import resource
import socket
import struct
import subprocess
import sys

PATH = '/run/jarvis-r07-read/service.sock'
OPERATION_ID = 'afea7a84688dc7f85f56fbff7dd8b4add5701e48c1b88a0f78b3dda844634275'
REQUEST = {'tool': 'runner_read', 'action': 'read', 'resource': 'fixture/item',
           'data_class': 'public', 'arguments': {'text': OPERATION_ID, 'endpoint': PATH}}


def serve(listener, ready):
    os.chroot("/empty")
    os.chdir("/")
    os.setgroups([])
    os.setgid(22001)
    os.setuid(22001)
    with listener:
        listener.listen(1)
        os.write(ready, b'1')
        os.close(ready)
        for attempt in range(4):
            conn, _ = listener.accept()
            with conn:
                _, uid, _ = struct.unpack('3i', conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                if uid != 22002:
                    raise RuntimeError('unexpected client')
                data = bytearray()
                while len(data) <= 4096:
                    chunk = conn.recv(4097 - len(data))
                    if not chunk:
                        break
                    data.extend(chunk)
                if len(data) > 4096 or json.loads(data) != REQUEST:
                    raise RuntimeError('unexpected operation')
                if attempt == 3:
                    return
                conn.sendall(b'"fixture value"')


def main():
    assert os.geteuid() == 0 and os.getpid() == 1
    assert os.stat('/proc/self/ns/net').st_ino != os.stat('/proc/1/ns/net').st_ino
    subprocess.run(['/usr/sbin/ip', 'link', 'set', 'lo', 'up'], check=True)
    jail = sys.argv[1]
    subprocess.run(['mount', '-t', 'proc', '-o', 'ro,nosuid,nodev,noexec,subset=pid', 'proc', jail + '/proc'], check=True)
    os.chroot(jail)
    os.chdir('/')
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    directory = os.path.dirname(PATH)
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(PATH)
    os.chown(PATH, 0, 22002)
    os.chmod(PATH, 0o660)
    read_fd, write_fd = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(read_fd)
        serve(listener, write_fd)
        os._exit(0)
    listener.close()
    os.close(write_fd)
    if os.read(read_fd, 1) != b'1':
        raise RuntimeError('service unavailable')
    os.close(read_fd)

    def check(binary, name, valid=True):
        result = subprocess.run([binary, '--ignored', '--exact', name, '--nocapture'],
                                capture_output=True, timeout=30, input=b'',
                                env={'VALID': str(int(valid))}, user=22002, group=22002,
                                extra_groups=(), close_fds=True)
        if result.returncode or b'1 passed' not in result.stdout:
            raise RuntimeError((name, result.stdout, result.stderr))
        print(name, valid, 'passed', flush=True)

    auth = 'tool_policy::tests::runner_service_auth'
    os.chmod(directory, 0o775)
    check('/check', auth, False)
    os.chmod(directory, 0o755)
    os.chmod(PATH, 0o666)
    check('/check', auth, False)
    os.chmod(PATH, 0o660)
    check('/check', auth)
    check('/test', 'approved_runner_read_is_durable_and_single_use')
    check('/test', 'agent_verifies_approved_runner_read')
    check('/test', 'disconnected_read_stays_pending')
    if os.waitpid(pid, 0)[1] != 0:
        raise RuntimeError('service failed')


if __name__ == '__main__':
    main()
