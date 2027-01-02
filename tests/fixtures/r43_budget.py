"""Hosted only: distinguish settled overruns from unresolved turns in the real panel."""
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

from panel_nav import settings
from playwright.sync_api import expect, sync_playwright

ORIGIN = 'http://127.0.0.1:18183'


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        model = request['model']
        self.seen.append(model)
        if model=='broken':return
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        reason = 'length' if model == 'cut' else 'stop'
        text = 'OK'
        if request['messages'][0]['content'].startswith('PLAN:'):
            text = json.dumps(dict(nodes=[dict(role='Writer', task='Draft', after=[]),
                                          dict(role='Editor', task='Review', after=[1])]))
        frames = [dict(choices=[dict(index=0, delta=dict(content=text), finish_reason=reason)])]
        if model != 'lost':
            # Valid u64 usage outside SQLite's signed range makes settlement fail.
            output = 2**63 if model == 'overflow' else 3
            frames.append(dict(choices=[], usage=dict(prompt_tokens=9, completion_tokens=output,
                                                      total_tokens=9+output)))
        for frame in frames:
            self.wfile.write(('data: '+json.dumps(frame)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(page, state, peer):
    def post(op, **data):
        return page.request.post(ORIGIN+'/api', data=dict(op=op, data=data),
                                 headers={'Origin':ORIGIN, 'X-Panel':'1'}).json()

    def tool():
        review = post('ext.propose', builtin='tasks', arguments={})['ok']
        return post('ext.execute', ticket=review['ticket'])

    page.goto(ORIGIN)
    page.fill('#invite', (state/'invite').read_text().strip())
    page.fill('#password', secrets.token_urlsafe(24))
    page.click('#enter')
    settings(page, 'system')
    expect(page.locator('#content')).to_contain_text('Незакрытые резервы токенов: 0')
    page.get_by_role('button',name='Статистика контекста').click()
    expect(page.locator('#content')).to_contain_text('Замеров контекста Core пока нет')
    guide = page.get_by_text('Как сверить расход', exact=True)
    expect(guide).to_have_count(0)
    assert tool() == {'error':'tool_budget'}
    assert 'ok' in post('ctl.budget', kind='tool', expected=0, limit=1, offline=True)
    base = f'http://127.0.0.1:{peer.server_port}/v1'
    provider = dict(kind='local', base_url=base, models=dict(t1='ok', t2='cut', t3='lost'))
    public = {'class':'public'}
    assert 'ok' in post('save_provider', **provider, limit=100000, max_output=64, allow_public=True)
    dest = dict(kind='local', base_url=base, model='ok')
    plan = dict(goal='test', tier='t1', destination=dest, max_output=1, **public)
    settings(page, 'team')
    page.fill('#team-goal', plan['goal'])
    page.select_option('.team-options .team-model select', plan['tier'])
    page.fill('.team-options input[type=number]', str(plan['max_output']))
    page.check('#team-consent')
    with page.expect_response(lambda r: r.url == ORIGIN+'/api' and r.request.post_data_json['op'] == 'team.plan') as reply:
        page.click('#team-plan')
    assert reply.value.json() == {'error':'budget_exhausted'}
    expect(page.locator('#toast')).to_contain_text('лимит ответа')
    assert post('team.plan', **dict(plan, tier='t2', destination=dict(dest, model='cut'),
                                    max_output=64)) == {'error':'provider_failed'}
    health = post('ctl.system')['ok']
    assert health['pending'] == 0 and health['usage']['inference']['used'] == 24

    assert 'ok' in post('ctl.budget',kind='inference',expected=100000,limit=120000,offline=True)
    settings(page,'models')
    page.wait_for_selector('#limit')
    assert page.input_value('#limit')=='120000' and not page.is_editable('#limit')
    assert post('provider')['ok']['limit']==120000
    assert post('ctl.system')['ok']['usage']['inference']==dict(used=24,limit=120000)
    print('Provider follows the changed Core limit; existing charges preserved')
    gentle=dict(provider,models=dict(provider['models'],t2='broken'))
    assert 'ok' in post('save_provider', **gentle, limit=120000, max_output=64, allow_public=True,gentle=True)
    failure=post('guide.ask',text='Как изменить язык?',destination=dict(dest,model='broken'),public=True)
    health=post('ctl.system')['ok']
    assert health['pending']==0 and health['estimated']['calls']==1 and Model.seen.count('broken')==1
    assert health['usage']['inference']['used']==24+health['estimated']['tokens']
    assert failure=={'error':'usage_estimated'},failure
    print('Gentle gateway: interrupted guide request is estimated exactly once, no retry')
    assert 'ok' in post('team.start',goal='estimated',agents=[dict(role='Writer', task='test',tier='t3',max_output=64)],
                        parallel=1,provider=gentle,**public)
    for _ in range(100):
        group=post('team.status')['ok']
        if group['status'] in ('ready','failed'):break
        time.sleep(.1)
    agent,=group['agents']
    assert agent['text']=='OK' and agent['tokens']==group['tokens'] and group['tokens']>0
    assert agent.get('estimated') and group.get('estimated'),group['status']
    settings(page,'team')
    expect(page.locator('#content')).to_contain_text('· оценка')
    expect(page.get_by_text('Токены: '+str(group['tokens'])+' · оценка',exact=True)).to_be_visible()
    expect(page.locator('.team-agent')).to_contain_text('· оценка')
    page.screenshot(path='target/r43-estimated.png')
    page.click('#session-new')
    expect(page.locator('#draft')).to_be_visible()
    assert 'ok' in post('team.clear',id=group['id'])
    print('Gentle team: estimated member and group agree')
    provider['models']['t2'] = 'overflow'
    assert 'ok' in post('save_provider', **provider, limit=100000, max_output=64, allow_public=True)
    profiles = []
    for role in ('Writer', 'Editor'):
        profile = post('jobs.profile.save', role=role, instructions='Test', tier='t1',
                       max_output=64, capacity=1, steps=1, host='')['ok']
        profiles.append(dict(id=profile['id'], revision=profile['revision']))
    ticket = post('jobs.plan', **dict(plan, max_output=64, profiles=profiles))['ok']['ticket']
    agents = [dict(role=t, task='test', tier=t, max_output=64) for t in provider['models']]
    assert 'ok' in post('team.start', goal='mixed', agents=agents, parallel=3, provider=provider, **public)
    settings(page, 'team')
    expect(page.locator('#team-clear')).to_be_visible(timeout=15000)
    good, overflow, lost = post('team.status')['ok']['agents']
    assert good['text'] == 'OK' and good['tokens'] == 12
    assert [overflow['error'], lost['error']] == ['usage_pending', 'usage_pending']
    expect(page.locator('.team-agent .failure')).to_have_count(2)
    expect(page.locator('.team-agent .failure').first).to_contain_text('Система')
    expect(page.locator('.team-agent .failure').first).to_contain_text('Не повторяйте запрос')
    expect(page.locator('#team-join')).to_be_hidden()
    expect(page.get_by_text('Написать агенту', exact=True)).to_have_count(0)
    before = post('ctl.system')['ok']
    assert before['pending'] == 2 and before['usage']['tool'] == dict(used=0, limit=1)
    assert tool() == {'error':'usage_pending'}
    assert post('chat', text='blocked', tier='t1', destination=dest, **public) == {'error':'usage_pending'}
    assert 'ok' in post('team.clear', id=post('team.status')['ok']['id'])
    assert post('team.plan', **plan) == {'error':'usage_pending'}
    page.click('#session-new')
    page.fill('#draft', 'blocked')
    page.click('#send')
    expect(page.locator('.reply .failure')).to_contain_text('Не повторяйте запрос')
    expect(page.locator('#draft')).to_have_value('blocked')

    # A rejected resume would spend another checkpoint without reaching the provider.
    assert 'ok' in post('jobs.launch', ticket=ticket, background=True,
                        checkpoint=dict(before=0, replan=False), **public)
    settings(page, 'jobs')
    page.locator('.job-item').filter(has_text='Writer').click()
    decision = page.locator('#plan-decision')
    expect(decision).to_contain_text('Не повторяйте запрос', timeout=15000)
    expect(decision.locator('label:has(#job-resume-consent)')).to_contain_text('расход сверен')
    settings(page, 'system')
    expect(page.locator('#content')).to_contain_text('Незакрытые резервы токенов: 2')
    guide.click()
    expect(page.get_by_text('jarvis budget inspect --workspace PATH', exact=True)).to_be_visible()
    expect(page.locator('#content')).to_contain_text('core budget inspect --workspace /data/private/core')
    expect(page.locator('#content')).to_contain_text('--charge CHARGE --evidence REFERENCE --workers-stopped')
    page.screenshot(path='target/r43-budget.png')
    assert post('ctl.system')['ok']['usage'] == before['usage']
    assert sorted(Model.seen) == ['broken', 'cut', 'lost', 'lost', 'ok', 'ok', 'ok', 'overflow']


assert os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted'
with tempfile.TemporaryDirectory() as d, http.server.HTTPServer(('127.0.0.1', 0), Model) as peer:
    run = ['/usr/bin/python3', '-I', 'web/server.py', '--state', d, '--binary', 'target/debug/jarvis',
           '--origin', ORIGIN]
    sp.run(run+['init'], check=True)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    app = sp.Popen(run+['serve'])
    try:
        with sync_playwright() as pw:
            browser = pw.chromium.launch(channel='chrome', headless=True)
            for _ in range(100):
                try:
                    with urllib.request.urlopen(ORIGIN, timeout=1):
                        break
                except OSError:
                    time.sleep(.1)
            exercise(browser.new_page(), Path(d), peer)
            browser.close()
    finally:
        app.terminate()
        app.wait(timeout=10)
        peer.shutdown()
    pending = json.loads(sp.check_output(['target/debug/jarvis', 'budget', 'inspect', '--workspace', Path(d)/'core']))
    assert len(pending) == 2 and all(row['tokens'] > 0 for row in pending)
