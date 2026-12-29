"""Redact a completed assignment, review its draft and reuse the activated skill in a plan."""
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


ORIGIN = 'http://127.0.0.1:18177'
GOAL = 'Подготовь анонс выставки. Внутренний код: EXPO-141.'
EXCERPT = 'Открытие выставки в полдень.'
ANSWER = EXCERPT+' Контакт: ATTENDEE-319.'
CLEAN = 'Задача: анонс выставки. Проверили время открытия.\n'+EXCERPT
DRAFT = '## Анонс выставки\n1. Уточните дату и время открытия.\n2. Проверьте адрес.'
EDIT = DRAFT+'\n3. Укажите условия входа.'
NAME = 'expo-announcement'
DESCRIPTION = 'Подготовить анонс выставки для посетителей.'
DOC = f'---\nname: {NAME}\ndescription: {DESCRIPTION}\n---\n{EDIT}'
NEXT = 'Подготовить анонс выставки для сайта музея.'
NODES = [dict(role='Куратор',task='Уточнить место и время открытия.',after=[]),
         dict(role='Редактор',task='Составить анонс для посетителей.',after=[1])]


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.path=='/v1/chat/completions' and not body.get('tools')
        prompt = body['messages'][-1]['content']
        self.seen.append(body)
        if prompt.startswith('REFLECT:'):
            reply = DRAFT
        elif prompt.startswith('PLAN:'):
            reply = json.dumps({'nodes':NODES},ensure_ascii=False)
        else:
            assert GOAL in prompt and body['model']=='brief'
            reply = ANSWER
        delta = {'content':reply}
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
        page.set_default_timeout(15000)
        errors = []
        page.on('pageerror',lambda e: errors.append(str(e)))

        def ok(op, **data):
            response = page.request.post(ORIGIN+'/api',data=dict(op=op,data=data),
                                         headers={'Origin':ORIGIN,'X-Panel':'1'})
            assert response.status==200,(op,response.status,response.json().get('error'))
            return response.json()['ok']

        def capture(name):
            assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
            mode = page.locator('#mode').bounding_box()
            assert mode['y']+mode['height'] <= page.locator('#content').bounding_box()['y'],name
            page.screenshot(path=f'target/r25-{name}.png',full_page=True)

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
        ok('save_provider',kind='local',base_url=base,models={'t1':'brief','t2':'lead','t3':'copy'},
           limit=100000,max_output=512,allow_public=True)

        def profile(role, instructions):
            return ok('jobs.profile.save',role=role,instructions=instructions,tier='t1',
                      max_output=256,capacity=2,steps=4,host='')

        curator = profile('Куратор','Уточните время. Пометка: STAFF-208.')
        route = dict(id=curator['id'],revision=curator['revision'],
                     destination=dict(kind='local',model='brief',base_url=base))
        ok('jobs.assign',goal=GOAL,background=True,source=None,route=[route],**{'class':'public'})
        settings(page,'jobs')
        expect(page.locator('#agent-answer')).to_have_text(ANSWER)
        page.get_by_role('button',name='Разобрать опыт').click()
        summary = page.locator('#experience-summary')
        initial = summary.input_value()
        assert GOAL in initial and 'Куратор' in initial
        assert EXCERPT not in initial and 'ATTENDEE-319' not in initial
        consent = page.locator('#experience-consent')
        reflect = page.locator('#experience-reflect')
        expect(reflect).to_be_disabled()
        consent.check()
        summary.fill('я'*4097)
        expect(consent).to_be_disabled()
        expect(consent).not_to_be_checked()
        summary.fill('Задача: анонс выставки. Проверили время открытия.')
        page.click('#experience-answer')
        answer = page.locator('#experience-source')
        expect(answer).to_have_value(ANSWER)
        assert EXCERPT not in summary.input_value()
        answer.evaluate('(field, end) => field.setSelectionRange(0, end)',len(EXCERPT))
        page.click('#experience-append')
        expect(summary).to_have_value(CLEAN)
        consent.check()
        page.select_option('#experience-tier','t3')
        expect(consent).not_to_be_checked()
        expect(reflect).to_be_disabled()
        for text in ['copy',base,'Готово']:
            expect(page.locator('label.check')).to_contain_text(text)
        assert len(Model.seen)==1
        capture('review')
        page.set_viewport_size({'width':390,'height':844})
        capture('review-mobile')
        page.set_viewport_size({'width':1360,'height':920})
        consent.check();reflect.click()
        body = page.locator('#experience-body')
        expect(body).to_have_value(DRAFT)
        _,reflection = Model.seen
        assert reflection['model']=='copy'
        prompt = reflection['messages'][-1]['content']
        assert prompt.startswith('REFLECT:') and json.loads(prompt.split('\n',1)[1])==dict(status='done',text=CLEAN)
        for marker in ('EXPO-141','ATTENDEE-319','STAFF-208'):
            assert marker not in str(reflection)
        body.fill(EDIT)
        slug = page.locator('#experience-name')
        expect(slug).to_have_value('')
        page.fill('#experience-description',DESCRIPTION)
        slug.fill('bad--name')
        expect(page.locator('#experience-review')).to_be_disabled()
        slug.fill(NAME)
        capture('draft')
        page.set_viewport_size({'width':390,'height':844})
        capture('draft-mobile')
        page.click('#experience-review')
        expect(page.locator('#skill-url')).to_have_value('')
        expect(page.locator('#skill-body')).to_have_value(DOC)
        expect(page.locator('#content[aria-busy]')).to_have_count(0)
        expect(page.locator('#skill-install')).to_have_count(0)
        page.click('#skill-preview')
        page.click('#skill-install')
        expect(page.locator('#skill-activate')).to_be_visible()
        assert not ok('ext.skills',host='web')
        page.click('#skill-activate')
        page.get_by_text('Навык активирован',exact=True).wait_for()
        active, = ok('ext.skills',host='web')
        assert active['name']==NAME and active['description']==DESCRIPTION

        profile('Редактор','Пишите для посетителей.')
        page.set_viewport_size({'width':1360,'height':920})
        settings(page,'plans')
        page.fill('#plan-goal',NEXT)
        for node in NODES:
            page.get_by_role('checkbox',name=node['role'],exact=True).check()
        approve = page.locator('#plan-consent')
        guide = page.locator('#plan-guide-text')
        expect(guide).to_have_count(0)
        page.click('#plan-experience summary')
        host = page.locator('#plan-host')
        expect(host).to_have_value('web')

        def choose():
            page.click('#plan-suggest')
            expect(page.locator('#plan-experience')).to_contain_text(DESCRIPTION)
            expect(guide).to_have_count(0)
            approve.check()
            page.get_by_role('button',name='Выбрать: '+NAME,exact=True).click()
            expect(guide).to_have_text(DOC)
            expect(approve).not_to_be_checked()
            expect(page.locator('#plan-build')).to_be_disabled()

        choose()
        approve.check();host.fill('other')
        expect(approve).not_to_be_checked()
        expect(guide).to_have_count(0)
        host.fill('web');choose()
        approve.check();page.click('#plan-remove-guide')
        expect(approve).not_to_be_checked()
        expect(guide).to_have_count(0)
        choose()
        assert len(Model.seen)==2
        capture('guide')
        page.set_viewport_size({'width':390,'height':844})
        capture('guide-mobile')
        approve.check()
        with page.expect_request(lambda r:r.url==ORIGIN+'/api' and r.post_data_json['op']=='jobs.plan') as request:
            page.click('#plan-build')
        assert request.value.post_data_json['data']['guide']==dict(host='web',digest=active['digest'],text=DOC)
        expect(page.locator('#plan-launch')).to_be_disabled()
        assert len(Model.seen)==3 and Model.seen[-1]['model']=='lead'
        prompt = Model.seen[-1]['messages'][-1]['content']
        assert prompt.startswith('PLAN:')
        data = json.loads(prompt.split('\n',1)[1])
        assert data['guide']==DOC and data['goal']==NEXT
        assert len(ok('jobs.list'))==1
        assert not errors,errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d,http.server.ThreadingHTTPServer(('127.0.0.1',0),Model) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    run = ['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis','--origin',ORIGIN]
    sp.run(run+['init'],check=True)
    app = sp.Popen(run+['serve'])
    try:
        exercise(Path(d),peer)
    finally:
        app.terminate();app.wait(timeout=10);peer.shutdown()
