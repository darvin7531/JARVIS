"""Exercise the real gateway and Core against a disposable loopback SSE provider."""
import http.server
import json
import os
from pathlib import Path
import secrets
import subprocess as sp
import tempfile
import threading
import time
import urllib.request

from playwright.sync_api import sync_playwright


class Peer(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.path == '/v1/chat/completions' and not self.headers.get('Authorization')
        self.seen.append(data)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        for chunk in [{'choices': [{'index': 0, 'delta': {'content': 'Слышу вас.'}, 'finish_reason': 'stop'}]},
                      {'choices': [], 'usage': {'prompt_tokens': 9, 'completion_tokens': 3, 'total_tokens': 12}}]:
            self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer):
    url = 'http://127.0.0.1:18167'
    for _ in range(100):
        try:
            with urllib.request.urlopen(url, timeout=1) as r:
                assert r.status == 200 and 'frame-ancestors' in r.headers['Content-Security-Policy']
            break
        except OSError:
            time.sleep(.1)
    else:
        raise AssertionError('gateway did not start')
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome', headless=True)
        page = browser.new_page(viewport={'width': 1400, 'height': 900})
        page.set_default_timeout(6000)
        errors = []
        page.on('pageerror', lambda e: errors.append(str(e)))
        page.goto(url)
        post = lambda data: page.request.post(url + '/api', data=data, headers={'Origin': url, 'X-Panel': '1'})
        assert post({'op': 'ctl.summary'}).status == 401
        assert page.request.post(url + '/api', data={'op': 'ctl.summary'}).status == 403
        page.fill('#invite', (state / 'invite').read_text().strip())
        password = secrets.token_urlsafe(21)
        page.fill('#password', password)
        page.click('#enter')
        page.wait_for_selector('#kind')
        assert not (state / 'invite').exists()
        page.screenshot(path='target/r16-models.png')
        page.select_option('#kind', 'local')
        page.fill('#endpoint', f'http://127.0.0.1:{peer.server_port}/v1')
        for tier in ['t1', 't2', 't3']:
            page.fill('#' + tier, 'lab-' + tier)
        page.click('#save')
        page.fill('#draft', 'Проверка')
        page.select_option('#tier', 't2')
        page.click('#send')
        page.get_by_text('Слышу вас.', exact=True).wait_for()
        assert len(Peer.seen) == 1 and Peer.seen[0]['model'] == 'lab-t2'
        page.screenshot(path='target/r16-chat.png')
        for name in ['tasks','memory','skills','devices','automation','system','voice','security','home']:
            page.click(f'[data-page={name}]')
            page.wait_for_selector('#content:not([aria-busy])')
            assert not page.locator('#content .failure').count(), name
        page.screenshot(path='target/r16-home.png')
        page.set_viewport_size({'width': 390, 'height': 844})
        page.screenshot(path='target/r16-mobile.png')
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        assert not errors, errors
        assert post({'op': 'logout'}).status == 200
        assert post({'op': 'provider'}).status == 401
        assert post({'op': 'login', 'data': {'password': password}}).status == 200
        assert post({'op': 'shell'}).status >= 400
        assert post({'op': 'speech.install'}).status == 409
        data = {'password': password}
        seed = post({'op': 'otp.begin', 'data': data}).json()['ok']['seed']
        code = sp.check_output(['/usr/bin/python3', '-I', '-c',
            'import sys,pyotp;print(pyotp.TOTP(sys.stdin.read()).now())'],input=seed,text=True).strip()
        assert post({'op': 'otp.enable', 'data': dict(data,code=code)}).status == 200
        assert post({'op': 'logout'}).status == 200
        assert post({'op': 'login', 'data': data}).status == 403
        assert post({'op': 'login', 'data': dict(data,code=code)}).status == 403
        assert not errors, errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted'
with tempfile.TemporaryDirectory() as d, http.server.HTTPServer(('127.0.0.1', 0), Peer) as peer:
    state = Path(d)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    run = ['/usr/bin/python3', '-I', 'web/server.py', '--state', d, '--binary', 'target/debug/jarvis',
           '--origin', 'http://127.0.0.1:18167']
    sp.run(run + ['init'], check=True)
    app = sp.Popen(run + ['serve'])
    try:
        exercise(state, peer)
    finally:
        app.terminate()
        app.wait(timeout=10)
        peer.shutdown()
