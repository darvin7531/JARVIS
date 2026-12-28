"""One read-only interpreter at a time, with bounded in-memory output."""
import asyncio
import errno
import fcntl
import secrets
import signal
import termios

import seccomp
from stdio_worker import sandbox

COMMANDS = {
    'python': ['/usr/bin/python3', '-ISBu', '-'],
    'node': ['/usr/bin/node', '--max-old-space-size=64', '-'],
    'sh': ['/bin/sh', '-s'],
}
OUTPUT = 8192
HISTORY = 8
policy = sandbox()
# A read-only filesystem descriptor still supports mutating ioctls. Keep libuv's nonblocking setup.
extra = seccomp.SyscallFilter(defaction=seccomp.ALLOW)
extra.add_rule(seccomp.ERRNO(errno.ENOTTY), 'ioctl', seccomp.Arg(1, seccomp.NE, termios.FIONBIO))
# F_SETOWN and leases can signal another process indirectly. Keep dup and fd/flags operations only.
extra.add_rule(seccomp.ERRNO(errno.EPERM), 'fcntl', seccomp.Arg(1, seccomp.GT, fcntl.F_SETFL))


def restrict():
    extra.load()
    policy.load()


class Job:
    def __init__(self, process, runtime, seconds):
        self.process = process
        self.runtime = runtime
        self.output = bytearray()
        self.status = 'running'
        self.task = asyncio.create_task(self.capture())
        # The worker may be inside a synchronous Git call when the deadline expires.
        signal.signal(signal.SIGALRM, self.timeout)
        signal.alarm(seconds)

    def timeout(self, *_):
        self.kill('timeout')

    def kill(self, reason):
        if self.status != 'running':
            return
        if self.process.returncode is None:
            self.status = reason
            try:
                self.process.kill()
            except ProcessLookupError:
                pass
        elif reason == 'overflow':
            self.status = reason

    async def capture(self):
        try:
            while chunk := await self.process.stdout.read(OUTPUT + 1):
                room = OUTPUT - len(self.output)
                self.output.extend(chunk[:room])
                if len(chunk) > room:
                    self.kill('overflow')
            await self.process.wait()
            if self.status == 'running':
                self.status = 'exited'
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, signal.SIG_IGN)

    def summary(self):
        return dict(runtime=self.runtime, status=self.status,
                    exit=None if self.status == 'running' else self.process.returncode)

    def result(self):
        return dict(self.summary(), output=self.output.decode(errors='replace'))


class Jobs:
    def __init__(self):
        self.active = None
        self.history = {}

    async def close(self):
        if self.active:
            self.active.kill('stopped')
            await self.active.task

    async def dispatch(self, root, tool, args):
        if tool == 'process_list' and not args:
            return [dict(id=key, **job.summary()) for key, job in self.history.items()]
        if tool in ('process_output', 'process_stop') and set(args) == {'id'}:
            key = args['id']
            if type(key) is not str or key not in self.history:
                raise ValueError()
            job = self.history[key]
            if tool == 'process_stop':
                job.kill('stopped')
                await asyncio.shield(job.task)
                return dict(id=key, **job.summary())
            if job.status != 'running':
                await asyncio.shield(job.task)
            return dict(id=key, **job.result())
        if (tool not in ('terminal_run', 'process_start') or set(args) != {'runtime', 'source'}
                or self.active and not self.active.task.done()):
            raise ValueError()
        runtime, source = args['runtime'], args['source']
        if (type(runtime) is not str or runtime not in COMMANDS or type(source) is not str
                or not source.strip() or '\0' in source):
            raise ValueError()
        data = source.encode()
        proc = await asyncio.create_subprocess_exec(*COMMANDS[runtime], cwd=root,
            env={'LANG': 'C.UTF-8', 'PATH': '/usr/bin:/bin'}, start_new_session=True,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT, preexec_fn=restrict, limit=OUTPUT)
        job = self.active = Job(proc, runtime, 6 if tool == 'terminal_run' else 30)
        proc.stdin.write(data)
        proc.stdin.close()
        if tool == 'terminal_run':
            await asyncio.shield(job.task)
            self.active = None
            return job.result()
        if len(self.history) == HISTORY:
            del self.history[next(iter(self.history))]
        key = secrets.token_hex(16)
        self.history[key] = job
        return dict(id=key, **job.summary())
