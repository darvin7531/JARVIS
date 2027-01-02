"""Hosted only: Chromium → owner gateway → Core → isolated TLS peer (r30_cloud.sh)."""
import http.server
import r33_cloud
import r49_tls
import r49_other_tab
import r49_controls
import r49_cloud_preview
import r34_watch
import r34_browser
import r35_route
import r36_send
import r37_initiative
import r37_interests
import r42_focus
import r42_browser
import r43_gateway
import r43_browser
import r45_chat
import r46_telegram
import r47_panel
import r47_presence
import r37_browser
import r37_research
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess as sp
import sys
import threading
import time
import urllib.request

from playwright.sync_api import expect, sync_playwright


ORIGIN = 'http://127.0.0.1:18170'
DEST = dict(kind='openai', base_url='https://cloud.example/v1', model='atlas-t2')
SELECTED = [dict(builtin='memory', host='web'), dict(builtin='tasks')]
WEB_GOAL, WEB_RESULT = 'Придумай название для парка', 'Зелёный берег'
HELLO, GREETING = 'Привет', 'Здравствуйте! Чем помочь?'
GOAL = 'Найди заметку Atlas'
EXCERPT = 'Открытие Atlas — 12 мая.'
ANSWER = 'Atlas открывается 12 мая [1].'
UNSHARED = 'непереданный-маркер'


