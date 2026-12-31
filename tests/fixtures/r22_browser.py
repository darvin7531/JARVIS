"""One background investigation through Chromium, the owner gateway and Core."""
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


ORIGIN = 'http://127.0.0.1:18173'
GOAL = 'Когда запланирован выпуск Atlas?'
EXCERPT = 'Выпуск Atlas — в пятницу.'
ANSWER = 'Выпуск запланирован на пятницу [1].'


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(data)
        assert self.path == '/v1/chat/completions'
        assert [x['function']['name'] for x in data['tools']] == ['memory']
        assert 'only-in-review' not in str(data)
        messages = data['messages']
        assert GOAL in messages[0]['content']
        if len(messages) == 1:
            proposal = {'index':0,'id':'lookup','type':'function',
                        'function':{'name':'memory','arguments':json.dumps({'query':'Atlas'})}}
            delta, reason = {'tool_calls':[proposal]}, 'tool_calls'
        else:
            assert [x['role'] for x in messages] == ['user','assistant','tool']
            assert messages[-1]['content'] == EXCERPT
            delta, reason = {'content':ANSWER}, 'stop'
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
        ok('ctl.register',host='web')
        ok('ctl.note.add',host='web',text=EXCERPT+' only-in-review',public=True)
        ok('ctl.budget',kind='tool',expected=0,limit=4,offline=True)
        ok('save_provider',kind='local',base_url=f'http://127.0.0.1:{peer.server_port}/v1',
           models=dict.fromkeys(('t1','t2','t3'),'lab'),limit=100000,max_output=512,allow_public=True)
        settings(page,'agent');page.fill('#agent-goal',GOAL)
        assert not page.is_checked('#agent-background')
        page.get_by_label('Найти публичную заметку').check()
        page.check('#agent-consent');page.check('#agent-background')
        assert not page.is_checked('#agent-consent')
        expect(page.get_by_label('Посмотреть задачи Core')).to_be_hidden()
        page.check('#agent-consent');page.click('#agent-run')
        page.wait_for_selector('#job-approve')
        expect(page.locator('.review:visible')).to_contain_text('Atlas')
        job, = ok('jobs.list')
        assert job['status']=='review' and job['unread'] and ok('agent.status') is None
        assert len(Model.seen)==1 and ok('ctl.summary')['usage']['tool']['used']==0
        badges = page.locator('#settings .jobs-badge, [data-page=jobs] .jobs-badge')
        expect(badges).to_have_count(0)
        assert ok('jobs.badge')==1
        expect(page.locator('.job-item .dot')).to_be_visible()
        page.screenshot(path='target/r22-review.png',full_page=True)
        page.click('#job-approve');page.wait_for_selector('#agent-result')
        assert 'only-in-review' in page.input_value('#agent-result')
        assert len(Model.seen)==1 and ok('ctl.summary')['usage']['tool']['used']==1
        page.check('#agent-public');page.fill('#agent-result',EXCERPT)
        assert not page.is_checked('#agent-public')
        page.set_viewport_size({'width':390,'height':844})
        page.check('#agent-public')
        page.click('#job-ack')
        expect(page.locator('#job-ack')).to_be_hidden()
        expect(badges).to_have_count(0)
        assert not ok('jobs.badge')
        assert page.input_value('#agent-result')==EXCERPT and page.is_checked('#agent-public')
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r22-share.png',full_page=True)
        page.click('#job-share')
        expect(page.locator('#agent-answer')).to_have_text(ANSWER,timeout=12000)
        assert len(Model.seen)==2 and ok('jobs.open',id=job['id'])['events'][0]['shared']==EXCERPT
        page.set_viewport_size({'width':1360,'height':920})
        settings(page,'agent');page.wait_for_selector('#agent-goal')
        settings(page)
        expect(page.locator('#settings')).to_have_text('Настройки')
        expect(page.locator('[data-page=jobs]')).to_have_text('Очередь')
        expect(badges).to_have_count(0)
        assert ok('jobs.badge')==1
        page.screenshot(path='target/r22-settings.png')
        page.click('#settings-close')
        print('Queue: no navigation counts, unread status retained inside queue')
        settings(page,'jobs');page.click('#job-ack')
        expect(page.locator('#job-ack')).to_be_hidden()
        expect(badges).to_have_count(0)
        assert not ok('jobs.badge') and not ok('jobs.open',id=job['id'])['unread']

        settings(page,'agent');page.fill('#agent-goal','Проверить дату повторно')
        page.check('#agent-background');page.get_by_label('Найти публичную заметку').check()
        page.get_by_label(GOAL,exact=False).check()
        at = (int(time.time())//60+60)*60
        page.fill('#job-at',time.strftime('%Y-%m-%dT%H:%M',time.gmtime(at)))
        page.fill('#job-count','2');page.fill('#job-interval','3600')
        page.check('#agent-consent');page.fill('#job-interval','1800')
        assert not page.is_checked('#agent-consent')
        page.check('#agent-consent');page.click('#agent-run')
        page.wait_for_selector('#job-cancel')
        queued = [x for x in ok('jobs.list') if x['status']=='queued']
        assert sorted(x['at'] for x in queued)==[at,at+1800]
        assert job['id'] in min(queued,key=lambda x: x['at'])['after']
        page.screenshot(path='target/r22-schedule.png',full_page=True)
        page.click('#job-cancel');page.wait_for_selector('#job-delete')
        assert any(x['status']=='cancelled' for x in ok('jobs.list')) and len(Model.seen)==2
        # Fill the queue with future work so the oldest finished investigation moves to the archive.
        task={'class':'public','goal':'Проверка архива','tier':'t2','max_output':256,'steps':2,
              'selected':[dict(builtin='memory',host='web')],'grants':[],
              'destination':dict(kind='local',base_url=f'http://127.0.0.1:{peer.server_port}/v1',model='lab')}
        for count in (12,12,12,12,12,2):
            ok('jobs.add',task=task,background=True,at=at,after=[],count=count,interval=60)
        assert len(ok('jobs.list'))==64
        page.get_by_role('button',name='Архив',exact=True).click()
        expect(page.get_by_text('Архив · 1',exact=True)).to_be_visible()
        expect(page.locator('#agent-answer')).to_have_text(ANSWER)
        expect(page.locator('#job-delete')).to_be_disabled()
        page.screenshot(path='target/r43-archive.png')
        page.get_by_role('button',name='К очереди',exact=True).click()
        expect(page.get_by_text('Архив · 1',exact=True)).to_be_hidden()
        assert len(Model.seen)==2 and not errors,errors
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
