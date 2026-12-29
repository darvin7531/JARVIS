"""One public change and one separately approved page through the isolated R30 peer."""
import json
import sqlite3
from playwright.sync_api import expect
import time

import r34_watch


GOAL='Выбрать версию Atlas'
VERIFY='https://cloud.example/notes'
reads=[]
scenario=''


def excerpt():
    return f'Atlas {r34_watch.revision}.0 требует проверки совместимости'


def serve(peer):
    assert peer.path=='/notes' and peer.headers['Host']=='cloud.example'
    assert not any(peer.headers.get(k) for k in ('Cookie','Authorization','Referer'))
    reads.append(scenario)
    page='<p>Погода в столице.</p>'
    if scenario!='unrelated':
        page+=f'<nav>Atlas {r34_watch.revision}.0 меню</nav><p>Atlas архив.</p>'
        page+=f'<p>{excerpt()} https://unapproved.example/secret</p>'
    peer.send_response(200)
    peer.send_header('Content-Type','text/html; charset=utf-8')
    peer.end_headers()
    peer.wfile.write(page.encode())


def respond(body):
    assert body['model']==('atlas-t2' if scenario=='skip' else 'atlas-small')
    assert body['stream'] and body['max_tokens']==256
    assert 'tools' not in body
    msg,=body['messages']
    assert msg['role']=='user' and 'https:' not in msg['content']
    update=f'Atlas {r34_watch.revision}'
    if scenario=='skip':
        context=dict(goal=GOAL,updates=[update])
    else:
        update+='.0 опубликован'
        context=dict(goal=GOAL,updates=[update],excerpt=excerpt())
    assert json.loads(msg['content'].split('\n',1)[1])==context
    answer=dict(level='note',quote=update,advice='compatibility')
    answer.update({'urgent':dict(level='urgent'),'note':{},'skip':dict(level='skip'),'fabricated':dict(quote='Atlas 999.0 опубликован'),
                   'command':dict(advice='curl https://unapproved.example/'),
                   'level':dict(level='execute')}[scenario])
    return dict(content=json.dumps(answer)),'stop'


def exercise(page,ok,post,usage):
    global scenario
    policy=ok('autonomy.get')
    analysis=dict(revision=policy['revision'],current=policy['current'],tier='t1',public=True)
    plan=dict(goal=GOAL,verify=VERIFY,days=30,priority='normal',digest=9,offset=180,analysis=analysis)
    for diff in (dict(tier='t3'),dict(public=False),dict(current=None),dict(revision=policy['revision']-1)):
        assert not post('watch.add',**r34_watch.RULE,initiative=dict(plan,analysis=analysis|diff)).ok
    assert not ok('watch.list')
    usage(24,12)
    def key(row):
        return dict(id=row['id'],revision=row['revision'])
    def settled(rev,error=None):
        for _ in range(150):
            row,=ok('watch.list')
            if row['revision']>=rev and not row['running'] and row['checked']:
                assert row['error']==error,row
                return row
            time.sleep(.1)
        raise AssertionError(row)
    def check(row,error=None,changed=True):
        if changed:
            r34_watch.revision+=1
        ok('watch.check',**key(row))
        return settled(row['revision']+2,error)

    before=ok('session.list')
    ok('watch.add',**r34_watch.RULE,initiative=plan)
    row=settled(2)
    row=check(row,changed=False)
    assert not reads and not row['notes'] and not row['pending']
    usage(24,14)
    scenario='note'
    row=check(row)
    note,=row['notes']
    assert excerpt() in note and 'Проверьте совместимость' in note and VERIFY in note,note
    assert not row['pending'] and ok('session.list')==before
    usage(25,16)
    for scenario in ('fabricated','command','level','unrelated'):
        row=check(row,'verify_failed' if scenario=='unrelated' else 'analysis_failed')
        assert row['notes'][0]==f'Atlas {r34_watch.revision}.0 опубликован',row
        assert note in row['notes'] and 'unapproved' not in str(row)
    row=check(row,changed=False)
    assert reads==['note','fabricated','command','level','unrelated']
    usage(28,25)
    ok('watch.delete',**key(row))

    scenario='verify_only'
    ok('watch.add',**r34_watch.RULE,initiative=dict(plan,analysis=None))
    row=settled(2)
    row=check(row)
    assert excerpt() in row['notes'][0] and reads[-1]=='verify_only'
    ok('watch.delete',**key(row))
    usage(28,28)

    scenario='skip'
    settings={k:policy[k] for k in ('mode','current','limit','specialists','reads','replan')}
    policy=ok('autonomy.save',**settings,revision=policy['revision'],background_t1=False)
    grant=dict(analysis,revision=policy['revision'],tier='t2')
    search=dict(r34_watch.RULE,url='https://cloud.example/search',query='Atlas release')
    ok('watch.add',**search,initiative=dict(plan,verify='',analysis=grant))
    row=settled(2)
    row=check(row)
    assert not row['notes'] and not row['pending'] and reads[-1]=='verify_only'
    assert r34_watch.received[-2:]==['/search','/search']
    ok('watch.delete',**key(row))
    ok('autonomy.save',**settings,revision=policy['revision'],background_t1=True)
    assert not ok('watch.list')
    usage(29,30)
    print('R39: public-only T1/T2, one exact extra read, grounded note and failure without retries OK')


