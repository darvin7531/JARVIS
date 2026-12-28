"""Disposable browser + real server. Never dispatch a networked provider or a real extension."""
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


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(data)
        tool = data['tools'][0]['function']['name']
        assert len(data['tools']) == 1 and 'SECRET' not in str(data)
        proposal = {'index':0,'id':'call_1','type':'function',
                    'function':{'name':tool,'arguments':json.dumps({'query':'browser-note'})}}
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':{'tool_calls':[proposal]},'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':'tool_calls'}]},
                      {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer):
    origin = 'http://127.0.0.1:18168'
    for _ in range(100):
        try:
            with urllib.request.urlopen(origin, timeout=1):
                break
        except OSError:
            time.sleep(.1)
    else:
        raise AssertionError('missing gateway')
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        page = browser.new_page(viewport={'width':1400,'height':930})
        page.set_default_timeout(8000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.on('dialog',lambda dialog: dialog.accept())
        page.goto(origin)
        def post(op, **data):
            return page.request.post(origin+'/api',data=dict(op=op,data=data),
                                     headers={'Origin':origin,'X-Panel':'1'})
        def ok(op, **data):
            resp=post(op,**data)
            assert resp.status==200,(op,resp.status,resp.json().get('error'))
            return resp.json()['ok']
        assert post('ext.list').status==401
        page.fill('#invite',(state/'invite').read_text().strip())
        page.fill('#password',secrets.token_urlsafe(24))
        page.click('#enter')
        page.wait_for_selector('#kind')
        assert ok('ext.list')['servers']==[]
        page.select_option('#kind','local')
        page.fill('#endpoint',f'http://127.0.0.1:{peer.server_port}/v1')
        for tier in ['t1','t2','t3']:
            page.fill('#'+tier,'local-'+tier)
        page.click('#save')
        page.fill('#draft','Подключи MCP https://tools.example.org/mcp')
        page.click('#send')
        page.wait_for_selector('#ext-url')
        assert page.input_value('#ext-url')=='https://tools.example.org/mcp'
        assert not Model.seen
        # A local inference backend is not authorization for remote downloads.
        marker=state/'core/panel-public'
        marker.rename(state/'core/local-only')
        blocked=post('ext.prepare',name='bad',transport='http',url='https://tools.example.org/mcp')
        assert blocked.json()=={'error':'local_only'}
        (state/'core/local-only').rename(marker)
        assert post('ext.prepare',name='bad',transport='http',url='https://127.0.0.1/mcp').status>=400
        page.click('[data-page=chat]')
        page.fill('#draft','Установи скилл https://github.com/example/test/blob/main/SKILL.md')
        page.click('#send')
        assert page.input_value('#skill-url')=='https://github.com/example/test/blob/main/SKILL.md'
        assert not Model.seen
        page.fill('#skill-url','')
        doc='---\nname: operations\ndescription: Read release notes\n---\nReview release notes before updating.'
        page.fill('#skill-body',doc)
        page.click('#skill-preview')
        page.click('#skill-install')
        page.click('#skill-activate')
        page.get_by_text('Навык активирован',exact=True).first.wait_for()
        assert ok('ext.skills',host='web')[0]['name']=='operations'
        ok('ctl.note.add',host='web',text='browser-note: SECRET',public=True)
        ok('ctl.budget',kind='tool',expected=0,limit=1,offline=True)
        page.click('[data-page=chat]')
        page.click('#agent-tools')
        page.check('#use-memory')
        page.click('#apply-tools')
        page.fill('#draft','Найди browser-note')
        page.click('#send')
        page.wait_for_selector('#approve-call')
        assert ok('ctl.summary')['usage']['tool']['used']==0
        page.screenshot(path='target/r17-approval.png')
        page.click('#approve-call')
        page.get_by_text('browser-note: SECRET',exact=False).first.wait_for()
        assert len(Model.seen)==1 and ok('ctl.summary')['usage']['tool']['used']==1
        assert not errors,errors
        page.click('[data-page=extensions]')
        page.wait_for_selector('#ext-url')
        assert page.locator('nav button.selected').get_attribute('data-page')=='extensions'
        page.mouse.move(1100,50)
        page.screenshot(path='target/r17-extensions.png')
        page.set_viewport_size({'width':390,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r17-mobile.png')
        assert not errors,errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d, http.server.HTTPServer(('127.0.0.1',0),Model) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    run=['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis',
         '--origin','http://127.0.0.1:18168']
    sp.run(run+['init'],check=True)
    app=sp.Popen(run+['serve'])
    try:
        exercise(Path(d),peer)
    finally:
        app.terminate()
        app.wait(timeout=10)
        peer.shutdown()
