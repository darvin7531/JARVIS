"""Real panel, ledger and TLS transport. The provider alone is a fixture."""
import json
import time
import threading


ARRIVED = threading.Event()
RELEASE = threading.Event()
MARK = 'R49-approved-'
ANSWER = 'Зафиксировано: запуск орбиты в пятницу.'


def respond(body):
    messages = body['messages']
    assert len(messages)==1 and messages[0]['role']=='user'
    text = messages[0]['content']
    if text.startswith(MARK):
        if text==MARK+'15':
            assert RELEASE.is_set(), 'overlapping metered calls'
        return dict(content='Принято.'),'stop'
    assert MARK+'00' in text and 'R49-private' not in text and MARK+'15' not in text
    assert 'tools' not in body
    ARRIVED.set()
    assert RELEASE.wait(15)
    return dict(content=ANSWER),'stop'


def exercise(page,ok,post,dest,peer,restart,chat):
    page.goto('about:blank')
    start = len(peer.seen)
    used = ok('ctl.summary')['usage']['inference']['used']
    key = dict(id=None,revision=0)
    def send(text):
        data = dict(tier='t2',destination=dest,text=text,session=dict(key,context=False))
        data['class'] = 'public'
        frame = json.loads(post('chat',**data).text().splitlines()[-1])
        assert 'ok' in frame,frame.get('error')
        assert frame['ok']['input_tokens']==14
        key.update({k:frame['ok']['session'][k] for k in key})
    send(MARK+'R49-private')
    info = ok('session.prepare',**key)
    assert not info['enabled'] and info['target']==dest
    settings = dict(key,enabled=True,target=dest,version=info['revision'])
    assert not post('session.prepare.save',**dict(settings,target=dict(dest,model='wrong'))).ok
    ok('session.prepare.save',**settings)
    for i in range(15):
        send(MARK+f'{i:02d}')
    try:
        assert ARRIVED.wait(12), 'no idle preparation'
        assert ok('session.prepare',**key)['status']=='running'
        quick = ok('session.prepare',**key,refresh=True)
        assert quick['status']=='running' and 'target' not in quick
        assert ok('session.open',id=key['id'])['count']==16
        assert len(peer.seen)==start+17
        # Submit the next owner request before releasing the metered summary.
        release = threading.Timer(1,RELEASE.set)
        release.start()
        try:
            send(MARK+'15')
            assert RELEASE.is_set()
        finally:
            release.cancel()
    finally:
        RELEASE.set()
    for _ in range(150):
        ready = ok('session.prepare',**key)
        if ready['status']=='ready':
            break
        time.sleep(.1)
    assert ready['status']=='ready',ready['status']
    assert ready['tokens']==23 and ANSWER in ready['summary']
    assert len(peer.seen)==start+18
    assert ok('ctl.summary')['usage']['inference']['used']==used+18*23
    restart()
    assert ok('session.prepare',**key)==ready
    original = ok('session.open',id=key['id'])
    assert original['count']==17 and original['turns'][-1]['text']==MARK+'15'
    assert len(peer.seen)==start+18
    ok('session.prepare.save',**dict(key,revision=1),version=ready['revision'],enabled=False,target=None)
    assert not ok('session.prepare',**key)['enabled']
    chat()
    print('R49: one metered summary, private prefix and recent tail excluded, restart without replay')
