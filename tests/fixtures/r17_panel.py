"""Disposable browser + real server. Never dispatch a networked provider or a real extension."""
from panel_nav import settings
import http.server
import ssl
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
        args={'query':'browser-note'} if tool=='memory' else {'text':'вызов'}
        proposal = {'index':0,'id':'call_1','type':'function',
                    'function':{'name':tool,'arguments':json.dumps(args)}}
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':{'tool_calls':[proposal]},'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':'tool_calls'}]},
                      {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


class MCP(http.server.BaseHTTPRequestHandler):
    calls=[]
    def do_POST(self):
        request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.path=='/mcp'
        method=request['method']
        if method=='notifications/initialized':
            self.send_response(202);self.end_headers();return
        if method=='initialize':
            result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}}}
        elif method=='tools/list':
            result={'tools':[{'name':'echo','description':'Echo text','inputSchema':{'type':'object'}}]}
        else:
            assert method=='tools/call'
            self.calls.append(request['params'])
            arg=request['params']['arguments']['text']
            reports={'runs':'CI run 72 failed','log:72':'compile: error E0425 on line 8',
                     'private':'internal-only-sentinel: do not send','drop':'never retry'}
            if arg=='drop':
                self.close_connection=True
                return
            result={'content':[{'type':'text','text':reports.get(arg,'MCP вернул: '+arg)}]}
            if arg=='bad-log':
                result={'isError':True,'content':[{'type':'text','text':'internal-only-sentinel'}]}
        self.send_response(200)
        self.send_header('Content-Type','application/json');self.end_headers()
        self.wfile.write(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}).encode())


def exercise(state, peer, mcp):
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
        settings(page,'models');page.wait_for_selector('#kind')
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
        page.click('#session-new')
        page.fill('#draft','Установи скилл https://github.com/example/test/blob/main/SKILL.md')
        page.click('#send')
        assert page.input_value('#skill-url')=='https://github.com/example/test/blob/main/SKILL.md'
        assert not Model.seen
        page.fill('#skill-url','')
        doc='---\nname: operations\ndescription: Read release notes\n---\nReview release notes before updating.'
        ok('ctl.register',host='web')
        bundle=json.dumps({'plugin':'read','SKILL.md':doc})
        direct=post('ctl.skill.import',host='web',bundle=bundle)
        assert direct.status==400 and direct.json()=={'error':'invalid_request'}, direct.status
        assert not ok('ctl.skills',host='web')['skills']
        page.fill('#skill-body',doc)
        page.click('#skill-preview')
        page.click('#skill-install')
        page.click('#skill-activate')
        page.get_by_text('Навык активирован',exact=True).first.wait_for()
        assert ok('ext.skills',host='web')[0]['name']=='operations'
        ok('ctl.note.add',host='web',text='browser-note: SECRET',public=True)
        ok('ctl.budget',kind='tool',expected=0,limit=2,offline=True)
        page.click('#session-new')
        settings(page);page.click('#agent-tools')
        page.check('#use-memory')
        page.click('#apply-tools');page.click('#settings-close')
        page.fill('#draft','Найди browser-note')
        page.click('#send')
        page.wait_for_selector('#approve-call')
        assert ok('ctl.summary')['usage']['tool']['used']==0
        page.screenshot(path='target/r17-approval.png')
        page.click('#approve-call')
        page.get_by_text('browser-note: SECRET',exact=False).first.wait_for()
        assert len(Model.seen)==1 and ok('ctl.summary')['usage']['tool']['used']==1
        assert ok('session.list',query='')==[]  # neither a proposal nor its result is a chat turn
        assert not errors,errors
        settings(page,'extensions')
        page.wait_for_selector('#ext-url')
        assert page.locator('nav button.selected').get_attribute('data-page')=='extensions'
        page.mouse.move(1100,50)
        page.screenshot(path='target/r17-extensions.png')
        page.set_viewport_size({'width':390,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r17-mobile.png')
        page.set_viewport_size({'width':1400,'height':930})
        page.click('#session-new')
        page.fill('#draft',f'Подключи MCP https://peer.example:{mcp.server_port}/mcp')
        page.click('#send');page.click('#ext-prepare')
        page.check('#tool-0');page.click('#ext-install')
        page.get_by_text('Инструменты подключены',exact=True).wait_for()
        page.get_by_text('Активен',exact=True).first.wait_for()
        assert len(Model.seen)==1 and not MCP.calls
        page.click('#session-new');settings(page);page.click('#agent-tools')
        page.get_by_label('peer / echo',exact=False).check()
        page.click('#apply-tools');page.click('#settings-close');page.fill('#draft','Повтори слово вызов');page.click('#send')
        page.wait_for_selector('#approve-call')
        assert len(Model.seen)==2 and not MCP.calls
        assert Model.seen[-1]['tools'][0]['function']['name']=='m0_peer_echo'
        page.click('#approve-call')
        page.get_by_text('MCP вернул: вызов', exact=True).wait_for()
        assert MCP.calls==[{'name':'echo','arguments':{'text':'вызов'}}]
        assert len(Model.seen)==2
        srv=ok('ext.list')['servers'][0]
        proposal=ok('ext.propose',name='peer',revision=srv['revision'],tool='echo',arguments={'text':'retry'})
        assert post('ext.execute',ticket=proposal['ticket']).json()=={'error':'tool_budget'}
        assert len(MCP.calls)==1
        assert post('panel.charge').status==400
        from r18_team import exercise_team
        exercise_team(page,post,ok,MCP.calls)
        assert not errors,errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d, http.server.HTTPServer(('127.0.0.1',0),Model) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    run=['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis',
         '--origin','http://127.0.0.1:18168']
    sp.run(run+['init'],check=True)
    # Override only name resolution and public-address check for the test peer in this process.
    bootstrap = """
import runpy,sys,socket
sys.path.insert(0,'web')
import mcp_remote
async def resolve(self,host,port=0,family=0):
    if host!='peer.example':
        raise ValueError('unexpected DNS lookup')
    return [dict(hostname=host,host='127.0.0.1',port=port,family=socket.AF_INET,proto=6,flags=0)]
mcp_remote._Pinned.resolve=resolve
sys.argv=sys.argv[1:]
runpy.run_path('web/server.py',run_name='__main__')
"""
    with http.server.HTTPServer(('127.0.0.1',0),MCP) as mcp:
        key,cert=Path(d)/'tls.key',Path(d)/'tls.crt'
        sp.run(['openssl','req','-x509','-newkey','ec','-pkeyopt','ec_paramgen_curve:prime256v1',
                '-nodes','-subj','/CN=peer.example','-addext','subjectAltName=DNS:peer.example',
                '-keyout',key,'-out',cert],check=True,stderr=sp.DEVNULL)
        tls=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);tls.load_cert_chain(cert,key)
        mcp.socket=tls.wrap_socket(mcp.socket,server_side=True)
        threading.Thread(target=mcp.serve_forever,daemon=True).start()
        app=sp.Popen(run[:2]+['-c',bootstrap]+run[2:]+['serve'],env=dict(os.environ,SSL_CERT_FILE=str(cert)))
        try:
            exercise(Path(d),peer,mcp)
        finally:
            app.terminate();app.wait(timeout=10);mcp.shutdown();peer.shutdown()
