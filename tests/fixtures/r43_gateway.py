"""Hosted R30 peer: durable tasks, exclusive provider admission and local refusals."""
import json
import sqlite3
import threading
import time

import r34_watch

GOAL = 'Проверь список моих задач'
arrived = threading.Event()
release = threading.Event()
active = False


def response(body):
    messages = body['messages']
    if len(messages)==3:
        prompt,action,result = messages
        assert GOAL in prompt['content'] and action['tool_calls'][0]['function']['name']=='tasks'
        assert result['role']=='tool' and result['content']=='Список проверен'
        return dict(content='Список проверен [1].'),'stop'
    assert len(messages)==1
    prompt = messages[0]['content']
    if GOAL in prompt:
        assert [x['function']['name'] for x in body['tools']]==['memory','tasks']
        call = dict(index=0,id='tasks',type='function',function=dict(name='tasks',arguments='{}'))
        return dict(tool_calls=[call]),'tool_calls'
    assert 'tools' not in body and 'Atlas' in prompt
    ctx = json.loads(prompt.split('\n')[-1])
    arrived.set()
    assert release.wait(15)
    return dict(content=json.dumps(dict(level='note',quote=ctx['updates'][0],advice='compare'))),'stop'


def exercise(page,ok,post,state,restart,login,origin,peer):
    global active
    active = True
    page.goto('about:blank')
    config = ok('provider')
    policy = ok('autonomy.get')
    dest = dict(kind=config['kind'],base_url=config['base_url'],model=config['models']['t2'])
    request = {'class':'public','text':GOAL,'tier':'t2','destination':dest}
    usage = ok('ctl.summary')['usage']
    sent = len(peer.seen)
    ids = ok('jobs.cloud',**request,selected=[dict(builtin='memory',host='web'),dict(builtin='tasks')],
             session=dict(id=None,revision=0,context=False),background=True,revision=policy['revision'])['ids']
    for _ in range(120):
        worker = ok('jobs.open',id=ids[0])
        if worker['status'] not in ('running','queued'):
            break
        time.sleep(.1)
    assert worker['status']=='share', (worker['status'],worker.get('error'))
    assert json.loads(worker['events'][0]['result'])==ok('ctl.tasks')
    restart()
    assert ok('jobs.open',id=ids[0])['status']=='share'
    assert len(peer.seen)==sent+1 and ok('ctl.summary')['usage']['tool']['used']==usage['tool']['used']+1
    ok('jobs.cancel',id=worker['id'],revision=worker['revision'])
    print('R43: background task listing, disclosure gate and no replay OK')

    grant = dict(revision=policy['revision'],current=policy['current'],tier='t1',public=True)
    plan = dict(goal='Atlas',priority='normal',days=3,verify='',offset=0,digest=9,analysis=grant)
    ok('watch.add',**r34_watch.RULE,initiative=plan)
    for _ in range(120):
        row, = ok('watch.list')
        if row['checked'] and not row['running']:
            break
        time.sleep(.1)
    assert row['checked'] and not row['error']
    r34_watch.revision += 1
    ok('watch.check',id=row['id'],revision=row['revision'])
    try:
        assert arrived.wait(12)
        busy = post('chat',**request)
        assert busy.status==429 and busy.json()['error']=='busy'
        assert len(peer.seen)==sent+2
    finally:
        release.set()
    for _ in range(120):
        row, = ok('watch.list')
        if row['notes'] and not row['running']:
            break
        time.sleep(.1)
    assert row['notes'] and not row['error']
    ok('ctl.rules.pause')
    marker = 'Atlas: paused pending review'
    with sqlite3.connect(state/'sessions.sqlite3') as db:
        db.execute('UPDATE initiatives SET investigation=?,claimed=0',
                   (json.dumps([dict(text=marker,url=r34_watch.URL)]),))
    restart()
    for _ in range(120):
        row, = ok('watch.list')
        if row['error']=='watch_paused':
            break
        time.sleep(.1)
    assert row['error']=='watch_paused' and len(peer.seen)==sent+2
    with sqlite3.connect(state/'sessions.sqlite3') as db:
        data,claimed = db.execute('SELECT investigation,claimed FROM initiatives').fetchone()
        assert data and marker in data and not claimed
    ok('ctl.rules.resume')
    for _ in range(120):
        row, = ok('watch.list')
        if marker in str(row['notes']):
            break
        time.sleep(.1)
    assert marker in str(row['notes']) and len(peer.seen)==sent+3
    ok('watch.delete',id=row['id'],revision=row['revision'])
    print('R43: foreground busy, pause before assessment, resume once OK')

    def wait_agent(status):
        for _ in range(120):
            current = ok('agent.status')
            if current['status']!='running':
                break
            time.sleep(.1)
        assert current['status']==status, (current['status'],current.get('error'))
        return current

    # A changed provider limit routes the saved chat to interactive review.
    fields = {k:config[k] for k in ('kind','base_url','models','allow_public','direct_send','limit','max_output')}
    ok('save_provider',**dict(fields,max_output=2048))
    assert ok('autonomy.get')['stale']
    sent = len(peer.seen)
    usage = ok('ctl.summary')['usage']
    ok('agent.chat',**request,selected=[dict(builtin='memory',host='web'),dict(builtin='tasks')],
       session=dict(id=None,revision=0,context=False),autonomous=True)
    waiting = wait_agent('share')
    assert json.loads(waiting['events'][0]['result'])==ok('ctl.tasks')
    assert len(peer.seen)==sent+1 and peer.seen[-1]['max_tokens']==2048
    # The owner lowers the cap in another tab before approving the excerpt.
    ok('save_provider',**fields)
    ok('agent.share',id=waiting['id'],ticket=waiting['ticket'],text='Список проверен',**{'class':'public'})
    done = wait_agent('done')
    assert len(peer.seen)==sent+2 and peer.seen[-1]['max_tokens']==config['max_output']
    turn, = ok('session.open',id=done['saved']['id'])['turns']
    assert turn['reply']=='Список проверен [1].' and turn['tokens']==46
    after = ok('ctl.summary')['usage']
    assert after['tool']['used']==usage['tool']['used']+1
    assert after['inference']['used']==usage['inference']['used']+46
    print('R43: lower output cap at share, saved answer and no repeated tasks read OK')
