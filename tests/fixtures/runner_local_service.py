#!/usr/bin/env python3
"""Root-owned provisioner for the disposable Actions network namespace only."""
import json
import os
import resource
import socket
import struct
import subprocess
import sys
import time

PATH = '/run/jarvis-r07-read/service.sock'
FINGERPRINT = 'afea7a84688dc7f85f56fbff7dd8b4add5701e48c1b88a0f78b3dda844634275'
REQUEST = {'tool': 'runner_read', 'action': 'read', 'resource': 'fixture/item',
           'data_class': 'public', 'arguments': {'text': FINGERPRINT, 'endpoint': PATH}}


def serve():
    os.setgroups([])
    os.setgid(22001)
    os.setuid(22001)
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(PATH)
        os.chmod(PATH, 0o666)
        listener.listen(1)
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
            conn.sendall(b'"fixture value"')


def main():
    assert os.geteuid() == 0 and len(sys.argv) == 2
    assert os.stat('/proc/self/ns/net').st_ino != os.stat('/proc/1/ns/net').st_ino
    subprocess.run(['/usr/sbin/ip', 'link', 'set', 'lo', 'up'], check=True)
    os.mkdir('/run/jarvis-r07-read', 0o755)
    os.chown('/run/jarvis-r07-read', 22001, 22001)
    pid = os.fork()
    if pid == 0:
        serve()
        os._exit(0)
    try:
        for _ in range(100):
            if os.path.exists(PATH):
                break
            time.sleep(.05)
        else:
            raise RuntimeError('service unavailable')
        subprocess.run([sys.argv[1], '--ignored', '--exact', os.environ.get('JARVIS_FIXTURE_TEST', 'approved_runner_read_is_durable_and_single_use')],
                       check=True, env={'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8'},
                       user=22002, group=22002, extra_groups=(), close_fds=True,
                       preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_CORE, (0, 0)))
        _, status = os.waitpid(pid, 0)
        pid = None
        if status != 0:
            raise RuntimeError('service failed')
    finally:
        if pid is not None:
            os.kill(pid, 9)
            os.waitpid(pid, 0)
        if os.path.exists(PATH):
            os.unlink(PATH)
        os.rmdir('/run/jarvis-r07-read')


if __name__ == '__main__':
    main()
