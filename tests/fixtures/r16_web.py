"""Exercise the real gateway and Core against a disposable loopback SSE provider."""
from panel_nav import settings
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

    def do_GET(self):
        assert self.path == '/v1/models' and not self.headers.get('Authorization')
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.end_headers()
        self.wfile.write(b'{"data":[{"id":"lab-t2"}]}')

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
        browser = pw.chromium.launch(channel='chrome', headless=True,
            args=['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'])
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
        welcome = page.locator('#welcome')
        welcome.wait_for()
        assert not (state / 'invite').exists()
        page.screenshot(path='target/r16-welcome.png')
        before = post({'op': 'provider'}).json()['ok']
        assert not before['configured'] and not before['allow_public']
        welcome.get_by_role('button', name='Пропустить').click()
        welcome.get_by_role('button', name='Автономность').click()
        page.wait_for_selector('#preferences[open] .autonomy-form')
        page.click('#settings-close')
        welcome.get_by_role('button', name='Telegram').click()
        page.wait_for_selector('#telegram-token')
        assert post({'op': 'provider'}).json()['ok'] == before and not Peer.seen

        settings(page)
        page.get_by_role('button', name='Выйти', exact=True).click()
        page.fill('#password', password)
        page.click('#enter')
        page.wait_for_selector('#draft', state='attached')
        assert not welcome.count()
        settings(page,'models');page.wait_for_selector('#kind')
        page.screenshot(path='target/r16-models.png')
        settings(page)
        page.click('#welcome-start')
        welcome.get_by_role('button', name='Подключить модель').click()
        assert not page.get_by_label('Разрешаю отправлять публичные сообщения').is_checked()
        page.click('#ollama-preset')
        assert page.input_value('#kind')=='local' and page.input_value('#endpoint')=='http://127.0.0.1:11434/v1'
        assert all(page.input_value('#'+tier)=='jarvis-tools:latest' for tier in ('t1','t2','t3'))
        assert not Peer.seen
        page.select_option('#kind', 'local')
        page.fill('#endpoint', f'http://127.0.0.1:{peer.server_port}/v1')
        for tier in ['t1', 't3']:
            page.fill('#' + tier, 'lab-' + tier)
        page.click('#load-models')
        page.select_option('#t2-choices', 'lab-t2')
        assert page.input_value('#t2') == 'lab-t2' and not Peer.seen
        page.check('#gentle')
        page.click('#save')
        welcome.get_by_role('button', name='Завершить и открыть чат').click()
        page.fill('#draft', 'Проверка')
        assert not welcome.count()
        previous = post({'op':'provider'}).json()['ok']
        assert previous['gentle'] is True
        replacement = {k:previous[k] for k in ('kind','base_url','models','allow_public','limit','max_output')}
        replacement['models'] = dict(replacement['models'], t2='changed')
        assert post({'op':'save_provider','data':replacement}).status == 200
        page.click('#send')
        page.get_by_text('Настройки модели изменились. Откройте раздел «Модели» заново.', exact=True).wait_for()
        assert not Peer.seen
        replacement['models'] = previous['models']
        assert post({'op':'save_provider','data':replacement}).status == 200
        page.click('#session-new')
        settings(page);page.get_by_text('Очистить чат',exact=True).click()
        page.fill('#draft', 'Проверка')
        settings(page);page.select_option('#tier', 't2');page.click('#settings-close')
        page.click('#send')
        page.get_by_text('Слышу вас.', exact=True).wait_for()
        assert len(Peer.seen) == 1 and Peer.seen[0]['model'] == 'lab-t2'
        page.screenshot(path='target/r16-chat.png')
        page.on('dialog',lambda dialog: dialog.accept())
        # Disposable protocol peer reads the actual browser recording and validates PCM length.
        bin_dir = state / 'core/bin'
        bin_dir.mkdir(mode=0o700)
        listener = bin_dir / 'jarvis-listen'
        listener.write_text('''#!/usr/bin/python3
import json,sys
pcm=sys.stdin.buffer.read()
assert 1600 < len(pcm) <= 960000 and not len(pcm)%2
print(json.dumps(dict(text='Диктовка',samples=len(pcm)//2,stt_ms=1)))
''')
        listener.chmod(0o700)
        page.fill('#draft','Текст')
        for cancel in (True, False):
            page.get_by_role('button',name='Диктовать',exact=True).click()
            stop = page.get_by_text('Завершить · идёт запись',exact=True)
            stop.wait_for()
            if cancel:
                page.keyboard.press('Escape')
                page.get_by_role('button',name='Диктовать',exact=True).wait_for()
                assert page.input_value('#draft')=='Текст'
            else:
                page.wait_for_timeout(800)  # supply enough audio for a full Opus frame
                stop.click()
                page.get_by_role('button',name='Диктовать',exact=True).wait_for()
                assert page.input_value('#draft') == 'Текст Диктовка', page.locator('#toast').inner_text()
        assert len(Peer.seen)==1
        speaker=bin_dir/'jarvis-speak'
        speaker.touch(mode=0o700)
        settings(page,'voice')
        install=page.get_by_role('button',name='Установить модели',exact=True)
        install.wait_for()
        marker=state/'core/local-only'
        marker.touch()
        try:
            install.click()
            page.get_by_text('Сетевой доступ запрещён политикой Core.',exact=True).wait_for()
            assert install.is_disabled() and not (state/'core/models').exists()
            page.screenshot(path='target/r16-speech-denied.png')
            settings(page,'voice')
            assert not install.count() and not page.locator('#content .failure').count()
            print('Speech policy: network revoked after rendering; install refused and button removed')
        finally:
            marker.unlink();speaker.unlink()
        settings(page,'memory')
        page.get_by_label('Хост или псевдоним').fill('webtest')
        page.get_by_text('Новый хост',exact=True).click()
        page.locator('textarea').first.fill('Запись из браузера')
        page.get_by_text('Добавить',exact=True).first.click()
        page.get_by_text('Запись из браузера',exact=True).first.wait_for()
        for name in ['tasks','memory','skills','devices','automation','system','voice','security','home']:
            settings(page,name)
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
        # Leave time for the owner password check before the TOTP interval rolls over.
        remaining = 30 - time.time() % 30
        if remaining < 4:
            time.sleep(remaining + .05)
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
