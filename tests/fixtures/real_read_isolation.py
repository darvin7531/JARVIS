#!/usr/bin/env python3
"""Disposable CI-only isolation experiment, not a product adapter."""
import json
import os
import resource
import shutil
import socket
import struct
import subprocess
import sys
import tempfile

SERVICE_UID = 22001
EXECUTOR_UID = 22002
SERVICE = 'ci-loopback-read-v1'
OPERATION = {'service': SERVICE, 'tool': 'read', 'resource': 'fixture/item'}


def peer(sock):
    return struct.unpack('3i', sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]


def drop(uid):
    os.setgroups([])
    os.setgid(uid)
    os.setuid(uid)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def service(listener):
    drop(SERVICE_UID)
    for _ in range(2):
        conn, _ = listener.accept()
        with conn:
            if peer(conn) != EXECUTOR_UID:
                continue
            request = json.loads(conn.recv(4096))
            if request == OPERATION:
                conn.sendall(b'fixture value')
            else:
                conn.sendall(b'denied')


def executor(path):
    assert os.getuid() == EXECUTOR_UID and os.getgroups() == []
    assert resource.getrlimit(resource.RLIMIT_CORE) == (0, 0)
    assert os.environ == {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8'}
    # No inherited descriptor other than standard streams.
    assert all(not os.path.exists('/proc/self/fd/' + str(n)) for n in range(3, 256))
    for operation, expected in ((OPERATION, b'fixture value'),
                                ({**OPERATION, 'service': 'other'}, b'denied')):
        with socket.socket(socket.AF_UNIX) as conn:
            conn.connect(path)
            if peer(conn) != SERVICE_UID:
                raise RuntimeError('unexpected service identity')
            conn.sendall(json.dumps(operation).encode())
            assert conn.recv(4096) == expected


def main():
    if len(sys.argv) > 1:
        executor(sys.argv[1])
        return
    assert os.geteuid() == 0
    assert os.stat('/proc/self/ns/net').st_ino != os.stat('/proc/1/ns/net').st_ino
    subprocess.run(['/usr/sbin/ip', 'link', 'set', 'lo', 'up'], check=True)
    # sysfs remains mounted in the host network namespace; procfs follows this process.
    with open('/proc/self/net/dev') as netdev:
        links = [line[:line.index(':')].strip() for line in list(netdev)[2:]]
    assert links == ['lo'], links
    with tempfile.TemporaryDirectory(prefix='jarvis-read-', dir='/run') as directory:
        os.chmod(directory, 0o755)
        script = directory + '/executor.py'
        shutil.copyfile(__file__, script)
        os.chmod(script, 0o644)
        path = directory + '/service.sock'
        os.chown(directory, SERVICE_UID, -1)
        os.seteuid(SERVICE_UID)
        try:
            listener = socket.socket(socket.AF_UNIX)
            listener.bind(path)
            os.chmod(path, 0o666)
            listener.listen(2)
        finally:
            os.seteuid(0)
            os.chown(directory, 0, -1)
        with listener:
            pid = os.fork()
            if pid == 0:
                try:
                    service(listener)
                except BaseException:
                    os._exit(1)
                os._exit(0)
            listener.close()
            try:
                subprocess.run([sys.executable, script, path],
                               check=True, env={'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8'},
                               user=EXECUTOR_UID, group=EXECUTOR_UID,
                               extra_groups=(), close_fds=True,
                               preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_CORE, (0, 0)))
                _, status = os.waitpid(pid, 0)
                pid = None
                assert status == 0
            finally:
                if pid is not None:
                    os.kill(pid, 9)
                    os.waitpid(pid, 0)


if __name__ == '__main__':
    main()
