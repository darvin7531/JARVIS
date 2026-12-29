"""Approve a local fork and join, follow its review, stop a second plan, then resume a third."""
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


ORIGIN = 'http://127.0.0.1:18176'
GOAL = 'Подготовь объявление об открытии выставки.'
STOP_GOAL = GOAL+' Ещё вариант.'
PAUSE_GOAL = GOAL+' Для афиши.'
GUIDANCE = 'Начни с названия выставки.'
ROLES = ['Куратор','Организатор','Редактор']
RULES = ['Уточни тему выставки.','Укажи время открытия.','Пиши для посетителей.']
NODES = [dict(role=ROLES[0],task='Назвать тему.',after=[]),
         dict(role=ROLES[1],task='Проверить расписание.',after=[]),
         dict(role=ROLES[2],task='Собрать объявление.',after=[1,2])]
DRAFT = 'На выставке будут фотографии.'
NOTE = 'Уточни, где сделаны снимки.'
THEME = 'Фотографии северных островов.'
TIME = 'Открытие в полдень.'
COPY = 'Выставка «Северные острова» открывается в 12:00.'
FINAL = 'В полдень ждём вас на фотовыставке «Северные острова».'


class Model(http.server.BaseHTTPRequestHandler):
    seen = []
    revised = threading.Event()
    resume = threading.Event()
    editing = threading.Event()
    release = threading.Event()

    def reply(self, phase, data):
        if phase=='PLAN':
            return json.dumps({'nodes':NODES},ensure_ascii=False)
        if phase=='CHECK':
            accept = data['answer']!=DRAFT
            return json.dumps(dict(accept=accept,feedback='' if accept else NOTE),ensure_ascii=False)
        if phase=='REVISE':
            self.revised.set()
            assert self.resume.wait(20)
            return THEME
        if phase=='WORK':
            if data['role']==ROLES[2] and data['goal']==STOP_GOAL:
                self.editing.set()
                assert self.release.wait(20)
            return [DRAFT,TIME,COPY][ROLES.index(data['role'])]
        assert phase=='JOIN'
        return FINAL

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.path=='/v1/chat/completions' and not body.get('tools')
        prompt = body['messages'][-1]['content']
        phase = prompt.split(':',1)[0]
        data = json.loads(prompt.split('\n',1)[1])
        self.seen.append((phase,body['model'],data))
        delta = {'content':self.reply(phase,data)}
        try:
            self.send_response(200)
            self.send_header('Content-Type','text/event-stream')
            self.end_headers()
            for event in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                          {'choices':[{'index':0,'delta':{},'finish_reason':'stop'}]},
                          {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
                self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
            self.wfile.write(b'data: [DONE]\n\n')
        except (BrokenPipeError,ConnectionResetError):
            assert self.release.is_set()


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

        def capture(name, release='r24'):
            assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
            page.screenshot(path=f'target/{release}-{name}.png',full_page=True)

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
        for role,rule,tier in zip(ROLES,RULES,['t1','t1','t3']):
            ok('jobs.profile.save',role=role,instructions=rule,tier=tier,max_output=256,
               capacity=4,steps=4,host='web' if role==ROLES[0] else '')

        def setup(goal):
            settings(page,'plans')
            page.fill('#plan-goal',goal)
            expect(page.locator('#plan-output')).to_have_value('512')
            for i,role in enumerate(ROLES):
                page.get_by_role('checkbox',name=role,exact=True).check()
                if not i:
                    expect(page.locator('#plan-consent')).to_be_disabled()
            expect(page.locator('#plan-build')).to_be_disabled()
            if goal==GOAL:
                # The worker tier changed after the plans page fetched its configuration.
                ok('save_provider',kind='local',base_url=base,models={'t1':'guide','t2':'lead','t3':'copy'},
                   limit=100000,max_output=512,allow_public=True)
            page.check('#plan-consent');page.click('#plan-build')
            expect(page.locator('.plan-step')).to_have_count(4)

        setup(GOAL)
        preview = page.locator('#plan-preview')
        for text in [base,'lead','Независимый шаг','После шагов 1, 2']:
            expect(preview).to_contain_text(text)
        for i,model in enumerate(['guide','guide','copy']):
            step = page.locator('.plan-step').nth(i)
            for text in (ROLES[i],NODES[i]['task'],RULES[i],model,base,'256'):
                expect(step).to_contain_text(text)
        expect(page.locator('#plan-launch')).to_be_disabled()
        page.check('#plan-approve');page.fill('#plan-output','384')
        expect(page.locator('.plan-step')).to_have_count(0)
        expect(page.locator('#plan-consent')).not_to_be_checked()
        page.check('#plan-consent');page.click('#plan-build')
        expect(page.locator('#plan-approve')).not_to_be_checked()
        expect(preview).to_contain_text('384')
        assert not ok('jobs.list') and len(Model.seen)==2
        for phase,model,data in Model.seen:
            assert phase=='PLAN' and model=='lead' and GOAL in str(data)
            assert all(role in str(data) for role in ROLES) and not any(rule in str(data) for rule in RULES)
        capture('preview')
        page.set_viewport_size({'width':390,'height':844})
        capture('preview-mobile')
        page.check('#plan-approve');page.click('#plan-launch')
        jobs = page.locator('.plan-job')
        expect(jobs).to_have_count(4)
        expect(page.locator('.plan-job[aria-current]')).to_contain_text('Координатор')
        assert Model.revised.wait(12)
        expect(jobs.first).to_contain_text('В работе',timeout=10000)
        jobs.first.click()
        expect(page.get_by_text('Доработка',exact=True)).to_be_visible()
        expect(page.get_by_text(NOTE,exact=False)).to_be_visible()
        jobs.last.click()
        expect(page.locator('.plan-job[aria-current]')).to_contain_text('Координатор')
        Model.resume.set()
        expect(jobs.first).to_contain_text('Готово',timeout=20000)
        answer = page.locator('#agent-answer')
        expect(answer).to_have_text(FINAL,timeout=30000)
        capture('result-mobile')
        page.set_viewport_size({'width':1360,'height':920})
        capture('result')
        jobs.first.click()
        expect(answer).to_have_text(THEME)
        jobs.last.click()
        expect(answer).to_have_text(FINAL)
        work = {d['role']:(m,d) for p,m,d in Model.seen if p=='WORK'}
        for i,role in enumerate(ROLES):
            model,data = work[role]
            assert model==('copy' if i==2 else 'guide') and data['goal']==GOAL
            assert data['task']==NODES[i]['task'] and data['instructions']==RULES[i]
            if i<2:
                assert data['inputs']==[]
            else:
                inputs = str(data['inputs'])
                assert THEME in inputs and TIME in inputs and DRAFT not in inputs
        assert [m for p,m,d in Model.seen if p=='REVISE' and NOTE in str(d)]==['guide']
        assert sorted(d['answer'] for p,m,d in Model.seen if p=='CHECK' and m=='lead')==sorted([DRAFT,THEME,TIME,COPY])
        joined, = [str(d) for p,m,d in Model.seen if p=='JOIN' and m=='lead']
        assert all(text in joined for text in (THEME,TIME,COPY)) and DRAFT not in joined

        setup(STOP_GOAL)
        page.check('#plan-approve');page.click('#plan-launch')
        expect(jobs).to_have_count(4)
        assert Model.editing.wait(15)
        expect(jobs.first).to_contain_text('Готово',timeout=10000)
        jobs.first.click()
        expect(answer).to_have_text(THEME)
        page.once('dialog',lambda dialog: dialog.dismiss())
        page.click('#job-stop_plan')
        expect(page.locator('#job-stop_plan')).to_be_enabled()
        page.once('dialog',lambda dialog: dialog.accept())
        with page.expect_response(lambda r:r.url==ORIGIN+'/api' and r.request.post_data_json['op']=='jobs.stop_plan') as stopped:
            page.click('#job-stop_plan')
        assert stopped.value.ok
        Model.release.set()
        expect(jobs.last).to_contain_text('Остановлено',timeout=15000)
        expect(answer).to_have_text(THEME)
        assert sum(p=='JOIN' for p,m,d in Model.seen)==1

        setup(PAUSE_GOAL)
        enabled = page.locator('#plan-checkpoints')
        before = page.locator('#plan-before')
        approve = page.locator('#plan-approve')
        expect(enabled).not_to_be_checked()
        expect(before).to_be_hidden()
        approve.check();enabled.check()
        expect(approve).not_to_be_checked()
        expect(before).to_have_value('0')
        expect(before.locator('option')).to_have_text(['Без плановой паузы','2. Организатор','3. Редактор','4. Координатор'])
        approve.check();before.select_option('3')
        expect(approve).not_to_be_checked()
        approve.check();page.check('#plan-replan')
        expect(page.locator('#plan-launch')).to_be_disabled()
        expect(approve).not_to_be_checked()
        approve.check()
        capture('settings','r27')
        with page.expect_request(lambda r:r.url==ORIGIN+'/api' and r.method=='POST' and r.post_data_json['op']=='jobs.launch') as launch:
            page.click('#plan-launch')
        assert launch.value.post_data_json['data']['checkpoint']==dict(before=3,replan=True)
        editor = jobs.nth(2)
        expect(editor).to_contain_text('На паузе',timeout=30000)
        expect(page.locator('.plan-job.warn')).to_contain_text('Редактор')
        expect(page.get_by_text('План · готово 2 из 4',exact=True)).to_be_visible()
        paused, = [j for j in ok('jobs.list') if j['status']=='checkpoint']
        assert paused['specialist']['checkpoints'] and paused['specialist']['role']==ROLES[2]
        assert not any(p=='WORK' and d['goal']==PAUSE_GOAL and d['role']==ROLES[2] for p,m,d in Model.seen)
        editor.click()
        decision = page.locator('#plan-decision')
        expect(decision).to_be_focused()
        for text in ['Запланированная пауза','Редактор','copy','координатор','lead',base]:
            expect(decision).to_contain_text(text)
        expect(page.locator('#job-stop_plan')).to_be_enabled()
        page.select_option('#jobs-status','checkpoint')
        expect(page.locator('.job-item')).to_have_count(1)
        note = page.locator('#job-note')
        consent = page.locator('#job-resume-consent')
        consent.check();note.fill(GUIDANCE)
        expect(consent).not_to_be_checked()
        expect(page.locator('#job-resume')).to_be_disabled()
        page.click('#job-ack')
        expect(page.locator('#job-ack')).to_be_hidden()
        expect(note).to_have_value(GUIDANCE)
        capture('checkpoint','r27')
        when = page.locator('#job-resume-at')
        consent.check();when.fill('2000-01-01T12:00')
        expect(consent).not_to_be_checked()
        consent.check();page.click('#job-resume')
        expect(when).to_be_focused()
        when.fill('');note.fill('я'*1025)
        consent.check();page.click('#job-resume')
        expect(note).to_be_focused()
        expect(page.locator('#toast')).to_contain_text('2048 байт')
        note.fill(GUIDANCE)
        expect(page.locator('#toast')).to_be_hidden(timeout=8000)
        page.set_viewport_size({'width':390,'height':844})
        capture('checkpoint-mobile','r27')
        consent.check();page.click('#job-resume')
        expect(answer).to_have_text(COPY,timeout=20000)
        page.get_by_text('История пауз',exact=False).click()
        expect(page.locator('details[open]')).to_contain_text(GUIDANCE)
        jobs.last.click()
        expect(answer).to_have_text(FINAL,timeout=30000)
        expect(page.get_by_text('План · готово 4 из 4',exact=True)).to_be_visible()
        work = [d for p,m,d in Model.seen if p=='WORK' and d['goal']==PAUSE_GOAL]
        assert sorted(d['role'] for d in work)==sorted(ROLES)
        assert next(d for d in work if d['role']==ROLES[2])['guidance']==GUIDANCE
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
        Model.resume.set();Model.release.set()
        app.terminate();app.wait(timeout=10);peer.shutdown()
