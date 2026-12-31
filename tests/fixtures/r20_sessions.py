"""Exercise durable chat through the real owner gateway, provider and a panel restart."""
from panel_nav import settings
import http.server
import r49_long_chat
import json
import os
from pathlib import Path
import secrets
import subprocess as sp
import tempfile
import threading
import time
import urllib.request

from playwright.sync_api import sync_playwright, expect


class Peer(http.server.BaseHTTPRequestHandler):
    seen = []
    waiting = threading.Event()
    release = threading.Event()

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.path == '/v1/chat/completions'
        self.seen.append(data)
        last = data['messages'][-1]['content']
        if last=='А второй?':
            self.waiting.set()
            assert self.release.wait(15)
        answer = {'Варианты': '1. Сервер 2. Ноутбук', 'А второй?': 'Ноутбук',
                  'Без записи': 'temporary-reply', 'Обрыв': 'provisional-only'}.get(last, 'Готово')
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':{'content':answer},
                                   'finish_reason':'length' if last=='Обрыв' else 'stop'}]},
                      {'choices':[], 'usage':{'prompt_tokens':21,'completion_tokens':9,'total_tokens':30}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer, start, stop):
    origin = 'http://127.0.0.1:18169'
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        page = browser.new_page(viewport={'width':1360,'height':920})
        page.set_default_timeout(9000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.on('dialog',lambda dialog: dialog.accept())
        def post(op, **data):
            return page.request.post(origin+'/api',data=dict(op=op,data=data),
                                     headers={'Origin':origin,'X-Panel':'1'})
        def ok(op, **data):
            response=post(op,**data)
            assert response.status==200,(op,response.status,response.json().get('error'))
            return response.json()['ok']
        def chats(query=''):
            return ok('session.list',query=query)
        def send(text):
            page.fill('#draft',text);page.click('#send')
            expect(page.locator('#send')).to_be_enabled()
        def wait_panel():
            for _ in range(100):
                try:
                    with urllib.request.urlopen(origin,timeout=1):
                        break
                except OSError:
                    time.sleep(.1)
            page.goto(origin)
            assert post('session.list',query='').status==401
        wait_panel()
        login=secrets.token_urlsafe(24)
        page.fill('#invite',(state/'invite').read_text().strip())
        page.fill('#password',login);page.click('#enter');settings(page,'models');page.wait_for_selector('#kind')
        assert chats()==[]
        url=f'http://127.0.0.1:{peer.server_port}/v1'
        page.select_option('#kind','local');page.fill('#endpoint',url)
        for tier in ['t1','t2','t3']:
            page.fill('#'+tier,'lab-'+tier)
        page.click('#save');send('Варианты')
        expect(page.locator('.reply .bubble')).to_have_text('1. Сервер 2. Ноутбук')
        assert (state/'sessions.sqlite3').stat().st_mode & 0o077 == 0
        first,=chats('ноУтБук')
        assert first['count']==1 and first['revision']==1
        assert Peer.seen[-1]['messages']==[dict(role='user',content='Варианты')]
        stop();start();wait_panel()
        page.fill('#password',login);page.click('#enter')
        expect(page.locator('.reply .bubble')).to_have_text('1. Сервер 2. Ноутбук')
        assert not page.is_checked('#session-context') and len(Peer.seen)==1
        settings(page);page.check('#session-context');page.select_option('#tier','t1')
        assert not page.is_checked('#session-context')
        page.select_option('#tier','t2');page.check('#session-context');page.click('#settings-close')
        page.fill('#draft','А второй?');page.click('#send')
        try:
            assert Peer.waiting.wait(8)
            # The model is still running. Reads must return the last complete turn without taking its lock.
            assert [c['id'] for c in chats()]==[first['id']] and ok('session.open',id=first['id'])['count']==1
            assert post('session.delete',id=first['id'],revision=1).status==429
        finally:
            Peer.release.set()
        expect(page.locator('#send')).to_be_enabled()
        assert Peer.seen[-1]['messages']==[dict(role='user',content='Варианты'),
            dict(role='assistant',content='1. Сервер 2. Ноутбук'),dict(role='user',content='А второй?')]
        settings(page);page.click('#session-rename');page.fill('#session-title','Мои устройства');page.click('#session-save')
        expect(page.get_by_text('Мои устройства',exact=True).first).to_be_visible()
        active,=chats('УСТРОЙСТВА')
        assert active['revision']==3 and active['count']==2
        assert ok('session.open',id=first['id'])['turns'][1]['reply']=='Ноутбук'
        expect(page.locator('#conversations [aria-current=page]')).to_have_text('Мои устройства')
        assert page.locator('aside [data-page],#chat-assistant').count()==0
        assert page.locator('.compose button:visible').count()==2
        assert page.locator('#settings').bounding_box()['y']>page.viewport_size['height']-100
        page.screenshot(path='target/r20-resume.png',full_page=True)
        page.click('#session-new');expect(page.locator('.mine')).to_have_count(0)
        settings(page);page.check('#session-temporary');page.click('#settings-close');send('Без записи')
        expect(page.locator('.reply .bubble')).to_have_text('temporary-reply')
        assert chats('temporary')==[] and len(chats())==1
        assert 'tools' not in Peer.seen[-1] and not page.locator('#chat-assistant').is_visible()
        page.click('#session-new');expect(page.locator('.mine')).to_have_count(0)
        send('Другой разговор')
        assert len(chats())==2 and len(Peer.seen[-1]['messages'])==1
        page.keyboard.press('Control+k');expect(page.locator('#session-search')).to_be_focused()
        page.keyboard.press('Escape');expect(page.locator('#session-search')).to_be_hidden()
        page.screenshot(path='target/r31-chat.png')
        page.fill('#draft','Не потерять черновик')
        settings(page)
        assert page.locator('#preferences [data-page]').count()==18
        page.screenshot(path='target/r31-settings.png')
        page.keyboard.press('Escape')
        assert page.input_value('#draft')=='Не потерять черновик'
        page.fill('#draft','')
        page.set_viewport_size({'width':390,'height':844})
        page.screenshot(path='target/r31-mobile.png')
        page.click('header .menu')
        expect(page.locator('#conversations .session-item')).to_have_count(2)
        assert page.locator('aside button:visible').all_inner_texts()==['Новый чат','Другой разговор','Мои устройства','Настройки']
        settings_button=page.locator('#settings').bounding_box()
        assert 750<settings_button['y']<844-settings_button['height']
        page.screenshot(path='target/r31-drawer.png')
        expect(page.locator('#session-search')).to_be_hidden()
        page.click('#settings');page.click('#find-chat')
        page.fill('#session-search','ВТОРОЙ')
        expect(page.locator('.session-item')).to_have_count(1)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r20-search.png',full_page=True)
        page.locator('.session-item').click();expect(page.locator('.mine')).to_have_count(2)
        assert not page.is_checked('#session-context')
        ok('ctl.register',host='web')
        ok('ctl.note.add',host='web',text='Маркер из памяти: Atlas',public=True)
        before=len(Peer.seen)
        settings(page);page.click('#session-memory');page.fill('#session-query','Atlas');page.click('#session-find')
        page.locator('.session-note').first.click()
        assert 'Маркер из памяти' in page.input_value('#draft')
        assert len(Peer.seen)==before and chats('Atlas')==[]
        page.fill('#draft','');page.set_viewport_size({'width':1360,'height':920})
        dest=dict(kind='local',base_url=url,model='lab-t2')
        req={'tier':'t2','class':'public','text':'follow','destination':dest}
        bound=dict(id=first['id'],revision=active['revision'],context=True)
        for patch in [dict(revision=1),dict(context=1),dict(context='yes'),dict(history=[]),dict(id='unknown')]:
            assert post('chat',**req,session=dict(bound,**patch)).status>=400
        assert post('chat',**req,history=[dict(text='h',reply='r')]).status>=400
        assert post('chat',**dict(req,destination=dict(dest,kind='openai',base_url='https://cloud.example.org/v1')),
                    session=bound).status>=400
        assert post('session.delete',id=first['id'],revision=1).status>=400
        assert len(Peer.seen)==before
        def turn(text, use):
            response=post('chat',**dict(req,text=text),session=dict(bound,context=use))
            frame=json.loads(response.text().splitlines()[-1])
            assert 'ok' in frame,frame.get('error')
            meta=frame['ok']['session']
            bound['revision']=meta['revision']
            return meta
        turn('Скрытый контекст',False)
        assert Peer.seen[-1]['messages']==[dict(role='user',content='Скрытый контекст')]
        assert chats('%')==[]
        big='Начало '+('Ж'*13000)+' конец'
        turn(big,False);turn('Последний '+big,False)
        compact=turn('Продолжай',True)
        messages=Peer.seen[-1]['messages']
        assert compact['compacted'] and compact['used']>0 and len(messages)==2*compact['used']+1
        assert sum(len(m['content'].encode()) for m in messages[:-1])<=32768
        assert messages[-3]['content'].startswith('Последний') and messages[-1]['content']=='Продолжай'
        assert 'Другой разговор' not in str(messages) and 'Atlas' not in str(messages)
        assert messages[0]['content']=='Варианты' and ' […] ' in messages[-3]['content']
        assert ok('session.open',id=first['id'])['turns'][-3]['text']==big
        failed=post('chat',**dict(req,text='Обрыв'),session=bound)
        assert 'error' in json.loads(failed.text().splitlines()[-1])
        assert chats('provisional-only')==[] and chats('Обрыв')==[]
        assert ok('session.open',id=first['id'])['revision']==bound['revision']
        page.locator('#conversations .session-item',has_text='Мои устройства').click();expect(page.locator('.mine')).to_have_count(6)
        settings(page);page.click('#session-delete');expect(page.locator('.mine')).to_have_count(0)
        expect(page.locator('#conversations .session-item')).to_have_count(1)
        assert chats('Варианты')==[] and len(chats())==1
        assert chats('Ноутбук')==[] and chats('Мои устройства')==[]
        assert post('session.open',id=first['id']).status>=400
        # When pair count, not byte size, drives compaction retain relevant older replies.
        remaining,=chats()
        bound.update(id=remaining['id'],revision=remaining['revision'])
        turn('Срок сдачи: пятница',False)
        for n in range(16):
            turn(f'Пункт {n}',False)
        summary=turn('Когда срок сдачи?',True)
        sent=Peer.seen[-1]['messages']
        assert summary['used']==16 and summary['compacted']
        assert sent[0]['content']=='Другой разговор' and sent[2]['content']=='Срок сдачи: пятница'
        assert sent[-3]['content']=='Пункт 15' and len(sent)==33
        r49_long_chat.exercise(page,ok,post,dest,Peer.seen)
        assert not errors,errors
        assert not any(b'temporary-reply' in f.read_bytes() or b'provisional-only' in f.read_bytes()
                       for f in state.glob('sessions.sqlite3*'))
        browser.close()


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d,http.server.HTTPServer(('127.0.0.1',0),Peer) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    run=['/usr/bin/python3','-I','web/server.py','--state',d,'--binary','target/debug/jarvis',
         '--origin','http://127.0.0.1:18169']
    sp.run(run+['init'],check=True)
    def start():
        global app
        app=sp.Popen(run+['serve'])
    def stop():
        app.terminate();app.wait(timeout=10)
    start()
    try:
        exercise(Path(d),peer,start,stop)
    finally:
        stop();peer.shutdown()
