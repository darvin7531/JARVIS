"""Assign a lookup to one plan role; share only the reviewed excerpt with its checker."""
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


ORIGIN = 'http://127.0.0.1:18178'
GOAL = 'Подготовь объявление о выпуске.'
LOOKUP, EDITOR = 'Архивист', 'Редактор'
RULE = 'Уточни дату по заметкам.'
NODES = [dict(role=LOOKUP,task='Узнать дату выпуска.',after=[]),
         dict(role=EDITOR,task='Написать объявление.',after=[1])]
EXCERPT = 'Публичный календарь: выпуск в пятницу.'
ANSWER = 'Выпуск в пятницу [1].'
COPY = 'В пятницу выходит новая версия.'
FINAL = 'Встречайте новую версию в пятницу [1]!'


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def reply(self, body):
        messages = body['messages']
        prompt = messages[0]['content']
        phase, raw = prompt.split('Task: ')[-1].split('\n',1)
        mode = phase.split(':',1)[0]
        data = json.loads(raw)
        self.seen.append(mode)
        assert 'only-in-review' not in str(body) and 'unused-grant' not in str(body)
        assert data['goal']==GOAL
        if mode=='WORK' and data['role']==LOOKUP:
            assert body['model']=='archive' and prompt.startswith('Use one selected tool') and '\nTask: WORK:' in prompt
            assert data==dict(goal=GOAL,role=LOOKUP,task=NODES[0]['task'],instructions=RULE,inputs=[])
            assert [x['function']['name'] for x in body['tools']]==['memory']
            if len(messages)==1:
                proposal = {'index':0,'id':'lookup','type':'function',
                            'function':{'name':'memory','arguments':json.dumps({'query':'Atlas'})}}
                return {'tool_calls':[proposal]}, 'tool_calls'
            assert [x['role'] for x in messages]==['user','assistant','tool']
            call, = messages[1]['tool_calls']
            assert call['function']['name']=='memory' and json.loads(call['function']['arguments'])=={'query':'Atlas'}
            assert call['id']==messages[-1]['tool_call_id'] and messages[-1]['content']==EXCERPT
            return {'content':ANSWER}, 'stop'
        assert len(messages)==1 and 'tools' not in body and prompt.startswith(mode+':') and 'Atlas' not in str(body)
        assert body['model']==('copy' if mode=='WORK' else 'lead')
        if mode=='CHECK' and data['role']==LOOKUP:
            assert data['evidence']==[dict(index=1,name='memory',text=EXCERPT)] and 'query' not in str(data)
        else:
            assert 'evidence' not in data and EXCERPT not in str(body)
        if mode=='PLAN':
            assert data==dict(goal=GOAL,roles=[EDITOR,LOOKUP])
            text = json.dumps({'nodes':NODES},ensure_ascii=False)
        elif mode=='CHECK':
            assert data['answer']=={LOOKUP:ANSWER,EDITOR:COPY}[data['role']]
            text = json.dumps(dict(accept=True,feedback=''))
        elif mode=='WORK':
            assert data['role']==EDITOR and data['inputs']==[dict(role=LOOKUP,answer=ANSWER)]
            text = COPY
        else:
            assert mode=='JOIN' and COPY in str(data) and ANSWER in str(data)
            text = FINAL
        return {'content':text}, 'stop'

    def do_POST(self):
        assert self.path=='/v1/chat/completions'
        delta, reason = self.reply(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for event in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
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
            page.screenshot(path=f'target/r26-{name}.png',full_page=True)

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
        ok('ctl.budget',kind='tool',expected=0,limit=4,offline=True)
        ok('ctl.register',host='web')
        ok('ctl.note.add',host='web',text='Atlas: '+EXCERPT+' only-in-review',public=True)
        ok('ext.policy',revision='',allow=['github_runs','ssh_read'],repo='lab/demo',node='lab-node')
        assert len(ok('ext.list')['project'])==2
        ok('save_provider',kind='local',base_url=base,models={'t1':'archive','t2':'lead','t3':'copy'},
           limit=100000,max_output=512,allow_public=True)
        ok('jobs.profile.save',role=EDITOR,instructions='Пиши кратко.',tier='t3',max_output=256,capacity=2,steps=4,host='')
        ok('jobs.profile.save',role=LOOKUP,instructions=RULE,tier='t1',max_output=256,capacity=2,steps=3,host='web')
        settings(page,'plans');page.fill('#plan-goal',GOAL)
        for role in (EDITOR,LOOKUP):
            page.get_by_role('checkbox',name=role,exact=True).check()
        memory = page.get_by_role('checkbox',name='Память · web',exact=True)
        expect(memory).not_to_be_checked()
        expect(page.locator('.plan-tools input')).to_have_count(1)
        page.check('#plan-consent');memory.check()
        expect(page.locator('#plan-consent')).not_to_be_checked()
        auto = page.locator('.plan-tools .agent-auto:visible')
        auto.fill('[{"query":"*"}]')
        page.check('#plan-consent');page.click('#plan-build')
        expect(auto).to_be_focused()
        expect(page.locator('#plan-preview .failure')).to_contain_text('без шаблонов')
        assert not Model.seen
        auto.fill('[{"query":"unused-grant"}]')
        page.check('#plan-consent');page.click('#plan-build')
        steps = page.locator('.plan-step')
        expect(steps).to_have_count(3)
        for text in [LOOKUP,'archive',base,'Память · web','unused-grant','Лимит вызовов: 3']:
            expect(steps.first).to_contain_text(text)
        expect(steps.nth(1)).to_contain_text('Только текст')
        expect(steps.nth(1)).not_to_contain_text('Память')
        expect(steps.last).to_contain_text('lead')
        page.check('#plan-approve')
        expect(page.locator('#plan-launch')).to_be_disabled()
        allow = page.locator('#plan-auto-approve')
        expect(allow).not_to_be_checked()
        for text in ['целиком','специалист','координатор']:
            expect(allow.locator('..')).to_contain_text(text)
        allow.check()
        expect(page.locator('#plan-launch')).to_be_enabled()
        capture('grants')
        auto.fill('')
        expect(steps).to_have_count(0)
        expect(page.locator('#plan-consent')).not_to_be_checked()
        page.check('#plan-consent');page.click('#plan-build')
        expect(steps.first).to_contain_text('с подтверждением')
        expect(allow).to_have_count(0)
        expect(page.locator('#plan-approve')).not_to_be_checked()
        assert Model.seen==['PLAN','PLAN'] and not ok('jobs.list')
        page.set_viewport_size({'width':390,'height':844})
        expect(auto).to_have_value('')
        expect(page.locator('#plan-launch')).to_be_disabled()
        capture('preview-mobile')
        page.check('#plan-approve');page.click('#plan-launch')
        jobs = page.locator('.plan-job')
        expect(jobs).to_have_count(3)
        expect(page.locator('.plan-job[aria-current]')).to_contain_text('Координатор')
        expect(jobs.first).to_contain_text('Подтвердите вызов',timeout=15000)
        jobs.first.click()
        expect(page.locator('#plan-decision')).to_be_focused()
        expect(page.locator('#job-stop_plan')).to_be_enabled()
        expect(page.locator('.review:visible')).to_contain_text('Atlas')
        first, = [j for j in ok('jobs.list') if j['status']=='review']
        review = ok('jobs.open',id=first['id'])
        assert review['stage']=='work' and review['steps']==3 and not review['grants']
        assert review['selected']==[dict(builtin='memory',host='web')]
        assert ok('ctl.summary')['usage']['tool']['used']==0
        page.click('#job-approve')
        page.wait_for_selector('#agent-result')
        assert 'only-in-review' in page.input_value('#agent-result')
        assert ok('ctl.summary')['usage']['tool']['used']==1 and Model.seen==['PLAN','PLAN','WORK']
        jobs.last.click()
        expect(page.locator('.plan-job[aria-current]')).to_contain_text('Координатор')
        expect(jobs.first).to_contain_text('Проверьте результат')
        jobs.first.click()
        expect(page.locator('#plan-decision')).to_be_focused()
        consent = page.locator('#agent-public')
        for text in ['специалист','archive','координатор','lead',base]:
            expect(consent.locator('..')).to_contain_text(text)
        consent.check();page.fill('#agent-result',EXCERPT)
        expect(consent).not_to_be_checked()
        capture('share-mobile')
        consent.check();page.click('#job-share')
        expect(page.locator('#agent-answer')).to_have_text(ANSWER,timeout=20000)
        expect(page.locator('.agent-excerpt')).to_have_text(EXCERPT)
        page.set_viewport_size({'width':1360,'height':920})
        jobs.last.click()
        expect(page.locator('#agent-answer')).to_have_text(FINAL,timeout=30000)
        assert Model.seen==['PLAN','PLAN','WORK','WORK','CHECK','WORK','CHECK','JOIN']
        assert ok('ctl.summary')['usage']['tool']['used']==1
        event, = ok('jobs.open',id=first['id'])['events']
        assert event['shared']==EXCERPT and not event['auto']
        capture('result')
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
