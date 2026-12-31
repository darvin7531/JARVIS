"""Hosted owner gateway, disposable TLS search/pages and a tool-free comparison peer."""
from panel_nav import settings
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess as sp
import tempfile
import threading
import time
from urllib.parse import parse_qs

from playwright.sync_api import sync_playwright
import r29_chat
import r32_autonomy


ORIGIN = 'http://127.0.0.1:18179'
ENDPOINT = 'https://index.example/search'
URLS = ['https://museum.example/atlas','https://city.example/atlas']
QUOTES = ['Открытие 12 мая.','Открытие 14 мая.']
TITLES = ['Музей','Афиша']


class Pages(http.server.BaseHTTPRequestHandler):
    seen = []
    held = threading.Event()
    release = threading.Event()

    def send(self, body, mime='text/html'):
        assert not any(self.headers.get(k) for k in ('Cookie','Authorization','Referer'))
        self.send_response(200)
        self.send_header('Content-Type',mime+'; charset=utf-8')
        self.end_headers()
        self.wfile.write(body.encode())

    def do_POST(self):
        assert self.headers['Host']=='index.example' and self.path=='/search'
        self.seen.append(self.path)
        assert parse_qs(self.rfile.read(int(self.headers['Content-Length'])).decode())=={'q':['Atlas'],'format':['json']}
        hits = [dict(title=name,url=url,content='unread-snippet') for name,url in zip(TITLES,URLS)]
        hits += [hits[0],dict(url='http://127.0.0.1',title='private'),dict(url=URLS[0]+'?key=x',title='query')]
        self.send(json.dumps(dict(results=hits)),'application/json')

    def do_GET(self):
        self.seen.append(self.path)
        if self.path=='/redirect':
            self.send_response(302);self.send_header('Location',URLS[0]+'/trap');self.end_headers();return
        if self.path=='/binary':
            return self.send('not-a-source','application/octet-stream')
        if self.path=='/wait':
            self.held.set();self.release.wait(15)
        index = ['museum.example','city.example'].index(self.headers['Host'])
        self.send(f'<html><head><title>{TITLES[index]}</title><script>hidden-script</script></head>'
                  f'<body><nav>menu-only</nav><main><p>Atlas: {QUOTES[index]}</p><a href="/trap">Сайт</a>'
                  '<style>css-only</style></main></body></html>')


