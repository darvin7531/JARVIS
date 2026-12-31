"""Public research and watch reads through an isolated TLS peer and a browser spy."""
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import AsyncMock, patch

from aiohttp import web
from aiohttp.test_utils import TestServer

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
import mcp_remote as client
import research
import watch
import watch_research
import web_browser as browser


BASE = 'https://peer.example'
PAGE = BASE + '/page'
HTML = '<p>Вышел Atlas 3.1</p>'
RENDERED = '<main>Atlas 3.2 released</main>'
HIT = dict(title='Atlas', url=PAGE)
TOOL = dict(name='page', description='', inputSchema={'type':'object'})
DESTINATION = dict(kind='local', base_url='http://127.0.0.1/v1', model='lead')
REQUEST = {'class':'public', 'background':True, 'tier':'t2', 'max_output':512,
           'goal':'Atlas', 'urls':[PAGE, BASE + '/plain'], 'destination':DESTINATION}
PROVIDER = dict(configured=True, blocked=False, allow_public=True, kind='local',
                base_url=DESTINATION['base_url'], models=dict(t2='lead'), max_output=512)


class Pages(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.paths = []
        self.core = AsyncMock(return_value=True)
        self.enterContext(patch.object(browser, 'available', return_value=True))
        self.enterContext(patch.object(browser, 'render', return_value=RENDERED))
        app = web.Application()
        app.router.add_route('*', '/{path:.*}', self.serve)
        peer = TestServer(app)
        self.addAsyncCleanup(peer.close)
        await peer.start_server(ssl=tls)

        async def resolve(resolver, host, port=0, family=0):
            self.assertEqual((host, port), ('peer.example', 443))
            return [dict(hostname=host, host='127.0.0.1', port=peer.port,
                         family=socket.AF_INET, proto=socket.IPPROTO_TCP, flags=0)]

        self.enterContext(patch.object(client._Pinned, 'resolve', resolve))

    async def serve(self, request):
        self.paths.append(request.path_qs)
        if request.path == '/search':
            return web.json_response(dict(results=[HIT]))
        if request.path == '/mcp':
            rpc = await request.json()
            if rpc['method'] == 'notifications/initialized':
                return web.Response(status=202)
            result = {
                'initialize': dict(protocolVersion='2025-06-18', capabilities={'tools':{}}),
                'tools/list': dict(tools=[TOOL]),
                'tools/call': dict(content=[dict(type='text', text=HTML)]),
            }[rpc['method']]
            return web.json_response(dict(jsonrpc='2.0', id=rpc['id'], result=result))
        mime = 'text/plain' if request.path == '/plain' else 'text/html'
        return web.Response(text=HTML, content_type=mime)

    async def test_html(self):
        self.assertEqual(await client.document(PAGE, 256), (PAGE, 'text/html', HTML))
        browser.available.assert_not_called()
        browser.render.assert_not_called()
        page = await browser.document(PAGE, 256)
        self.assertEqual(page, (PAGE, 'text/html', RENDERED))
        browser.render.assert_awaited_once_with(PAGE, HTML, 256)
        self.assertEqual(self.paths, ['/page', '/page'])
        self.assertEqual(list(watch.lines(page[2], page[1])), ['Atlas 3.2 released'])

    async def test_research_and_corroboration(self):
        progress = dict(sources=[])
        task = await research.prepare(AsyncMock(side_effect=[True, PROVIDER]), REQUEST)
        self.assertNotIn('browser', task)
        await research.read(self.core, task, progress, lambda: False)
        source, = progress['sources']
        self.assertEqual(source['excerpt'], 'Вышел Atlas 3.1')
        self.assertIs(source['rendered'], False)
        _, mime, body = await watch.document(PAGE, 256)
        self.assertEqual(list(watch.lines(body, mime)), ['Вышел Atlas 3.1'])
        evidence = await watch_research.verify(self.core, PAGE, 'Atlas', {0:'Atlas 3.1'}, watch.lines)
        self.assertEqual(evidence, (0, 'Вышел Atlas 3.1'))
        self.assertEqual(self.paths, ['/page', '/page', '/page'])
        browser.available.assert_not_called()
        browser.render.assert_not_called()

    async def test_research_opt_in_is_per_task_not_per_server(self):
        task = await research.prepare(AsyncMock(side_effect=[True, PROVIDER]), dict(REQUEST, browser=True))
        self.assertIs(task['browser'], True)
        progress = dict(sources=[])
        for _ in task['urls']:
            await research.read(self.core, task, progress, lambda: False)
        html, plain = progress['sources']
        self.assertEqual(html['excerpt'], 'Atlas 3.2 released')
        self.assertIs(html['rendered'], True)
        self.assertEqual(plain['excerpt'], HTML)
        self.assertIs(plain['rendered'], False)
        browser.render.assert_awaited_once_with(PAGE, HTML, 768*1024)
        self.assertEqual(self.paths, ['/page', '/plain'])
        refs = [dict(id=s['id'], quote=s['excerpt']) for s in progress['sources']]
        raw = json.dumps(dict(findings=[dict(kind='conflict', text='Versions differ.', refs=refs)]))
        _, answer = research.report(raw, {1:html, 2:plain})
        self.assertIn(PAGE + ' · Kitesurf', answer)
        self.assertNotIn(plain['url'] + ' · Kitesurf', answer)

    async def test_research_requires_explicit_consent_and_available_engine(self):
        for value in (False, 1, 'true', None):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, 'invalid_background'):
                await research.prepare(self.core, dict(REQUEST, browser=value))
        request = dict(REQUEST, browser=True)
        task = await research.prepare(AsyncMock(side_effect=[True, PROVIDER]), request)
        browser.available.return_value = False
        with self.assertRaisesRegex(ValueError, 'disabled'):
            await research.prepare(AsyncMock(side_effect=[True, PROVIDER]), request)
        with self.assertRaisesRegex(ValueError, 'disabled'):
            await research.read(self.core, task, dict(sources=[]), lambda: False)
        self.core.assert_not_awaited()
        self.assertEqual(self.paths, [])
        browser.render.assert_not_called()

    async def test_non_pages(self):
        plain = BASE + '/plain'
        self.assertEqual(await client.document(plain, 256), (plain, 'text/plain', HTML))
        query = {'class':'public', 'query':'Atlas', 'endpoint':BASE + '/search'}
        self.assertEqual(await research.search(self.core, query), [HIT])
        self.assertEqual(await client.fetch(PAGE, 256), HTML.encode())
        call = dict(name='page', arguments={}, tool=TOOL)
        self.assertEqual(await client.remote(BASE + '/mcp', 'http', {}, call), HTML)
        browser.render.assert_not_called()

    async def test_disabled(self):
        browser.available.return_value = False
        with self.assertRaises(ValueError):
            await browser.document(PAGE, 256)
        self.assertEqual(self.paths, [])
        self.assertEqual(await client.document(PAGE, 256), (PAGE, 'text/html', HTML))
        browser.render.assert_not_called()

    async def test_url_drift(self):
        # The HTTP client normalizes the path to /page before sending it.
        for enabled in (True, False):
            browser.available.return_value = enabled
            with self.subTest(enabled=enabled), self.assertRaises(ValueError):
                await client.document(BASE + '/alias/../page', 256)
        browser.available.return_value = True
        with self.assertRaises(ValueError):
            await browser.document(BASE + '/alias/../page', 256)
        browser.render.assert_not_called()

    async def test_oversized_input(self):
        for reader in (client.document, browser.document):
            with self.subTest(reader=reader), self.assertRaises(ValueError):
                await reader(PAGE, len(HTML.encode()) - 1)
        self.assertEqual(self.paths, ['/page', '/page'])
        browser.render.assert_not_called()

    async def test_render_failure(self):
        browser.render.side_effect = ValueError('render failed')
        with self.assertRaises(ValueError):
            await browser.document(PAGE, 256)
        browser.render.assert_awaited_once_with(PAGE, HTML, 256)
        self.assertEqual(self.paths, ['/page'])


with tempfile.TemporaryDirectory() as tmp:
    key, cert = Path(tmp) / 'key', Path(tmp) / 'cert'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt',
                    'ec_paramgen_curve:prime256v1', '-nodes', '-subj', '/CN=peer.example',
                    '-addext', 'subjectAltName=DNS:peer.example', '-keyout', key, '-out', cert],
                   check=True, stderr=subprocess.DEVNULL)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    with patch.dict(os.environ, SSL_CERT_FILE=str(cert)):
        unittest.main()