class Peer(http.server.BaseHTTPRequestHandler):
    seen = []
    catalog = 0
    key = secrets.token_urlsafe(24)

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path=='/v1/models':
            assert self.headers['Host']=='cloud.example' and not self.headers.get('Content-Length')
            assert self.headers['Accept']=='application/json'
            if self.headers.get('Authorization')!='Bearer '+self.key:
                self.send_error(401)
                return
            Peer.catalog += 1
            self.send_response(200)
            self.send_header('Content-Type','application/json')
            self.end_headers()
            ids=['lab/atlas:2','atlas-t1','atlas-t1','<bad>',self.key,'atlas-t3']
            self.wfile.write(json.dumps({'data':[{'id':i} for i in ids]}).encode())
            return
        if self.path=='/hours':
            host=self.headers['Host']
            assert not any(self.headers.get(k) for k in ('Cookie','Authorization','Referer'))
            hours={'cloud.example':'10:00–18:00','museum.example':'11:00–19:00'}[host]
            self.send_response(200);self.send_header('Content-Type','text/plain; charset=utf-8');self.end_headers()
            self.wfile.write(('Часы работы Эрмитажа: '+hours).encode());return
        if self.path in ('/current','/kazan','/ram16','/ram32','/lyra'):
            assert self.headers['Host']=='cloud.example' and not any(self.headers.get(k) for k in ('Cookie','Authorization','Referer'))
            self.send_response(200)
            self.send_header('Content-Type','text/html; charset=utf-8')
            self.end_headers()
            if self.path=='/current':
                r42_focus.reading.set();assert r42_focus.release.wait(9)
            body={'/lyra':'Лира. Допускаются сельские школы. '+UNSHARED,
                  '/current':'Москва, погода сейчас: облачно. Температура воздуха +6°.',
                  '/kazan':'В Казани сейчас +9°.',
                  '/ram16':'DDR4 16 ГБ — 3200 ₽','/ram32':'DDR4 32 ГБ — 4800 ₽'}[self.path]
            self.wfile.write(f'<p>{body}</p>'.encode())
            return
        if self.path=='/page':
            return r45_chat.serve(self)
        if self.path=='/notes':
            return r37_research.serve(self)
        r34_watch.serve(self)

    def do_POST(self):
        if self.headers['Host'] == 'api.telegram.org':
            return r46_telegram.serve(self)
        if self.path=='/auto/search':
            return r42_focus.serve(self)
        if self.path=='/search':
            return r34_watch.serve(self)
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(body)
        assert self.path == '/v1/chat/completions' and self.headers['Host'] == 'cloud.example'
        assert self.headers['Authorization'] == 'Bearer ' + self.key
        assert self.key not in str(body) and UNSHARED not in str(body)
        if 'сельской школе программа Лира' in body['messages'][0]['content']:
            if 'CHECK:' in body['messages'][0]['content']:
                return self.respond(dict(content='{"accept":true,"feedback":""}'),'stop')
            if len(body['messages'])==1:
                args=dict(query='Лира условия участия',check='Проверить требования к участникам')
                call=dict(index=0,id='research',type='function',function=dict(name='web_search',arguments=json.dumps(args)))
                return self.respond(dict(tool_calls=[call]),'tool_calls')
            assert body['messages'][-1]['content']=='Допускаются сельские школы.' and '/lyra' not in str(body)
            return self.respond(dict(content='Да, школа подходит [1].'),'stop')
        if 'Уникальные строки по алфавиту' in body['messages'][0]['content']:
            assert len(body['messages'])==1 and 'R49-approved' not in str(body)
            return self.respond(dict(content='{"steps":["dedupe","sort"]}'),'stop')
        if 'Перенеси мои сводки на 17 часов' in body['messages'][0]['content']:
            assert len(body['messages'])==1 and 'tools' not in body
            assert 'digest' in str(body) and 'R49-approved' not in str(body)
            return self.respond(dict(content='{"action":"digest","value":17}'),'stop')
        if r49_tls.MARK in body['messages'][0]['content']:
            return self.respond(*r49_tls.respond(body))
        if any(q in body['messages'][0]['content'] for q in (r46_telegram.GOAL,r46_telegram.QUESTION,WEB_GOAL)):
            assert body['stream'] is True and len(body['messages']) == 1
            return self.respond(*r33_cloud.respond(body, EXCERPT, r46_telegram.ANSWERS | {WEB_GOAL:WEB_RESULT}))
        if r45_chat.GOAL in body['messages'][0]['content']:
            return self.respond(*r45_chat.response(body))
        if r43_gateway.active:
            return self.respond(*r43_gateway.response(body))
        if len(self.seen)>16:
            text=body['messages'][0]['content']
            if text in r42_focus.questions or text.startswith(('Atlas','Меня интересует')):
                assert len(body['messages'])==1 and 'tools' not in body
                return self.respond(dict(content='Принято.'),'stop')
            if r42_focus.version:
                return self.respond(*r42_focus.assess(body))
            return self.respond(*r37_research.respond(body))
        if len(self.seen)==15:
            assert body['messages']==[dict(role='user',content=HELLO)] and 'tools' not in body
            assert body['model']==DEST['model']
            return self.respond(dict(content=GREETING),'stop')
        if len(self.seen)==16:
            assert body['messages']==[dict(role='user',content=GOAL)] and body['model']==DEST['model']
            assert [t['function']['name'] for t in body['tools']]==['memory','tasks']
            call=dict(index=0,id='lookup',type='function',
                      function=dict(name='memory',arguments=json.dumps({'query':'Atlas'})))
            return self.respond(dict(tool_calls=[call]),'tool_calls')
        if len(self.seen)>11:
            assert body['stream'] is True and len(body['messages'])==1
            return self.respond(*r33_cloud.respond(body,EXCERPT,extra={r35_route.SHORT:r35_route.ANSWER,
                                                                     r35_route.HARD:r33_cloud.TITLE}))
        assert body['model'] == DEST['model'] and body['stream'] is True
        if len(self.seen)>4:
            assert HELLO not in str(body) and GREETING not in str(body)
            return self.respond(*r33_cloud.respond(body,EXCERPT))
        assert [t['function']['name'] for t in body['tools']] == ['memory', 'tasks']
        messages = body['messages']
        if len(self.seen) <= 2:
            assert '12 мая' not in str(body)
        if len(self.seen) == 1:
            assert messages == [dict(role='user', content=HELLO)]
            delta, finish = dict(content=GREETING), 'stop'
        else:
            assert HELLO not in str(body) and GREETING not in str(body)
            if len(self.seen) in (2,4):
                assert messages == [dict(role='user', content=GOAL)]
                call = dict(index=0, id='lookup', type='function',
                            function=dict(name='memory', arguments=json.dumps({'query':'Atlas'})))
                delta, finish = dict(tool_calls=[call]), 'tool_calls'
            else:
                assert len(self.seen) == 3
                prompt, action, result = messages
                assert prompt['role'] == 'user' and GOAL in prompt['content']
                assert action['role'] == 'assistant'
                call, = action['tool_calls']
                assert call['function']['name'] == 'memory'
                assert json.loads(call['function']['arguments']) == {'query':'Atlas'}
                assert result == dict(role='tool', tool_call_id=call['id'], content=EXCERPT)
                delta, finish = dict(content=ANSWER), 'stop'
        self.respond(delta,finish)

    def respond(self,delta,finish):
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        for event in [{'choices':[dict(index=0, delta=delta, finish_reason=None)]},
                      {'choices':[dict(index=0, delta={}, finish_reason=finish)]},
                      {'choices':[], 'usage':dict(prompt_tokens=14, completion_tokens=9, total_tokens=23)}]:
            self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(page, state):
    requests, errors = [], []
    page.on('pageerror', lambda error: errors.append(error))

    def record(request):
        if request.url == ORIGIN+'/api' and request.method == 'POST':
            body = request.post_data_json
            if body['op'] in ('chat', 'agent.chat', 'agent.approve', 'agent.share', 'jobs.cloud'):
                requests.append(body)

    def post(op, **data):
        return page.request.post(ORIGIN+'/api', data=dict(op=op, data=data),
                                 headers={'Origin':ORIGIN, 'X-Panel':'1'})

    def ok(op, **data):
        response = post(op, **data)
        assert response.ok, (op, response.status, response.json().get('error'))
        return response.json()['ok']

    def usage(calls, tools):
        used = ok('ctl.summary')['usage']
        assert len(Peer.seen) == calls and used['inference']['used'] == calls * 23
        assert used['tool']['used'] == tools, (used['tool']['used'], tools)

    def chat():
        page.goto(ORIGIN)
        page.wait_for_selector('#session-new:enabled',state='attached')
        page.wait_for_selector('#content:not([aria-busy])')
        expect(page.locator('#chat-assistant')).to_have_count(0)

    def draft(text):
        page.fill('#draft', text)
        page.press('#draft', 'Enter')
        page.wait_for_selector('#cloud-confirm[open]')
        for name in ('memory', 'tasks'):
            expect(page.locator('#cloud-schemas')).to_contain_text(name)

    def capture(suffix):
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path=f'target/r30-cloud{suffix}.png', full_page=True)

    assert post('panel.presence',tab='0'*32,active=True).status==401
    assert post('panel.received',tab='0'*32,ticket='x').status==401
    assert post('jobs.cloud').status==401
    assert post('agent.chat').status == 401
    assert post('guide.apply').status==401
    assert post('guide.ask').status==401
    assert post('provider_models').status==401
    password=secrets.token_urlsafe(24)
    ok('setup', invite=(state/'invite').read_text().strip(), password=password)
    from panel_nav import settings
    page.goto(ORIGIN)
    settings(page,'models')
    page.fill('#endpoint',DEST['base_url'])
    page.fill('#key',Peer.key)
    page.fill('#t2','')
    assert not Peer.catalog
    page.click('#load-models')
    for tier in ('t1','t2','t3'):
        menu=page.locator('#'+tier+'-choices')
        expect(menu).to_be_visible()
        assert menu.locator('option').evaluate_all('xs=>xs.map(x=>x.value)')==['','atlas-t1','atlas-t3','lab/atlas:2']
        assert page.input_value('#'+tier)==('' if tier=='t2' else 'gpt-4.1-nano' if tier=='t1' else 'gpt-4.1')
        menu.select_option('lab/atlas:2')
        expect(page.locator('#'+tier)).to_have_value('lab/atlas:2')
    page.fill('#t1','manual')
    page.fill('#key','wrong')
    expect(page.locator('#t2-choices')).to_be_hidden()
    page.click('#load-models')
    expect(page.locator('#catalog-status')).to_contain_text('вручную')
    expect(page.locator('#t1')).to_have_value('manual')
    assert not ok('provider')['configured'] and Peer.catalog==1
    usage(0,0)
    ok('save_provider', kind=DEST['kind'], base_url=DEST['base_url'], key=Peer.key,
       models={tier:'atlas-'+tier for tier in ('t1','t2','t3')}, limit=100000,
       max_output=1024, allow_public=True)
    query=dict(kind=DEST['kind'],base_url=DEST['base_url'])
    assert ok('provider_models',**query)==['atlas-t1','atlas-t3','lab/atlas:2']
    assert not post('provider_models',**dict(query,base_url='https://cloud.example/other')).ok
    assert Peer.catalog==2 and not Peer.seen
    print('Model picker: draft, three selectors, manual fallback, endpoint-bound saved key, zero inference')
    # Keep R47's baseline and two revisions after four search/page pairs and a two-page cross-check.
    ok('ctl.budget', kind='tool', expected=0, limit=65+4*2+3, offline=True)
    ok('ctl.register', host='web')
    ok('ctl.note.add', host='web', text=EXCERPT+' '+UNSHARED, public=True)
    first = {'class':'public', 'text':HELLO, 'tier':'t2', 'destination':DEST,
             'session':dict(id=None, revision=0, context=False), 'selected':SELECTED}
    for patch in [{'class':'private'}, dict(grants=[dict(index=0, arguments={'query':'Atlas'})]),
                  dict(destination=dict(DEST, model='atlas-t1')), dict(steps=1), dict(max_output=32), dict(autonomous=1)]:
        refused = post('agent.chat', **(first | patch))
        assert refused.status in (400,403,409) and refused.json()['error'] in (
            'invalid_request','public_required','invalid_grant','provider_changed')
    assert not ok('session.list')
    usage(0, 0)

    first['autonomous']=True
    page.on('request', record)
    chat()
    draft(HELLO)
    page.keyboard.press('Escape')
    expect(page.locator('#draft')).to_have_value(HELLO)
    assert not requests and not Peer.seen
    page.click('#send')
    page.click('#chat-public')
    replies = page.locator('.thread .reply .bubble')
    expect(replies).to_have_text([GREETING], timeout=20000)
    expect(page.locator('#send')).to_be_enabled()
    assert requests == [dict(op='agent.chat', data=first)]
    usage(1, 0)
    saved, = ok('session.list')
    assert saved['count'] == 1
    bound = dict(id=saved['id'], revision=saved['revision'], context=False)
    second = dict(first, text=GOAL, session=bound)
    for patch in [dict(session=dict(bound, context=True)), dict(history=[dict(text=HELLO, reply=GREETING)])]:
        assert post('agent.chat', **(second | patch)).status in (400,403,409)
    draft(GOAL)
    assert len(requests) == len(Peer.seen) == 1
    expect(page.locator('#toast')).to_be_hidden(timeout=8000)
    capture('')
    page.click('#chat-public')
    page.wait_for_selector('#agent-result')
    assert len(requests) == 2 and requests[-1] == dict(op='agent.chat', data=second)
    assert not page.locator('#agent-approve').count()
    usage(2, 1)
    chat()
    page.wait_for_selector('#agent-result')
    expect(page.locator('#draft')).to_be_hidden()
    assert UNSHARED in page.input_value('#agent-result')
    assert requests[-1]['op']=='agent.chat'
    waiting = ok('agent.status')
    stale = post('agent.approve',id=waiting['id'],ticket=waiting['ticket'])
    assert not stale.ok and stale.json() == {'error':'stale_review'}
    usage(2, 1)
    expect(page.locator('#agent-public')).not_to_be_checked()
    page.check('#agent-public')
    page.fill('#agent-result', EXCERPT)
    expect(page.locator('#agent-public')).not_to_be_checked()
    page.set_viewport_size({'width':390, 'height':844})
    capture('-mobile')
    assert len(Peer.seen) == 2 and ok('session.open', id=saved['id'])['count'] == 1
    page.check('#agent-public')
    page.click('#agent-share')
    expect(replies.last).to_contain_text(ANSWER, timeout=20000)
    assert [r['op'] for r in requests] == ['agent.chat','agent.chat','agent.share']
    share = requests[-1]['data']
    assert share['class'] == 'public' and share['text'] == EXCERPT
    stale = post('agent.share', **share)
    assert not stale.ok and stale.json() == {'error':'stale_review'}
    page.set_viewport_size({'width':1360, 'height':920})
    chat()
    expect(replies).to_have_count(2)
    expect(replies.last).to_contain_text(ANSWER)
    opened = ok('session.open', id=saved['id'])
    greeting, answer = opened['turns']
    assert greeting['text'] == HELLO and greeting['reply'] == GREETING
    assert answer['text'] == GOAL and answer['reply'] == ANSWER and UNSHARED not in str(opened)
    assert [turn['tokens'] for turn in opened['turns']] == [23, 46]
    assert len(requests) == 3 and not errors
    usage(3, 1)
    info=ok('autonomy.get')
    assert info['current'] and info['current']['kind']=='openai'
    policy=dict(revision=info['revision'],current=None,limit=2,specialists=False,reads=[],replan=False)
    assert not post('autonomy.save',**policy,mode='independent').ok
    ok('autonomy.save',**dict(policy,current=info['current']),mode='review')
    draft(GOAL)
    page.click('#chat-public')
    page.wait_for_selector('#agent-approve')
    expect(page.locator('#agent-approve')).to_have_text('Выполнить один раз')
    usage(4, 1)
    assert not page.locator('#agent-result').count()
    print('R32: manual review stops before local read')
    r49_other_tab.exercise(page,ok)
    expect(page.locator('#send')).to_be_enabled()
    def login():
        ok('login',password=password)

    def restart(auth=True):
        global app
        app.terminate()
        app.wait(timeout=10)
        app=sp.Popen(run+['serve'])
        wait_ready()
        if auth:
            login()
    r33_cloud.exercise(page,ok,post,draft,usage,first,restart)
    r34_watch.exercise(page,ok,post,state,restart,login,ORIGIN,usage)
    r34_browser.exercise(page,ok,r34_watch.URL)
    usage(11,11)
    print('R34: chat shortcut, source consent, silent baseline, mobile pause, resume, delete and search draft OK')
    r35_route.exercise(page,ok,post,draft,usage,Peer,restart,ORIGIN)
    r36_send.exercise(page,ok,post,draft,usage,restart,ORIGIN,HELLO,GREETING,GOAL)
    r37_initiative.exercise(page,ok,post,state,restart,login,ORIGIN,usage)
    chat()
    r37_research.exercise(page,ok,post,usage)
    r37_research.unattended(page,ok,state,restart,login,ORIGIN,usage)
    r37_initiative.follow_up(page,ok,post,state,restart,login,ORIGIN,usage)
    chat()
    r37_browser.exercise(page,ok,r34_watch.URL)
    r37_interests.exercise(page,ok,post,ORIGIN)
    r42_focus.exercise(page,ok,post,state,restart,login,ORIGIN)
    chat()
    r42_browser.exercise(page,ok,ORIGIN)
    r43_gateway.exercise(page,ok,post,state,restart,login,ORIGIN,Peer)
    r43_browser.exercise(page,ok,post,state,restart,login,ORIGIN)
    r45_chat.exercise(page,ok,work,restart,chat,draft,usage,Peer,requests)
    page.set_viewport_size(dict(width=1360, height=920))
    def exercise_panel():
        r47_panel.exercise(ok,post,Peer,WEB_GOAL,WEB_RESULT,DEST,SELECTED,usage)
    r46_telegram.exercise(page, ok, restart, usage, Peer, DEST, login, exercise_panel, state)
    r47_presence.exercise(page)
    r49_tls.exercise(page,ok,post,DEST,Peer,restart,chat)
    r49_controls.exercise(page)
    r49_cloud_preview.exercise(page)
    count=len(Peer.seen)
    chat()
    page.fill('#draft','Что ты умеешь?')
    page.click('#send')
    expect(page.locator('.guide-answer').last).to_contain_text('Наблюдение')
    assert len(Peer.seen)==count
    page.fill('#draft','Можешь отслеживать теперь новости про ИИ, про ИИ технологии?')
    page.click('#send')
    expect(page.locator('.guide-answer')).to_have_count(2)
    assert len(Peer.seen)==count
    assert any('Можешь отслеживать теперь' in ok('session.open',id=entry['id'])['turns'][-1]['text']
               for entry in ok('session.list') if entry['count'])
    original=ok('watch.focus')
    page.fill('#draft','/настрой Перенеси мои сводки на 17 часов')
    page.click('#send')
    page.click('#guide-ask')
    page.wait_for_selector('#guide-apply')
    assert len(Peer.seen)==count+1 and ok('watch.focus')==original
    page.click('#guide-apply')
    expect(page.locator('.guide-answer').last).to_contain_text('Сохранено')
    assert ok('watch.focus')['digest']==17
    assert not post('guide.apply',ticket='fake').ok
    page.screenshot(path='target/r16-guide.png')
    print('Panel guide: local catalog, one reviewed model call, scoped confirmation and readback')
    count=len(Peer.seen)
    def command(text):
        page.fill('#draft',text)
        page.click('#send')
    for text in ('Мои задачи','Покажи очередь','Покажи лимиты'):
        previous=page.locator('.guide-answer').count()
        command(text)
        expect(page.locator('.guide-answer')).to_have_count(previous+1)
    expect(page.locator('.guide-answer').last).to_contain_text('Инструменты')
    command('Узнай погоду')
    expect(page.locator('.guide-answer').last).to_contain_text('город')
    command('Не надо!')
    expect(page.locator('.guide-answer').last).to_contain_text('отмен')
    command('Узнай погоду')
    expect(page.locator('.guide-answer').last).to_contain_text('город')
    command('Покажи лимиты')
    expect(page.locator('.guide-answer').last).to_contain_text('Инструменты')
    expect(page.locator('#guide-lookup')).to_have_count(0)
    assert len(Peer.seen)==count
    print('Local turns: cancellation and limits interrupt a pending city without lookup or inference')
    command('Сколько   будет 9-2?')
    expect(page.locator('.guide-answer').last).to_have_text('7',timeout=4000)
    assert len(Peer.seen)==count
    print('Shared router: spaced arithmetic reached the server without an inference')
    command('так глянь на яндексе погоду')
    expect(page.locator('.guide-answer').last).to_contain_text('город')
    command('МОСКВУ')
    expect(page.locator('.guide-answer').last).to_contain_text('Москва')
    command('погоду глянь в москве через яндекс погоду')
    expect(page.locator('.guide-answer').last).to_contain_text('yandex.ru')
    assert len(Peer.seen)==count
    print('Weather: colloquial source request and next-turn city stay local in the same chat')
    command('Погода в Казани')
    expect(page.locator('#guide-lookup')).to_be_visible()
    page.locator('.guide-answer').last.get_by_text('Отмена',exact=True).click()
    command('/модуль чистка: Уникальные строки по алфавиту')
    expect(page.locator('#guide-ask')).to_have_text('Разрешить подготовку модуля')
    assert len(Peer.seen)==count
    page.click('#guide-ask')
    expect(page.locator('#guide-apply')).to_have_text('Сохранить модуль')
    assert len(Peer.seen)==count+1
    page.click('#guide-apply')
    expect(page.locator('.guide-answer').last).to_contain_text('Сохранено')
    command('/запусти чистка: В\nА\nВ')
    expect(page.locator('.guide-answer').last).to_have_text('А\nВ')
    assert len(Peer.seen)==count+1
    reply=page.locator('.guide-answer').last.bounding_box()
    assert reply['y']+reply['height']<=page.locator('.compose').bounding_box()['y']+1
    page.screenshot(path='target/r16-modules.png')
    print('Owner modules: cancelled weather lookup, explicit permission, review and local replay')
    assert not errors