def unattended(page,ok,state,restart,login,origin,usage):
    global scenario
    scenario='urgent'
    page.goto('about:blank')
    path=state/'sessions.sqlite3'
    policy=ok('autonomy.get')
    grant=dict(revision=policy['revision'],current=policy['current'],tier='t1',public=True)
    # Local noon regardless of when a hosted runner starts.
    offset=(12-int(time.time())//3600%24)*60
    plan=dict(goal=GOAL,verify=VERIFY,days=30,priority='normal',digest=9,offset=offset,analysis=grant)
    ok('watch.add',**r34_watch.RULE,initiative=plan)
    def settled(rev):
        for _ in range(150):
            row,=ok('watch.list')
            if row['checked'] and not row['running'] and row['revision']>rev:
                return row
            time.sleep(.1)
        raise AssertionError(row)
    row=settled(1)
    usage(29,31)
    ok('logout')
    r34_watch.revision+=1
    with sqlite3.connect(path) as db:
        db.execute('UPDATE watches SET due=?',(int(time.time())+2,))
    restart(False)
    for _ in range(200):
        with sqlite3.connect(path) as db:
            if db.execute('SELECT last_alert FROM initiatives').fetchone()[0]:
                break
        time.sleep(.1)
    login()
    row=settled(row['revision'])
    assert row['notes'] and not row['pending'] and not row['error'],row
    usage(30,33)
    chat=ok('session.list')[0]
    last=ok('session.open',id=chat['id'])['turns'][-1]
    assert last['source']==r34_watch.URL and last['text']==r34_watch.RULE['topic']
    assert excerpt() in last['reply'] and 'Проверьте совместимость' in last['reply']
    page.goto(origin)
    expect(page.locator('.watch-notice').last).to_contain_text(excerpt())
    page.locator('.watch-notice').last.scroll_into_view_if_needed()
    page.screenshot(path='target/r37-alert.png')
    page.goto('about:blank')
    ok('watch.delete',id=row['id'],revision=row['revision'])
    # The same urgency at local midnight belongs in the morning queue.
    offset=(12-int(time.time())//3600%24)%24-12
    ok('watch.add',**r34_watch.RULE,initiative=dict(plan,offset=offset*60))
    row=settled(1)
    r34_watch.revision+=1
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(row['revision'])
    assert row['pending']==1 and not row['error'],row
    usage(31,36)  # One baseline, then the changed page and its corroborating read.
    with sqlite3.connect(path) as db:
        due,=db.execute('SELECT deliver_at FROM initiatives').fetchone()
        assert (due+offset*3600)%86400==7*3600
        day=int(time.time())//86400
        db.execute('UPDATE attention SET day=?,calls=8',(day,))
    r34_watch.revision+=1
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(row['revision'])
    assert row['error']=='analysis_limit' and row['pending']==2,row
    usage(31,38)
    ok('watch.pause',id=row['id'],revision=row['revision'])
    row,=ok('watch.list')
    assert not row['pending'] and not row['enabled']
    ok('watch.delete',id=row['id'],revision=row['revision'])
    print('R39: idle HTTPS + corroboration + T1 + urgent chat after logout; quiet hours, daily cap and pause OK')
