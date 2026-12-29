"""Review a local chain and a redacted handoff through Chromium and the real queue."""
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

from playwright.sync_api import expect, sync_playwright


ORIGIN = 'http://127.0.0.1:18174'
GOAL = 'Подготовь анонс выпуска Atlas.'
FOLLOWUP = 'Проверь дату в объявлении.'
FIRST = 'Срок выпуска Atlas — пятница.'
EXCERPT = 'В пятницу выходит Atlas.'
SECOND = EXCERPT+' Внутренняя пометка: remove-this.'
FINAL = 'Дата подтверждена.'
ANALYSIS = 'Назови срок выпуска.'
EDIT = 'Составь короткое объявление.'


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(data)
        assert self.path == '/v1/chat/completions'
        delta = {'content': (FIRST, SECOND, FINAL)[len(self.seen)-1]}
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for event in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':'stop'}]},
                      {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        page = browser.new_page(viewport={'width':1360,'height':920},timezone_id='UTC')
        page.set_default_timeout(12000)
        errors = []
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.on('dialog',lambda dialog: dialog.accept())

        def ok(op, **data):
            response = page.request.post(ORIGIN+'/api',data=dict(op=op,data=data),
                                         headers={'Origin':ORIGIN,'X-Panel':'1'})
            assert response.status == 200,(op,response.status,response.json().get('error'))
            return response.json()['ok']

        for _ in range(100):
            try:
                with urllib.request.urlopen(ORIGIN,timeout=1):
                    break
            except OSError:
                time.sleep(.1)
        page.goto(ORIGIN)
        page.fill('#invite',(state/'invite').read_text().strip())
        page.fill('#password',secrets.token_urlsafe(24));page.click('#enter')
        settings(page,'models');page.wait_for_selector('#kind')
        base = f'http://127.0.0.1:{peer.server_port}/v1'
        ok('save_provider',kind='local',base_url=base,models={'t1':'brief','t2':'copy','t3':'long'},
           limit=100000,max_output=512,allow_public=True)
        settings(page,'specialists')

        def create(name, instructions, tier):
            page.fill('#profile-role',name)
            page.fill('#profile-instructions',instructions)
            page.select_option('#profile-tier',tier)
            page.click('#profile-save')
            page.get_by_role('button',name='Добавить: '+name,exact=True).wait_for()

        create('Черновик',ANALYSIS,'t1')
        expect(page.locator('#mode')).to_have_text('Локальная')
        page.get_by_role('button',name='Изменить: Черновик').click()
        page.get_by_label('Поиск в публичной памяти').check()
        expect(page.locator('#profile-host')).to_have_value('web')
        page.fill('#profile-capacity','2');page.click('#profile-save')
        expect(page.locator('.specialist-profile')).to_contain_text('Память: web')
        saved, = ok('jobs.profiles')
        assert saved['host']=='web' and saved['capacity']==2
        page.get_by_role('button',name='Изменить: Черновик').click()
        page.get_by_role('button',name='Удалить',exact=True).click()
        expect(page.locator('#profile-role')).to_have_value('')
        assert not ok('jobs.profiles')
        create('Аналитик',ANALYSIS,'t1')
        page.click('#profile-new')
        create('Редактор',EDIT,'t2')
        profiles = {p['role']:p for p in ok('jobs.profiles')}
        assert len(profiles)==2 and all(not p['host'] for p in profiles.values())
        page.fill('#assignment-goal',GOAL)
        first = page.get_by_role('button',name='Добавить: Аналитик',exact=True)
        first.click()
        expect(first).to_be_disabled()
        page.check('#assignment-consent')
        page.get_by_role('button',name='Добавить: Редактор',exact=True).click()
        expect(page.locator('#assignment-consent')).not_to_be_checked()
        expect(page.locator('#assignment-run')).to_be_disabled()
        review = page.locator('.specialist-step')
        expect(review).to_have_count(2)
        for step, text, model in [(review.first,ANALYSIS,'brief'),(review.last,EDIT,'copy')]:
            for value in (base,text,model):
                expect(step).to_contain_text(value)
        assert not Model.seen
        page.screenshot(path='target/r23-chain.png',full_page=True)
        page.check('#assignment-consent');page.click('#assignment-run')
        answer = page.locator('#agent-answer')
        expect(answer).to_have_text(FIRST,timeout=12000)
        expect(page.locator('.jobs progress')).to_have_count(0)
        board = page.locator('.job-item')
        expect(board).to_have_count(2)
        page.select_option('#jobs-status','failed')
        expect(board).to_have_count(0)
        page.select_option('#jobs-status','done')
        expect(board).to_have_count(2,timeout=12000)
        page.select_option('#jobs-profile',profiles['Редактор']['id'])
        expect(board).to_have_count(1)
        expect(board).to_contain_text('Редактор')
        expect(board).to_contain_text('2 из 2')
        expect(answer).to_have_text(SECOND)
        page.screenshot(path='target/r23-board.png',full_page=True)
        page.click('#job-handoff')
        expect(page.locator('#assignment-source')).to_have_value(SECOND)
        expect(page.locator('#assignment-goal')).to_have_value('')
        page.set_viewport_size({'width':390,'height':844})
        first.click()
        page.check('#assignment-consent');page.fill('#assignment-goal',FOLLOWUP+' ')
        assert not page.is_checked('#assignment-consent')
        page.fill('#assignment-goal',FOLLOWUP)
        page.check('#assignment-consent');page.fill('#assignment-source',EXCERPT)
        assert not page.is_checked('#assignment-consent')
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r23-handoff-mobile.png',full_page=True)
        page.check('#assignment-consent');page.click('#assignment-run')
        expect(answer).to_have_text(FINAL,timeout=12000)
        expect(board).to_have_count(3)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r23-board-mobile.png',full_page=True)
        assert [d['model'] for d in Model.seen]==['brief','copy','brief']
        assert not any(d.get('tools') for d in Model.seen)
        a,b,c = [str(d['messages']) for d in Model.seen]
        assert GOAL in a and ANALYSIS in a and EDIT not in a
        assert GOAL in b and FIRST in b and EDIT in b and ANALYSIS not in b
        assert FOLLOWUP in c and EXCERPT in c and 'remove-this' not in c and GOAL not in c and FIRST not in c
        final, = [j for j in ok('jobs.list') if j['goal']==FOLLOWUP]
        assert ok('jobs.open',id=final['id'])['brief']['source']['text']==EXCERPT
        page.set_viewport_size({'width':1360,'height':920})
        settings(page,'specialists');page.click('#profile-new')
        page.fill('#profile-role','Я'*41)
        page.fill('#profile-instructions',ANALYSIS)
        page.click('#profile-save')
        expect(page.locator('#toast')).to_contain_text('80 байт')
        assert len(ok('jobs.profiles'))==2
        assert not errors,errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d,http.server.HTTPServer(('127.0.0.1',0),Model) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    run = ['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis','--origin',ORIGIN]
    sp.run(run+['init'],check=True)
    app = sp.Popen(run+['serve'])
    try:
        exercise(Path(d),peer)
    finally:
        app.terminate();app.wait(timeout=10);peer.shutdown()