def wait_ready():
    for _ in range(100):
        try:
            with urllib.request.urlopen(ORIGIN, timeout=1):
                break
        except OSError:
            time.sleep(.1)
    else:
        raise AssertionError('missing gateway')


work = Path(sys.argv[1])
assert os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted' and os.geteuid() != 0
assert socket.if_nameindex() == [(1, 'lo')] and (work/'hosts').samefile('/etc/hosts')
assert (work/'ca.pem').samefile('/etc/ssl/certs/ca-certificates.crt')
assert socket.gethostbyname('cloud.example.') == '203.0.114.30'
assert socket.gethostbyname('api.telegram.org') == '203.0.114.30'
state = work/'panel'
run = ['/usr/bin/python3','-I','web/server.py','--state',state,'--binary','target/debug/jarvis','--origin',ORIGIN]
sp.run(run+['init'], check=True, stdout=sp.DEVNULL)
with http.server.ThreadingHTTPServer(('203.0.114.30',443), Peer) as peer, sync_playwright() as pw:
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(work/'peer.pem', work/'peer.key')
    peer.socket = tls.wrap_socket(peer.socket, server_side=True)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    app = sp.Popen(run+['serve'])
    try:
        wait_ready()
        browser = pw.chromium.launch(channel='chrome', headless=True)
        context = browser.new_context(viewport={'width':1360, 'height':920}, locale='ru-RU')
        exercise(context.new_page(), state)
        context.close()
        browser.close()
        print('R30: isolated TLS cloud chat, consent, redaction, single charge and saved reply OK')
    finally:
        app.terminate()
        app.wait(timeout=10)
        peer.shutdown()
