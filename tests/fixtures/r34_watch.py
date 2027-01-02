"""R34: one real idle scheduler, isolated HTTPS pages and a fresh owner session."""
import json
import sqlite3
import threading
import time
from urllib.parse import parse_qs

from playwright.sync_api import expect

URL='https://cloud.example/releases'
RULE={'topic':'Релизы Atlas','url':URL,'terms':['Atlas'],'minutes':60,'query':'','class':'public','background':True}
received=[]
arrived=threading.Event()
release=threading.Event()
revision=1
aside=1
hold=False


def serve(peer):
    assert not any(peer.headers.get(k) for k in ('Cookie','Authorization','Referer'))
    received.append(peer.path)
    if hold:
        arrived.set()
        release.wait(10)
    if peer.path=='/search':
        data=parse_qs(peer.rfile.read(int(peer.headers['Content-Length'])).decode())
        assert data=={'q':['Atlas release'],'format':['json']}
        results=[dict(title=f'Atlas {i}',url=f'https://news.example/release/{i}') for i in range(revision,0,-1)]
        body=json.dumps(dict(results=results))
        mime='application/json'
    else:
        assert peer.path=='/releases'
        mime='text/html'
        body=f'<nav>Atlas menu {aside}</nav><p>Weather {aside}</p><p>Atlas {revision}.0 опубликован</p>'
    peer.send_response(200)
    peer.send_header('Content-Type',mime+'; charset=utf-8')
    peer.end_headers()
    peer.wfile.write(body.encode())


def exercise(page,ok,post,state,restart,login,origin,usage):
    global revision,aside,hold
    assert ok('watch.list')==[]
    before=ok('session.list')
    for diff in (dict(minutes=True),dict(minutes=1),dict(background=1),dict(terms=['']),dict(grants=[]),
                 dict(url=URL+'?token=private'),dict(url='http://127.0.0.1/'),{'class':'private'},dict(query='foo')):
        assert not post('watch.add',**(RULE|diff)).ok
    assert not received
    def key(row):
        return dict(id=row['id'],revision=row['revision'])
    def settled(n):
        for _ in range(150):
            row,=ok('watch.list')
            if not row['running'] and row['checked'] and len(received)>=n:
                assert not row['error'],row
                return row
            time.sleep(.1)
        raise AssertionError((row,received))
    first=ok('watch.add',**RULE)
    row=settled(1)
    assert ok('session.list')==before and not post('watch.add',**RULE).ok
    assert not post('watch.check',**key(first)).ok
    aside=2
    ok('watch.check',**key(row))
    row=settled(2)
    assert ok('session.list')==before
    page.goto('about:blank')
    ok('logout')
    assert post('watch.list').status==401 and post('watch.add',**RULE).status==401
    assert post('watch.health').status==401
    probe=page.request.get(origin+'/health')
    assert probe.status==200 and not probe.body()
    print('Scheduler TLS: anonymous liveness only; diagnostics require owner login')
    # Advance only the disposable schedule, no production clock bypass or explicit run request.
    revision=2
    with sqlite3.connect(state/'sessions.sqlite3') as db:
        db.execute('UPDATE watches SET due=?',(int(time.time())+2,))
    arrived.clear()
    hold=True
    restart(False)
    try:
        assert arrived.wait(15) and received==['/releases']*3
    finally:
        hold=False
        release.set()
    login()
    row=settled(3)
    alert=ok('session.list')[0]
    assert alert['watch'] and alert['unread'] and alert['title']=='Наблюдение' and alert['count']==1
    chat=ok('session.open',id=alert['id'])
    notice,=chat['turns']
    assert 'Atlas 2.0' in notice['reply'] and 'Weather' not in notice['reply'] and notice['source']==URL
    restart()
    assert ok('session.list')[0]==alert
    ok('watch.check',**key(row))
    row=settled(4)
    assert ok('session.list')[0]==alert
    page.goto(origin)
    expect(page.locator('.watch-notice')).to_contain_text('Atlas 2.0')
    expect(page.locator('.watch-notice a')).to_have_attribute('href',URL)
    expect(page.locator('#draft')).to_be_visible()
    page.screenshot(path='target/r34-notice.png')
    page.fill('#draft','Не потерять этот текст')
    revision=3
    ok('watch.check',**key(row))
    row=settled(5)
    expect(page.locator('.watch-notice')).to_have_count(2,timeout=14000)
    assert page.input_value('#draft')=='Не потерять этот текст'
    page.set_viewport_size(dict(width=390,height=844))
    page.screenshot(path='target/r34-notice-mobile.png',full_page=True)
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    page.set_viewport_size(dict(width=1360,height=920))
    for _ in range(50):
        if not ok('session.list')[0]['unread']:
            break
        time.sleep(.1)
    assert not ok('session.list')[0]['unread']
    revision=4
    release.clear()
    hold=True
    arrived.clear()
    ok('watch.check',**key(row))
    try:
        assert arrived.wait(10)
        pending,=ok('watch.list')
        assert pending['running']
        ok('watch.pause',**key(pending))
    finally:
        hold=False
        release.set()
    paused,=ok('watch.list')
    assert not paused['enabled'] and not post('watch.check',**key(paused)).ok
    ok('watch.delete',**key(paused))
    search=dict(RULE,url='https://cloud.example/search',query='Atlas release')
    ok('watch.add',**search)
    row=settled(7)
    assert ok('session.list')[0]['count']==2
    ok('ctl.rules.pause')
    ok('watch.check',**key(row))
    for _ in range(120):
        blocked,=ok('watch.list')
        if blocked['error']=='watch_paused':
            break
        time.sleep(.1)
    assert blocked['error']=='watch_paused' and len(received)==7,blocked
    ok('ctl.rules.resume')
    row=blocked
    revision=5
    ok('watch.check',**key(row))
    row=settled(8)
    last=ok('session.open',id=chat['id'])['turns'][-1]
    assert 'Atlas 5' in last['reply'] and 'Atlas 4' not in last['reply']
    assert last['source']=='https://news.example/release/5' and received[-2:]==['/search']*2
    policy=ok('autonomy.get')
    settings={k:policy[k] for k in ('revision','current','specialists','limit','reads','replan','mode')}
    ok('autonomy.save',**dict(settings,mode='review',specialists=False,replan=False))
    stopped,=ok('watch.list')
    assert not stopped['enabled'] and not post('watch.resume',**key(stopped)).ok
    ok('watch.delete',**key(stopped))
    ok('autonomy.save',**dict(settings,revision=ok('autonomy.get')['revision']))
    usage(11,10)
    print('R34: idle check after logout, durable chat, live draft, filtered page, search, revoke and no inference OK')
