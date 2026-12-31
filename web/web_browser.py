"""One public page. No browser profile, model, or permission to follow links."""
import asyncio
import os
from pathlib import Path

import aiohttp

SOCKET = Path(os.environ.get('JARVIS_BROWSER_SOCKET', '/run/browser/worker.sock'))
LIMIT = 768 * 1024


def available():
    return SOCKET.is_socket()


def validate(url):
    from research import address
    return address(url)


async def render(url, body, limit):
    from mcp_remote import _read
    if not available() or validate(url) != url or len(body.encode()) > min(limit, LIMIT):
        raise ValueError('invalid_source')
    try:
        async with asyncio.timeout(18), aiohttp.ClientSession(
                connector=aiohttp.UnixConnector(path=str(SOCKET)), auto_decompress=False) as session:
            async with session.post('http://localhost/render', json=dict(url=url, html=body),
                                    allow_redirects=False) as response:
                if response.status != 200 or response.content_type != 'text/html':
                    raise ValueError('remote_failed')
                return (await _read(response, min(limit, LIMIT))).decode()
    except (OSError, aiohttp.ClientError, ValueError):
        raise ValueError('remote_failed') from None


async def read(url):
    from mcp_remote import document
    from research import extract
    if not available() or validate(url) != url:
        raise ValueError('invalid_source')
    actual, mime, body = await document(url, LIMIT)
    if actual != url:
        raise ValueError('invalid_source')
    title, excerpt, clipped = extract(body, mime, '')
    return '\n'.join(part for part in (title, excerpt, '…' if clipped else '') if part)
