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
    os.setgroups([])
    os.setgid(22001)
    os.setuid(22001)
    try:
        os.unlink(PATH)
        raise RuntimeError('service UID can replace socket')
    except PermissionError:
        pass
    with listener:
        listener.listen(1)
        os.write(ready, b'1')
        os.close(ready)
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
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(PATH)
    os.chmod(PATH, 0o666)
    read_fd, write_fd = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(read_fd)
        serve(listener, write_fd)
        os._exit(0)
    listener.close()
    os.close(write_fd)
    try:
        if os.read(read_fd, 1) != b'1':
            raise RuntimeError('service unavailable')
        os.close(read_fd)
        def check(valid):
            result = subprocess.run([sys.argv[1], '--ignored', '--exact', 'tool_policy::tests::runner_service_auth'],
                                    check=True, capture_output=True, text=True,
                                    env={'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8', 'VALID': str(valid)},
                                    user=22002, group=22002, extra_groups=(), close_fds=True,
                                    preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_CORE, (0, 0)))
            assert '1 passed' in result.stdout, result.stdout
        os.chmod('/run/jarvis-r07-read', 0o777)
        check(0)
        os.chmod('/run/jarvis-r07-read', 0o755)
        os.chmod(PATH, 0o622)
        check(0)
        os.chmod(PATH, 0o666)
        check(1)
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