class Model(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        prompt = request['messages'][0]['content']
        if not prompt.startswith('Compare the sources'):
            return self.respond(*(r32_autonomy.respond(request) or r29_chat.reply(request)))
        assert len(request['messages'])==1 and 'tools' not in request
        assert not any(x in prompt for x in ('unread-snippet','hidden-script','menu-only','css-only','/trap','not-a-source','https://'))
        body = json.loads(prompt.split('\n')[-1])
        goal = body['goal']
        self.seen.append(goal)
        assert all(q in prompt for q in QUOTES)
        refs = [dict(id=s['id'],quote=q) for s,q in zip(body['sources'],QUOTES,strict=True)]
        if goal=='forged':
            refs[1]['quote']='Открытие 15 мая.'
        if goal=='repair' and self.seen.count(goal)==1:
            refs[0]['id']=99
        result = dict(findings=[dict(kind='conflict',text='Даты открытия расходятся.',refs=refs)])
        self.respond({'content':json.dumps(result)},'stop')

    def respond(self, delta, reason):
        self.send_response(200);self.send_header('Content-Type','text/event-stream');self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
                      {'choices':[], 'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer, start):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        page = browser.new_page(viewport={'width':1360,'height':920},locale='ru-RU')
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        def post(op, **data):
            return page.request.post(ORIGIN+'/api',data=dict(op=op,data=data),headers={'Origin':ORIGIN,'X-Panel':'1'})
        def ok(op, **data):
            res=post(op,**data)
            assert res.ok,(op,res.status,res.json().get('error'))
            return res.json()['ok']
        def wait(job, status):
            for _ in range(150):
                row=ok('jobs.open',id=job['id'])
                if row['status']==status:
                    return row
                assert row['status'] in ('queued','running'),(status,row['status'],row['error'])
                time.sleep(.1)
            raise AssertionError(status)
        start()
        assert post('autonomy.get').status==401 and post('autonomy.save').status==401
        assert post('jobs.search').status==401
        page.goto(ORIGIN)
        page.fill('#invite',(state/'invite').read_text().strip())
        password=secrets.token_urlsafe(24)
        page.fill('#password',password);page.click('#enter');settings(page,'models');page.wait_for_selector('#kind')
        base=f'http://127.0.0.1:{peer.server_port}/v1'
        ok('save_provider',kind='local',base_url=base,models=dict.fromkeys(('t1','t2','t3'),'lead'),
           limit=100000,max_output=512,allow_public=True)
        search={'endpoint':ENDPOINT,'query':'Atlas','class':'public'}
        data={'goal':'repair','class':'public','tier':'t2','max_output':512,'urls':URLS,'background':True,
              'destination':dict(kind='local',base_url=base,model='lead')}
        assert post('jobs.search',**search).json()['error']=='tool_budget'
        ok('ctl.budget',kind='tool',expected=0,limit=24,offline=True)
        for bad in [{'class':'private'},dict(endpoint=URLS[0]),dict(endpoint='https://localhost/search')]:
            assert not post('jobs.search',**(search|bad)).ok
        for bad in [{'class':'private'},dict(background=1),dict(sources=[]),dict(destination={}),dict(urls=URLS*2),
                    *[dict(urls=[URLS[0],url]) for url in ('http://a.example/','https://127.0.0.1/',URLS[1]+'?q=x',URLS[1]+'#x')]]:
            assert not post('jobs.research',**(data|bad)).ok
        marker=state/'core/panel-public'
        marker.rename(state/'core/local-only')
        assert post('jobs.search',**search).json()['error']=='local_only'
        assert not post('jobs.research',**data).ok
        (state/'core/local-only').rename(marker)
        assert not ok('jobs.list') and not Pages.seen and not Model.seen
        assert ok('jobs.search',**search)==[dict(url=u,title=n) for u,n in zip(URLS,TITLES)]
        first,=ok('jobs.research',**dict(data,urls=[URLS[0],'https://city.example/redirect',URLS[1]]))
        result=wait(first,'done')
        assert result['tokens']==46 and Model.seen==['repair','repair']
        assert result['sources'][1]['error']=='page_failed' and result['sources'][0]['title']==TITLES[0]
        assert all(s in result['answer'] for s in ['[1]','[3]',*URLS,*QUOTES]) and '[2]' not in result['answer']
        assert Pages.seen==['/search','/atlas','/redirect','/atlas']
        start()
        ok('login',password=password)
        assert wait(first,'done')==result
        forged,=ok('jobs.research',**dict(data,goal='forged'))
        failed=wait(forged,'failed')
        assert failed['error']=='invalid_evidence' and not failed['answer'] and failed['tokens']==46
        bad,=ok('jobs.research',**dict(data,urls=[URLS[0],'https://city.example/binary']))
        assert wait(bad,'failed')['error']=='insufficient_sources' and len(Model.seen)==4
        held,=ok('jobs.research',**dict(data,urls=['https://museum.example/wait',URLS[1]]))
        assert Pages.held.wait(10)
        current=wait(held,'running')
        ok('jobs.cancel',id=current['id'],revision=current['revision'])
        Pages.release.set()
        wait(held,'cancelled')
        assert Pages.seen[-1]=='/wait' and len(Pages.seen)==9 and len(Model.seen)==4
        usage=ok('ctl.summary')['usage']
        assert usage['tool']['used']==9 and usage['inference']['used']==92
        print('R28: public-only TLS, exact search, failed page, citation repair, rejected forgery, restart, stop and billing OK')
        from r28_browser import exercise as browser_flow
        # A click must not race the initial provider read and get replaced by the dashboard.
        startup=[]
        def check_startup(route):
            if not startup and route.request.post_data_json['op']=='provider':
                startup.append(page.is_disabled('#session-new'))
            route.continue_()
        page.route(ORIGIN+'/api',check_startup)
        page.reload()
        page.wait_for_selector('#session-new:enabled',state='attached')
        page.unroute(ORIGIN+'/api',check_startup)
        assert startup==[True]
        page.fill('#draft','/research Сравни даты')
        page.press('#draft','Enter')
        page.wait_for_selector('#research-goal')
        assert page.input_value('#research-goal')=='Сравни даты' and len(Pages.seen)==9
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(state/'browser.sock'))
            listener.listen()
            browser_flow(page,ok,ENDPOINT,base)
        assert Pages.seen[9:]==['/search','/atlas','/atlas'] and len(Model.seen)==5
        print('R28: browser consent, selection, cited report and mobile layout OK')
        def restart():
            start()
            ok('login',password=password)
        page.goto('about:blank')
        r29_chat.exercise(ok,post,wait,base,URLS,Pages.seen,restart)
        from r29_browser import exercise as chat_flow
        page.goto(ORIGIN)
        chat_flow(page,ok,ENDPOINT,base)
        assert Pages.seen[12:]==['/search','/atlas','/atlas']
        print('R29: Chromium owner turn, mixed research, memory, specialist, checked answer and reopen OK')
        page.goto('about:blank')
        r32_autonomy.exercise(ok,post,wait,base,restart)
        from r32_browser import configure
        page.goto(ORIGIN)
        page.wait_for_selector('#session-new:enabled')
        page.click('#session-new')
        configure(page,ok)
        r32_autonomy.in_chat(page,ok)
        assert not errors,errors
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d, http.server.ThreadingHTTPServer(('127.0.0.1',0),Model) as peer, \
        http.server.ThreadingHTTPServer(('127.0.0.1',0),Pages) as pages:
    run=['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis','--origin',ORIGIN]
    sp.run(run+['init'],check=True)
    key,cert=Path(d)/'tls.key',Path(d)/'tls.crt'
    sp.run(['openssl','req','-x509','-newkey','ec','-pkeyopt','ec_paramgen_curve:prime256v1',
            '-nodes','-subj','/CN=index.example','-addext','subjectAltName=DNS:index.example,DNS:museum.example,DNS:city.example',
            '-keyout',key,'-out',cert],check=True,stderr=sp.DEVNULL)
    tls=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);tls.load_cert_chain(cert,key)
    pages.socket=tls.wrap_socket(pages.socket,server_side=True)
    for server in (peer,pages):
        threading.Thread(target=server.serve_forever,daemon=True).start()
    bootstrap = """
import runpy,sys,socket
sys.path.insert(0,'web')
import mcp_remote
peer_port=int(sys.argv[1])
async def resolve(self,host,port=0,family=0):
    if host not in ('museum.example','index.example','city.example') or port!=443:
        raise ValueError('unexpected DNS lookup')
    return [dict(hostname=host,host='127.0.0.1',port=peer_port,family=socket.AF_INET,proto=6,flags=0)]
mcp_remote._Pinned.resolve=resolve
sys.argv=sys.argv[2:]
runpy.run_path('web/server.py',run_name='__main__')
"""
    app=None
    def start():
        global app
        if app:
            app.terminate();app.wait(timeout=10)
        app=sp.Popen(run[:2]+['-c',bootstrap,str(pages.server_port)]+run[2:]+['serve'],env=dict(os.environ,SSL_CERT_FILE=str(cert),JARVIS_BROWSER_SOCKET=str(Path(d)/'browser.sock')))
        import urllib.request
        for _ in range(100):
            try:
                with urllib.request.urlopen(ORIGIN,timeout=1):
                    return
            except OSError:
                time.sleep(.1)
        raise AssertionError('missing gateway')
    try:
        exercise(Path(d),peer,start)
    finally:
        Pages.release.set()
        if app:
            app.terminate();app.wait(timeout=10)
        pages.shutdown();peer.shutdown()
