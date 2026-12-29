"""One call over the project socket. Never execute a fallback on the panel host."""
import asyncio
import json
from pathlib import Path

from stdio_bridge import encode

SOCKET = Path('/run/project/worker.sock')


async def project(tool, arguments):
    payload = encode(dict(tool=tool, arguments=arguments))
    if len(payload) > 65536:
        raise ValueError('too_large')
    try:
        async with asyncio.timeout(18):
            reader, writer = await asyncio.open_unix_connection(SOCKET, limit=262144)
            try:
                writer.write(payload + b'\n')
                await writer.drain()
                reply = json.loads(await reader.readuntil(b'\n'))
                if type(reply) is dict and set(reply) == {'result'} and type(reply['result']) is str:
                    return reply['result']
            finally:
                writer.close()
    except (OSError, ValueError, RecursionError, asyncio.IncompleteReadError, asyncio.LimitOverrunError):
        raise ValueError('project_unknown') from None
    raise ValueError('project_failed')
