"""One bounded, origin-pinned HTTPS operation per fetch, token exchange or MCP session."""
import asyncio
from contextlib import asynccontextmanager, AsyncExitStack
from ipaddress import ip_address, ip_network
import json
import re
import secrets
import socket
import ssl
from urllib.parse import urlencode, urljoin, urlsplit

import aiohttp
from aiohttp.resolver import ThreadedResolver

import web_browser


_WIRE = 512 * 1024
_VERSIONS = ('2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05')
_LABEL = re.compile(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?')


def validate_url(url: str) -> str:
    # DNS is checked at connection time, not when an owner saves settings.
    try:
        if (not isinstance(url, str) or len(url) > 4096 or not url.isascii()
                or not url.isprintable() or any(c in url for c in ' ?#\\')):
            raise ValueError()
        site = urlsplit(url)
        host = site.hostname
        if (site.scheme != 'https' or not host or len(host) > 253 or '.' not in host
                or not all(_LABEL.fullmatch(label) for label in host.split('.'))
                or not host.rsplit('.', 1)[1].isalpha()
                or host.endswith(('.localhost', '.local', '.internal', '.home.arpa', '.onion'))
                or site.username is not None or '[' in site.netloc or site.netloc.endswith(':')
                or site.port == 0):
            raise ValueError()
        port = f':{site.port}' if site.port not in (None, 443) else ''
        return f'https://{host}{port}{site.path or "/"}'
    except ValueError:
        raise ValueError('invalid_url') from None


def _public(address):
    ip = ip_address(address)
    if not ip.is_global or ip.is_multicast or ip.is_reserved:
        return False
    # Exclude transition and special-use ranges also on older Python 3.12 releases.
    if ip.version == 4:
        return ip not in ip_network('192.0.0.0/24') and ip not in ip_network('192.88.99.0/24')
    return (ip in ip_network('2000::/3') and ip not in ip_network('2001::/23')
            and ip not in ip_network('2002::/16') and ip not in ip_network('3fff::/20'))


class _Pinned(ThreadedResolver):
    async def resolve(self, host, port=0, family=socket.AF_UNSPEC):
        answers = await super().resolve(host, port, family)
        if not answers or not all(_public(answer['host']) for answer in answers):
            raise ValueError()
        return answers


class ToolReportedError(ValueError):
    """The peer returned a correlated isError result. Never expose its diagnostics."""


@asynccontextmanager
async def _session(url, headers):
    try:
        url = validate_url(url)
        for name, value in headers.items():
            if (not re.fullmatch('[A-Za-z0-9-]+', name) or not value.isascii() or not value.isprintable()
                    or name.lower() in {'host', 'transfer-encoding', 'connection', 'content-length',
                        'accept-encoding', 'proxy-authorization', 'mcp-session-id', 'mcp-protocol-version'}):
                raise ValueError()
        async with asyncio.timeout(30):
            # Keep the checked numeric answers for the entire session, with the DNS name for TLS.
            connector = aiohttp.TCPConnector(resolver=_Pinned(), ttl_dns_cache=None,
                                             ssl=ssl.create_default_context())
            async with aiohttp.ClientSession(connector=connector, headers=headers,
                    auto_decompress=False, cookie_jar=aiohttp.DummyCookieJar(), trust_env=False,
                    skip_auto_headers={'Accept-Encoding'}, read_bufsize=_WIRE // 2) as session:
                session.headers['Accept-Encoding'] = 'identity'
                yield session, url
    except ToolReportedError:
        raise
    except Exception:
        # aiohttp exceptions may include URLs, response headers or credential material.
        raise ValueError('remote_failed') from None


def _check(response, statuses=(200,)):
    if response.status not in statuses or response.headers.get('Content-Encoding', 'identity') != 'identity':
        raise ValueError()


async def _read(response, limit):
    body = bytearray()
    async for chunk in response.content.iter_chunked(16384):
        if len(body) + len(chunk) > limit:
            raise ValueError()
        body.extend(chunk)
    return bytes(body)


async def fetch(url: str, limit: int, headers=None) -> bytes:
    async with _session(url, headers or {}) as (session, target):
        async with session.get(target, allow_redirects=False) as response:
            _check(response)
            return await _read(response, limit)


async def document(url: str, limit: int):
    async with _session(url, {'Accept':'text/html, text/plain'}) as (session, target):
        async with session.get(target, allow_redirects=False) as response:
            _check(response)
            mime = response.content_type
            if str(response.url) != url or mime not in ('text/html', 'text/plain'):
                raise ValueError()
            body = (await _read(response, limit)).decode('utf-8-sig')
        if mime == 'text/html' and web_browser.available():
            body = await web_browser.render(url, body, limit)
        return url, mime, body


async def post(url: str, fields: dict, headers: dict, limit: int) -> bytes:
    async with _session(url, headers) as (session, target):
        async with session.post(target, data=urlencode(fields).encode('ascii'), allow_redirects=False,
                headers={'Content-Type': 'application/x-www-form-urlencoded'}) as response:
            _check(response)
            return await _read(response, limit)


async def _events(response):
    if response.content_type != 'text/event-stream':
        raise ValueError()
    remaining = _WIRE
    name, data = 'message', []
    async for line in response.content:
        remaining -= len(line)
        if remaining < 0:
            raise ValueError()
        line = line.decode().rstrip('\r\n')
        if not line:
            if data and any(data):  # Streamable HTTP can prime the stream with an empty event.
                yield name, '\n'.join(data)
            name, data = 'message', []
            continue
        field, _, value = line.partition(':')
        if field == 'event':
            name = value.removeprefix(' ')
        elif field == 'data':
            data.append(value.removeprefix(' '))
    raise ValueError()  # EOF before the expected reply


def _endpoint(base, endpoint):
    # A legacy server can supply a session query, never a new authority or credentials.
    if (not endpoint or len(endpoint) > 4096 or not endpoint.isascii() or not endpoint.isprintable()
            or any(c in endpoint for c in ' #\\')):
        raise ValueError()
    path, sep, query = urljoin(base, endpoint).partition('?')
    path = validate_url(path)
    if urlsplit(path).netloc != urlsplit(base).netloc:
        raise ValueError()
    return path + sep + query


def _unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError()
    return result


def _encode(data):
    return json.dumps(data, sort_keys=True, ensure_ascii=False, allow_nan=False).encode()


def _reply(text, expected):
    message = json.loads(text, object_pairs_hook=_unique)
    if message.get('jsonrpc') != '2.0' or 'error' in message:
        raise ValueError()
    if 'id' not in message and 'result' not in message and 'method' in message:
        return None
    if message['id'] != expected or 'method' in message or not isinstance(message['result'], dict):
        raise ValueError()
    return message['result']


async def _receive(events, expected):
    async for name, data in events:
        if name != 'message':
            raise ValueError()
        result = _reply(data, expected)
        if result is not None:
            return result
    raise ValueError()


async def remote(url: str, transport: str, headers: dict, call=None) -> list[dict] | str:
    async with _session(url, headers) as (session, target), AsyncExitStack() as stack:
        events = None
        if transport == 'sse':
            stream = await stack.enter_async_context(session.get(target, allow_redirects=False,
                    headers={'Accept': 'text/event-stream'}))
            _check(stream)
            events = _events(stream)
            event, endpoint = await anext(events)
            if event != 'endpoint':
                raise ValueError()
            target = _endpoint(target, endpoint)
        elif transport != 'http':
            raise ValueError()

        session.headers['Accept'] = 'application/json, text/event-stream'
        session.headers['Content-Type'] = 'application/json'

        async def send(method, params):
            request = {'jsonrpc': '2.0', 'method': method, 'params': params}
            if method != 'notifications/initialized':
                request['id'] = secrets.token_hex(16)
            body = _encode(request)
            if len(body) > _WIRE:
                raise ValueError()
            async with session.post(target, data=body, allow_redirects=False) as response:
                if 'id' not in request or events is not None:
                    _check(response, (202, 204))
                    await _read(response, _WIRE)
                    if 'id' not in request:
                        return
                else:
                    _check(response)
                    if method == 'initialize' and 'Mcp-Session-Id' in response.headers:
                        sid = response.headers['Mcp-Session-Id']
                        if not re.fullmatch('[!-~]{1,1024}', sid):
                            raise ValueError()
                        session.headers['Mcp-Session-Id'] = sid
                    if response.content_type == 'application/json':
                        return _reply((await _read(response, _WIRE)).decode(), request['id'])
                    return await _receive(_events(response), request['id'])
            return await _receive(events, request['id'])

        info = await send('initialize', {'protocolVersion': _VERSIONS[-1] if events else _VERSIONS[0],
                'capabilities': {}, 'clientInfo': {'name': 'JARVIS', 'version': '17'}})
        version = info['protocolVersion']
        if version not in _VERSIONS or not isinstance(info['capabilities']['tools'], dict):
            raise ValueError()
        if not events:
            session.headers['MCP-Protocol-Version'] = version
        await send('notifications/initialized', {})

        tools, cursors = {}, set()
        params = {}
        while True:
            page = await send('tools/list', params)
            if not isinstance(page['tools'], list):
                raise ValueError()
            for item in page['tools']:
                name, description, schema = item['name'], item.get('description', ''), item['inputSchema']
                if (not isinstance(name, str) or not name or len(name) > 128 or name in tools
                        or not isinstance(description, str) or not isinstance(schema, dict)
                        or schema.get('type') != 'object' or len(tools) >= 128):
                    raise ValueError()
                tools[name] = {'name': name, 'description': description, 'inputSchema': schema}
            if 'nextCursor' not in page:
                break
            cursor = page['nextCursor']
            if not isinstance(cursor, str) or not cursor or cursor in cursors or len(cursors) >= 7:
                raise ValueError()
            cursors.add(cursor)
            params = {'cursor': cursor}
        discovered = list(tools.values())
        if len(_encode(discovered)) > _WIRE:
            raise ValueError()
        if call is None:
            return discovered
        name = call['name']
        if (not isinstance(call['arguments'], dict) or _encode(tools[name]) != _encode(call['tool'])):
            raise ValueError()
        result = await send('tools/call', {'name': name, 'arguments': call['arguments']})
        if result.get('isError', False) is True and isinstance(result.get('content'), list):
            raise ToolReportedError('remote_failed')
        if result.get('isError', False) is not False or not isinstance(result['content'], list):
            raise ValueError()
        parts = []
        for block in result['content']:
            if block['type'] != 'text' or not isinstance(block['text'], str):
                raise ValueError()
            parts.append(block['text'])
        text = '\n'.join(parts)
        if not parts or len(text.encode()) > 65536:
            raise ValueError()
        return text
