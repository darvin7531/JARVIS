"""One public page. No browser profile, model, or permission to follow links."""
import asyncio
import os
import re
import socket
from pathlib import Path

import aiohttp

SOCKET = Path(os.environ.get('JARVIS_BROWSER_SOCKET', '/run/browser/worker.sock'))
LIMIT = 768 * 1024


class PageUnavailable(ValueError):
    """The metered public read completed without a usable excerpt."""


def needs_tab(goal):
    # A routing hint, never permission to fetch or share a page.
    return bool(re.search(
        r'\b(?:личн\w*\s+кабинет\w*|мо(?:й|[её]м|его|ему)\s+(?:аккаунт|профил|кабинет)\w*|'
        r'после\s+(?:входа|авторизации)|с\s+авторизацией|my\s+(?:account|dashboard|profile)|logged[ -]in)\b',
        goal, re.I))


def available():
    try:
        with socket.socket(socket.AF_UNIX) as probe:
            probe.setblocking(False)
            return probe.connect_ex(str(SOCKET)) == 0
    except OSError:
        return False


def validate(url):
    from research import address
    return address(url)


async def render(url, body, limit):
    from mcp_remote import _read
    if validate(url) != url or len(body.encode()) > min(limit, LIMIT):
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


async def document(url, limit):
    from mcp_remote import document as fetch
    if not available():
        raise ValueError('disabled')
    if validate(url) != url:
        raise ValueError('invalid_source')
    actual, mime, body = await fetch(url, limit)
    if mime == 'text/html':
        body = await render(actual, body, limit)
    return actual, mime, body


async def read(url):
    from research import extract
    _, mime, body = await document(url, LIMIT)
    title, excerpt, clipped = extract(body, mime, '')
    return '\n'.join(part for part in (title, excerpt, '…' if clipped else '') if part)
