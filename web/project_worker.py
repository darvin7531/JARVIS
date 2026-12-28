"""Serial project socket supervisor. Never log source, requests or tool output."""
import asyncio
import ctypes
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys

sys.path.insert(0, '/opt/web')
from project_bridge import SOCKET
from stdio_bridge import encode

ROOT = Path('/project')


async def respond(conn, jobs):
    reader, writer = await asyncio.open_unix_connection(sock=conn, limit=65536)
    try:
        try:
            async with asyncio.timeout(2):
                line = await reader.readuntil(b'\n')
            request = json.loads(line.decode(), object_pairs_hook=_unique)
            if type(request) is not dict or set(request) != {'tool', 'arguments'}:
                raise ValueError()
            tool, args = request['tool'], request['arguments']
            if type(tool) is not str or type(args) is not dict:
                raise ValueError()
            if tool.startswith(('file_', 'git_')):
                result = operate(ROOT, tool, args)
            else:
                result = encode(await jobs.dispatch(ROOT, tool, args)).decode()
            reply = encode({'result': result})
            if len(result.encode()) > 65536 or len(reply) > 262144:
                raise ValueError()
        except (ValueError, RecursionError, asyncio.LimitOverrunError, OSError, subprocess.SubprocessError):
            reply = b'{"error":"project_failed"}'
        async with asyncio.timeout(2):
            writer.write(reply + b'\n')
            await writer.drain()
    finally:
        writer.close()


async def serve():
    os.umask(0o177)
    # Hide the supervisor's memory and open descriptors from same-UID interpreters.
    if os.getpid() != 1 or os.getuid() != 10001 or ctypes.CDLL(None).prctl(4, 0, 0, 0, 0):
        raise SystemExit('Requires a private project container and PR_SET_DUMPABLE=0')
    loop = asyncio.get_running_loop()
    loop.add_signal_handler(signal.SIGTERM, asyncio.current_task().cancel)
    jobs = Jobs()
    with socket.socket(socket.AF_UNIX) as server:
        SOCKET.unlink(missing_ok=True)
        server.bind(str(SOCKET))
        os.umask(0o077)
        server.listen(4)
        server.setblocking(False)
        try:
            while True:
                conn, _ = await loop.sock_accept(server)
                try:
                    await respond(conn, jobs)
                except (OSError, asyncio.IncompleteReadError):
                    pass  # Includes the connect-only health probe.
        finally:
            server.close()
            SOCKET.unlink(missing_ok=True)
            await jobs.close()


if __name__ == '__main__':
    if sys.argv[1:] == ['health']:
        with socket.socket(socket.AF_UNIX) as probe:
            probe.settimeout(1)
            probe.connect(str(SOCKET))
    else:
        from mcp_remote import _unique
        from project_files import operate
        from project_jobs import Jobs
        try:
            asyncio.run(serve())
        except asyncio.CancelledError:
            pass
