"""Disposable TLS peer for the R17 transports. No external DNS or cloud traffic."""
import asyncio
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
from unittest.mock import patch

from aiohttp import web

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
import mcp_remote as client


AUTH = {'Authorization': 'Bearer disposable'}
TOOL = {'name': 'echo', 'description': 'Repeat', 'inputSchema': {'type': 'object'}}
CALL = {'name': 'echo', 'arguments': {'text': 'héllo & +'}, 'tool': TOOL}


async def denied(operation):
    try:
        await operation
    except ValueError as exc:
        assert str(exc) == 'remote_failed'
    else:
        raise AssertionError('unexpected remote success')


async def exercise(tls):
    assert client.validate_url('HTTPS://Peer.EXAMPLE:443/mcp') == 'https://peer.example/mcp'
    for invalid in ('http://peer.example', 'https://peer.example?', 'https://peer.example/#',
                    'https://user@peer.example', 'https://peer.example\\@other.example',
                    'https://localhost', 'https://a.local', 'https://127.1', 'https://[::1]',
                    'https://[v1.example]',
                    'https://8.8.8.8', 'https://peer.example\n', 'https://peer.example:0'):
        try:
            client.validate_url(invalid)
        except ValueError as exc:
            assert str(exc) == 'invalid_url'
        else:
            raise AssertionError(invalid)

    assert client._public('1.1.1.1') and client._public('2606:4700:4700::1111')
    for private in ('127.0.0.1', '10.0.0.2', '169.254.169.254', '100.64.0.1', '224.0.0.1',
                    '::1', '::ffff:127.0.0.1', 'fc00::1', '2002:7f00:1::', '64:ff9b::7f00:1'):
        assert not client._public(private)

    paths, methods, calls, lookups = [], [], [], []
    streams = []
    closed = asyncio.Event()
    endpoint = '/messages?session=abc'
    mode = 'ok'

    async def serve(request):
        paths.append(request.path_qs)
        if request.path.startswith('/repos/'):
            assert 'Authorization' not in request.headers and request.method=='GET'
            if request.path.endswith('/actions/runs'):
                return web.json_response({'workflow_runs':[{'id':48,'name':'Checks','conclusion':'success','actor':{'id':9}}]})
            if request.path.endswith('/issues/7'):
                return web.json_response({'number':7,'title':'Build','body':'Inspect the build','user':{'id':55}})
            if request.path.endswith('/pulls'):
                return web.json_response([{'number':22,'title':'Work','state':'open'}])
            raise AssertionError(request.path)
        assert request.headers.get('Authorization') == AUTH['Authorization']
        if request.path == '/file':
            return web.Response(body=b'abc')
        if request.path == '/token':
            assert request.content_type == 'application/x-www-form-urlencoded'
            assert dict(await request.post()) == CALL['arguments']
            return web.Response(body=b'token')
        if request.path == '/redirect':
            return web.Response(status=307, headers={'Location': '/trap'})
        if request.path == '/legacy':
            stream = web.StreamResponse(headers={'Content-Type': 'text/event-stream'})
            await stream.prepare(request)
            streams.append(stream)
            await stream.write(f': open\r\nevent: endpoint\r\ndata: {endpoint}\r\n\r\n'.encode())
            await closed.wait()
            return stream

        legacy = request.path_qs == '/messages?session=abc'
        assert legacy or request.path in ('/json', '/events')
        rpc = await request.json()
        method = rpc['method']
        methods.append(method)
        assert rpc['jsonrpc'] == '2.0'
        headers = {}
        if not legacy:
            assert all(t in request.headers['Accept'] for t in ('application/json', 'text/event-stream'))
            if method == 'initialize':
                headers['Mcp-Session-Id'] = 'S1'
            else:
                assert request.headers.get('Mcp-Session-Id') == 'S1'
                assert request.headers.get('MCP-Protocol-Version') == '2025-06-18'
        if method == 'notifications/initialized':
            assert 'id' not in rpc
            return web.Response(status=202)
        if method == 'initialize':
            result = {'protocolVersion': '2024-11-05' if legacy else '2025-06-18',
                      'capabilities': {'tools': {}}, 'serverInfo': {'name': 'peer', 'version': '1'}}
        elif method == 'tools/list':
            if rpc.get('params', {}).get('cursor') == 'next':
                tool = TOOL | {'description': 'Changed'} if mode == 'changed' else TOOL
                result = {'tools': [tool]}
            else:
                result = {'tools': [], 'nextCursor': 'next'}
        else:
            assert method == 'tools/call'
            calls.append(rpc['params'])
            text = 'é' * 40000 if mode == 'long' else rpc['params']['arguments']['text']
            result = {'content': [{'type': 'text', 'text': text}], 'isError': mode == 'error'}
            if mode == 'lost':
                request.transport.close()
                return web.Response()
        message = {'jsonrpc': '2.0', 'id': rpc['id'], 'result': result}
        if method == 'tools/call' and mode == 'wrong':
            message['id'] = 'other'
        if method == 'tools/call' and mode == 'rpc_error':
            del message['result']
            message['error'] = {'code': -1, 'message': 'never expose this'}
        if request.path == '/json':
            return web.json_response(message, headers=headers)
        data = (': heartbeat\r\nid: primed\r\ndata: \r\n\r\ndata: {"jsonrpc":"2.0","method":"notifications/progress"}\r\n\r\n'
                'event: message\r\ndata: {\r\ndata: ' + json.dumps(message)[1:] + '\r\n\r\n').encode()
        if legacy:
            await streams[-1].write(data)
            return web.Response(status=202, text='Accepted')
        response = web.StreamResponse(headers=headers | {'Content-Type': 'text/event-stream'})
        await response.prepare(request)
        await response.write(data[:12])
        await response.write(data[12:])
        return response

    app = web.Application()
    app.router.add_route('*', '/{path:.*}', serve)
    runner = web.AppRunner(app, access_log=None, shutdown_timeout=1)
    await runner.setup()
    sock = socket.socket()
    sock.bind(('127.0.0.1', 0))
    port = sock.getsockname()[1]
    base = f'https://peer.example:{port}'
    await web.SockSite(runner, sock, ssl_context=tls).start()
    addresses = ['127.0.0.1']

    async def dns(host, port, **kwargs):
        lookups.append(host)
        return [(socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, '', (ip, port))
                for ip in addresses]

    try:
        with patch.object(asyncio.get_running_loop(), 'getaddrinfo', dns):
            await denied(client.fetch(base + '/file', 3, AUTH))
            await denied(client.post(base + '/token', CALL['arguments'], AUTH, 5))
            assert not paths and len(lookups) == 2
            with patch.object(client, '_public', lambda ip: ip == '127.0.0.1'):
                addresses.append('127.0.0.2')
                await denied(client.fetch(base + '/file', 3, AUTH))
                addresses.pop()
                await denied(client.fetch(f'https://other.example:{port}/file', 3, AUTH))
                assert not paths  # trusted certificate, wrong hostname
                import project_tools as tools
                with patch.object(tools, 'GITHUB', base):
                    for action, args, expected in [('github_runs',{},'Checks'),('github_pulls',{},'Work'),
                                                   ('github_issue',{'number':7},'Inspect the build')]:
                        text=await tools.github('lab/demo',action,args)
                        assert expected in text and 'actor' not in text and 'user' not in text
                    assert paths==['/repos/lab/demo/actions/runs','/repos/lab/demo/pulls','/repos/lab/demo/issues/7']
                    paths.clear()
                assert await client.fetch(base + '/file', 3, AUTH) == b'abc'
                await denied(client.fetch(base + '/file', 2, AUTH))
                assert await client.post(base + '/token', CALL['arguments'], AUTH, 5) == b'token'
                await denied(client.post(base + '/token', CALL['arguments'], AUTH, 4))
                await denied(client.post(base + '/redirect', CALL['arguments'], AUTH, 5))
                await denied(client.fetch(base + '/redirect', 3, AUTH))
                assert paths == ['/file', '/file', '/token', '/token', '/redirect', '/redirect']

                for path, transport in [('/json', 'http'), ('/events', 'http'), ('/legacy', 'sse')]:
                    url = base + path
                    methods.clear()
                    lookups.clear()
                    assert await client.remote(url, transport, AUTH) == [TOOL]
                    assert methods == ['initialize', 'notifications/initialized', 'tools/list', 'tools/list']
                    assert await client.remote(url, transport, AUTH, CALL) == 'héllo & +'
                    assert len(lookups) == 2  # one resolution per operation, including legacy POSTs
                    assert methods[4:] == methods[:4] + ['tools/call']
                    assert calls == [{'name': 'echo', 'arguments': CALL['arguments']}]
                    calls.clear()
                    mode = 'changed'
                    await denied(client.remote(url, transport, AUTH, CALL))
                    assert methods[-1] == 'tools/list' and not calls
                    mode = 'ok'

                await denied(client.remote(base + '/json', 'http', AUTH, CALL | {'name': 'other'}))
                assert not calls
                for mode in ('wrong', 'error', 'rpc_error', 'long', 'lost'):
                    await denied(client.remote(base + '/json', 'http', AUTH, CALL))
                    assert len(calls) == 1
                    calls.clear()
                for endpoint in (f'https://other.example:{port}/messages', '//peer.example/messages',
                                 f'https://user@peer.example:{port}/messages', 'http://peer.example/'):
                    paths.clear()
                    lookups.clear()
                    await denied(client.remote(base + '/legacy', 'sse', AUTH))
                    assert paths == ['/legacy'] and len(lookups) == 1
    finally:
        closed.set()
        await runner.cleanup()


with tempfile.TemporaryDirectory() as tmp:
    key, cert = Path(tmp) / 'key', Path(tmp) / 'cert'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt',
                    'ec_paramgen_curve:prime256v1', '-nodes', '-subj', '/CN=peer.example',
                    '-addext', 'subjectAltName=DNS:peer.example', '-keyout', key, '-out', cert],
                   check=True, stderr=subprocess.DEVNULL)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    with patch.dict(os.environ, SSL_CERT_FILE=str(cert)):
        asyncio.run(asyncio.wait_for(exercise(tls), 60))
