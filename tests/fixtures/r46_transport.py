"""Exercise the fixed Bot API origin against a disposable TLS peer only."""
import asyncio
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from aiohttp import web
from aiohttp.test_utils import TestServer

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
import mcp_remote
import telegram_api as api


TOKEN = '123456789:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghi'
BOT = dict(id=123456789, username='FixtureBot', is_bot=True)
CHAT = 1234567890123
TEXT = '<b>Привет</b> & https://example.org/'
SENT = dict(message_id=7, chat=dict(id=CHAT))


class Transport(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.calls = []
        self.results = dict(getMe=BOT, getWebhookInfo=dict(url=''), getUpdates=[], sendMessage=SENT)
        self.failure = None
        app = web.Application()
        app.router.add_route('*', '/{path:.*}', self.serve)
        peer = TestServer(app)
        self.addAsyncCleanup(peer.close)
        await peer.start_server(ssl=tls)

        async def resolve(resolver, host, port=0, family=0):
            self.assertEqual((host, port), ('api.telegram.org', 443))
            return [dict(hostname=host, host='127.0.0.1', port=peer.port,
                         family=socket.AF_INET, proto=socket.IPPROTO_TCP, flags=0)]

        self.enterContext(patch.object(mcp_remote._Pinned, 'resolve', resolve))
        self.enterContext(patch.object(asyncio.get_running_loop(), 'getaddrinfo', side_effect=AssertionError))

    async def serve(self, request):
        method = request.path.rsplit('/', 1)[-1]
        self.calls.append((method, await request.json()))
        self.assertEqual(request.method, 'POST')
        self.assertEqual(request.path_qs, f'/bot{TOKEN}/{method}')
        self.assertEqual(request.host, 'api.telegram.org')
        self.assertNotIn('Cookie', request.headers)
        if self.failure == 'lost':
            request.transport.close()
            return web.Response()
        if self.failure is not None:
            return self.failure
        return web.json_response(dict(ok=True, result=self.results[method]),
                                 headers={'Set-Cookie': 'session=private; Path=/'})

    async def denied(self, operation, reason='telegram_unavailable'):
        with self.assertRaises(ValueError) as caught:
            await operation
        self.assertEqual(caught.exception.args, (reason,))
        self.assertIsNone(caught.exception.__context__)

    async def test_identity(self):
        self.assertEqual(await api.identify(TOKEN), dict(id=BOT['id'], username='FixtureBot'))
        self.assertEqual(self.calls, [('getMe', {}), ('getWebhookInfo', {})])
        self.results['getWebhookInfo'] = dict(url='https://example.org/hook')
        await self.denied(api.identify(TOKEN), 'telegram_webhook')
        self.results['getWebhookInfo'] = {}
        await self.denied(api.identify(TOKEN))
        for change in (dict(id=123456788), dict(id=123456789.0), dict(is_bot=False),
                       dict(username=TOKEN), dict(username='_bad_bot')):
            self.results['getMe'] = BOT | change
            await self.denied(api.identify(TOKEN), 'telegram_token')
            self.assertEqual(self.calls[-1][0], 'getMe')

    async def test_invalid_before_dispatch(self):
        for token in (None, '', '123:short', TOKEN + '\n', TOKEN + '/getMe', TOKEN + '?x'):
            await self.denied(api.identify(token), 'telegram_token')
        await self.denied(api.updates(TOKEN, -1), 'telegram_rejected')
        await self.denied(api.send(TOKEN, '@other', TEXT), 'telegram_rejected')
        await self.denied(api.send(TOKEN, CHAT, 'a' * 4097), 'telegram_rejected')
        self.assertFalse(self.calls)

    async def test_poll(self):
        messages = [dict(update_id=42, message=dict(text=TEXT))]
        self.results['getUpdates'] = messages
        self.assertEqual(await api.updates(TOKEN, 42), messages)
        self.assertEqual(self.calls, [('getUpdates', dict(offset=42, limit=10, timeout=20,
                                                         allowed_updates=['message']))])
        self.results['getUpdates'] = []
        self.assertEqual(await api.updates(TOKEN, 0), [])
        self.results['getUpdates'] = [dict(update_id=41, edited_message={})] + messages
        self.assertEqual(await api.updates(TOKEN, 41), messages)
        self.results['getUpdates'] = messages + [dict(update_id=43, edited_message=dict(text=TEXT))]
        self.assertEqual(await api.updates(TOKEN, 42), messages + [dict(update_id=43)])
        oversized = [dict(update_id=i, message={}) for i in range(11)]
        for result in ({}, oversized, messages * 2, [dict(update_id=True, message={})]):
            self.results['getUpdates'] = result
            await self.denied(api.updates(TOKEN, 0))

    async def test_plain_send(self):
        self.assertEqual(await api.send(TOKEN, CHAT, TEXT), SENT['message_id'])
        self.assertEqual(self.calls, [('sendMessage', dict(chat_id=CHAT, text=TEXT,
                                                           link_preview_options=dict(is_disabled=True)))])

    async def test_no_retry_or_diagnostics(self):
        for code, reason in ((401, 'telegram_token'), (403, 'telegram_rejected'), (503, 'telegram_unavailable')):
            self.calls.clear()
            self.failure = web.json_response(dict(ok=False, error_code=code, description=TOKEN), status=code)
            await self.denied(api.send(TOKEN, CHAT, TEXT), reason)
            self.assertEqual(len(self.calls), 1)
        for failure in ('lost', web.Response(status=307, headers={'Location': '/trap'}),
                        web.Response(text=TOKEN, content_type='application/json'),
                        web.json_response(dict(ok=False, error_code=403), status=503),
                        web.json_response(dict(ok=True, result=SENT), headers={'Content-Encoding': 'gzip'}),
                        web.json_response(dict(ok=True, result=SENT, extra='a' * 524288)),
                        web.json_response(dict(ok=True, result=True)),
                        web.json_response(dict(ok=True, result=dict(SENT, chat=dict(id=1))))):
            self.calls.clear()
            self.failure = failure
            await self.denied(api.send(TOKEN, CHAT, TEXT))
            self.assertEqual([method for method, _ in self.calls], ['sendMessage'])


with tempfile.TemporaryDirectory() as tmp:
    key, cert = Path(tmp) / 'key', Path(tmp) / 'cert'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt',
                    'ec_paramgen_curve:prime256v1', '-nodes', '-subj', '/CN=api.telegram.org',
                    '-addext', 'subjectAltName=DNS:api.telegram.org', '-keyout', key, '-out', cert],
                   check=True, stderr=subprocess.DEVNULL)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    with patch.dict(os.environ, SSL_CERT_FILE=str(cert), https_proxy='http://127.0.0.1:1', no_proxy=''):
        unittest.main()
