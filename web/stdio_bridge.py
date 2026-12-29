"""Panel-side client. Never import or launch a package in the panel."""
import asyncio
import json

SOCKET = '/run/stdio/worker.sock'
LIMIT = 512 * 1024
REQUEST = 2 * LIMIT


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, sort_keys=True,
                      separators=(',', ':')).encode()


async def stdio(package: dict, call=None) -> list[dict] | str:
    try:
        body = encode({'package': package, 'call': call})
        if len(body) > REQUEST:
            raise ValueError()
        async with asyncio.timeout(10):
            reader, writer = await asyncio.open_unix_connection(SOCKET, limit=LIMIT)
            try:
                writer.write(body + b'\n')
                await writer.drain()
                reply = json.loads((await reader.readuntil(b'\n')).decode())
                if not isinstance(reply, list if call is None else str):
                    raise ValueError()
                return reply
            finally:
                writer.close()
    except (OSError, ValueError, TypeError, RecursionError, asyncio.IncompleteReadError,
            asyncio.LimitOverrunError):
        raise ValueError('stdio_failed') from None
