"""Exercise proactive work through the isolated owner gateway."""
import sqlite3
import time
import r34_watch


def exercise(page,ok,post,state,restart,login,origin,usage):
    page.goto('about:blank')
    info=ok('watch.interests')
    assert info==dict(enabled=False,revision=0,items=[]),info
    assert not post('watch.learn',enabled=1,revision=0).ok
    assert not post('watch.learn',enabled=True,revision=1).ok
    policy=ok('autonomy.get')
    ok('autonomy.save',mode='independent',revision=policy['revision'],current=policy['current'],
       limit=2,specialists=False,reads=[],replan=False,background_t1=True)
    goal=dict(goal='Выбрать версию Atlas',verify='https://cloud.example/notes',
              days=30,priority='normal',digest=9,offset=180,analysis=None)
    for diff in (dict(days=0),dict(digest=24),dict(verify='http://127.0.0.1/'),dict(analysis=True)):
        assert not post('watch.add',**r34_watch.RULE,initiative=goal|diff).ok
    policy=ok('autonomy.get')
    grant=dict(revision=policy['revision'],current=policy['current'],tier='t1',public=True)
    for diff in (dict(tier='t2'),dict(public=1),dict(revision=policy['revision']-1),dict(current=None)):
        assert not post('watch.add',**r34_watch.RULE,initiative=goal|dict(analysis=grant|diff)).ok
    assert not ok('watch.list')
    usage(16,12)


def follow_up(page,ok,post,state,restart,login,origin,usage):
    page.goto('about:blank')
    start=ok('ctl.summary')['usage']
    path=state/'sessions.sqlite3'
    rowkey=lambda r:dict(id=r['id'],revision=r['revision'])
    def settled(rev):
        for _ in range(150):
            row,=ok('watch.list')
            if row['revision']>rev and not row['running'] and row['checked']:
                assert not row['error'],row
                return row
            time.sleep(.1)
        raise AssertionError(row)
    goal=dict(goal='Сравнить релизы Atlas',verify='',days=30,priority='normal',
              digest=(int(time.time())//3600+2)%24,offset=0,analysis=None)
    before=ok('session.list')
    ok('watch.add',**r34_watch.RULE,initiative=goal)
    row=settled(1)
    assert row['pending']==0 and row['until']>row['next']
    for _ in range(2):
        ok('watch.check',**rowkey(row))
        row=settled(row['revision'])
    assert row['next']-row['checked']>3600
    r34_watch.revision+=1
    ok('watch.check',**rowkey(row))
    row=settled(row['revision'])
    assert row['pending']==1 and ok('session.list')==before
    assert not post('watch.feedback',**rowkey(row),value='send').ok
    ok('logout')
    with sqlite3.connect(path) as db:
        db.execute('UPDATE initiatives SET deliver_at=1')
    restart(False)
    for _ in range(100):
        with sqlite3.connect(path) as db:
            if db.execute('SELECT deliver_at FROM initiatives').fetchone()==(None,):
                break
        time.sleep(.1)
    login()
    chat=ok('session.list')[0]
    last=ok('session.open',id=chat['id'])['turns'][-1]
    assert 'Сводка' in last['text'] and 'Atlas' in last['reply'] and last['source']==r34_watch.URL,last
    restart()
    assert ok('session.list')[0]==chat
    row,=ok('watch.list')
    assert row['pending']==0
    # An interrupted external operation must never replay on restart.
    with sqlite3.connect(path) as db:
        db.execute('UPDATE initiatives SET claimed=1, investigation=?',('[{"text":"Replay","url":"https://cloud.example/releases"}]',))
        db.execute('UPDATE watches SET running=1')
    restart()
    row,=ok('watch.list')
    assert row['error']=='interrupted' and not row['running'] and not row['pending']
    assert row['notes'].count('Replay')==1
    ok('watch.feedback',**rowkey(row),value='less')
    assert not post('watch.feedback',**rowkey(row),value='more').ok
    row,=ok('watch.list')
    r34_watch.revision+=1
    ok('watch.check',**rowkey(row))
    row=settled(row['revision'])
    assert row['notes'] and not row['pending'] and ok('session.list')[0]==chat
    ok('watch.feedback',**rowkey(row),value='done')
    row,=ok('watch.list')
    assert not row['enabled'] and not post('watch.resume',**rowkey(row)).ok
    ok('watch.delete',**rowkey(row))
    # A local stop instruction must not become a paid provider turn.
    ok('watch.add',**r34_watch.RULE)
    settled(1)
    page.goto(origin)
    page.fill('#draft','Больше не следи за Релизы Atlas')
    page.press('#draft','Enter')
    for _ in range(80):
        stopped,=ok('watch.list')
        if not stopped['enabled']:
            break
        time.sleep(.1)
    assert not stopped['enabled']
    ok('watch.delete',**rowkey(stopped))
    end=ok('ctl.summary')['usage']
    assert end['inference']['used']==start['inference']['used']
    assert end['tool']['used']==start['tool']['used']+6
    print('R38/R40/R41: adaptive checks, idle digest after logout, feedback, completion and no replay OK')
