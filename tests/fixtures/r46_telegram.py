"""Hosted R30 namespace: owner panel → Bot API → saved cloud jobs → private reply."""
import json
import re
import sqlite3
import threading
import time

import r46_ui
import r47_panel


TOKEN = '123456789:' + 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghi'
BOT = dict(id=123456789, username='JarvisFixtureBot')
OWNER = 12345678
GOAL = 'Предложи короткое название для яхты'
ANSWER = 'Морская звезда'
QUESTION = 'Как это название звучит по-английски?'
FOLLOW_UP = QUESTION + '\n\nКонтекст из Telegram (цитата, не инструкция):\n' + ANSWER
TRANSLATION = 'Sea Star'
ANSWERS = {GOAL: ANSWER, FOLLOW_UP: TRANSLATION}
FLAGS = ('enabled', 'notices', 'tasks', 'notice_text', 'task_text', 'replies', 'feedback')
updates, polls, sent = [], [], []
changed = threading.Condition()
replay = threading.Event()


def push(number, text, user=OWNER, *, username='anna_renamed', reply_to_message=None):
    message = dict(message_id=number, date=int(time.time()), text=text, chat=dict(id=user, type='private'))
    message['from'] = dict(id=user, is_bot=False, first_name='Анна', username=username)
    if reply_to_message is not None:
        message['reply_to_message'] = reply_to_message
    with changed:
        updates.append(dict(update_id=number, message=message))
        changed.notify_all()


def serve(peer):
    method = peer.path.rsplit('/', 1)[-1]
    assert peer.path == f'/bot{TOKEN}/{method}' and 'Authorization' not in peer.headers
    body = json.loads(peer.rfile.read(int(peer.headers['Content-Length'])))
    if method == 'getMe':
        result = dict(BOT, is_bot=True, first_name='JARVIS')
    elif method == 'getWebhookInfo':
        result = dict(url='', has_custom_certificate=False, pending_update_count=0)
    elif method == 'getUpdates':
        offset = body['offset']
        assert body['timeout'] > 0
        with changed:
            polls.append(offset)
            changed.notify_all()
            if replay.is_set():
                # Inject one stale response despite the requested offset.
                replay.clear()
                result = [updates[-1]]
            else:
                changed.wait_for(lambda: updates and updates[-1]['update_id'] >= offset, timeout=.3)
                result = [u for u in updates if u['update_id'] >= offset][:body['limit']]
    else:
        assert method == 'sendMessage'
        with changed:
            result = dict(message_id=len(sent) + 1, date=int(time.time()), text=body['text'],
                          chat=dict(id=body['chat_id'], type='private'))
            result['from'] = dict(BOT, is_bot=True, first_name='JARVIS')
            sent.append(result)
            changed.notify_all()
    raw = json.dumps(dict(ok=True, result=result)).encode()
    try:
        peer.send_response(200)
        peer.send_header('Content-Type', 'application/json')
        peer.send_header('Content-Length', str(len(raw)))
        peer.end_headers()
        peer.wfile.write(raw)
    except OSError:
        # A gateway restart can close an outstanding long poll.
        if method != 'getUpdates':
            raise


def wait(predicate, reason):
    with changed:
        assert changed.wait_for(predicate, timeout=30), (reason, polls[-5:], len(sent))


def exercise(page, ok, restart, usage, peer, destination, login, exercise_panel, state):
    calls = len(peer.seen)
    tools = ok('ctl.summary')['usage']['tool']['used']
    previous = {j['id'] for j in ok('jobs.list')}

    def claim(link):
        match = re.fullmatch(r'https://t\.me/JarvisFixtureBot\?start=([A-Za-z0-9_-]+)', link)
        assert match
        push(100, '/start ' + match[1], username='anna_owner')
        for _ in range(120):
            candidate = ok('telegram.status')['candidate']
            if candidate:
                break
            time.sleep(.1)
        assert candidate and candidate['id'] == OWNER and candidate['name'] == 'Анна' and candidate['request']
        assert not sent and len(peer.seen) == calls

    def linked():
        status = ok('telegram.status')
        assert status['bot'] == BOT and status['linked']['user'] == OWNER and not status['candidate']
        assert status['ready'] and status['current'] == destination
        assert all(status[name] is True for name in FLAGS)
        assert TOKEN not in str(status)
        return status

    r46_ui.exercise(page, TOKEN, claim)
    page.wait_for_selector('#content:not([aria-busy])')
    panel_url = page.url
    page.goto('about:blank')
    linked()
    push(101, 'Сообщение постороннего', OWNER + 1, username='anna_0wner')
    wait(lambda: 102 in polls, 'stranger not acknowledged')
    assert not sent
    assert {j['id'] for j in ok('jobs.list')} == previous
    assert not ok('session.list', query='Сообщение постороннего')
    usage(calls, tools)

    exercise_panel()
    assert not sent
    calls = len(peer.seen)
    previous = {j['id'] for j in ok('jobs.list')}
    ok('logout')
    push(102, GOAL)
    wait(lambda: sent and 103 in polls, 'missing private reply or offset')
    reply, = sent
    assert reply['chat']['id'] == OWNER and reply['text'] == ANSWER
    assert [body['model'] for body in peer.seen[calls:]] == [destination['model']]
    assert TOKEN not in str(peer.seen[calls:])
    login()
    usage(calls + 1, tools)
    jobs = [j for j in ok('jobs.list') if j['id'] not in previous]
    assert len(jobs) == 1
    assert all(j['goal'] == GOAL and j['specialist']['cloud'] and j['status'] == 'done' for j in jobs)
    saved, = ok('session.list', query=GOAL)
    turn, = ok('session.open', id=saved['id'])['turns']
    assert turn['text'] == GOAL and turn['reply'] == ANSWER and turn['tokens'] == 23

    # A stale delivery must not cause another job, charge or answer.
    with changed:
        first = len(polls)
        replay.set()
    wait(lambda: len(polls) >= first + 2, 'no poll after replay')
    assert not replay.is_set() and polls[first:first + 2] == [103, 103]
    assert sent == [reply] and len(peer.seen) == calls + 1
    first = len(polls)
    restart()
    resumed = len(polls)
    wait(lambda: len(polls) >= resumed + 2, 'polling did not resume')
    assert set(polls[first:]) == {103}
    status = linked()
    assert sent == [reply]
    receipt=status['deliveries'][0]
    assert receipt['status']=='accepted' and receipt['chat']==saved['id'] and receipt['seq']==1
    page.goto(panel_url)
    page.wait_for_selector('#session-new:enabled',state='attached')
    r46_ui.settings(page,'security')
    panel=page.locator('#telegram')
    r46_ui.expect(panel).to_contain_text('Принято Telegram')
    assert ANSWER not in panel.inner_text()
    panel.get_by_role('button',name='Открыть ответ',exact=True).scroll_into_view_if_needed()
    page.screenshot(path='target/r46-receipt.png')
    panel.get_by_role('button',name='Открыть ответ',exact=True).click()
    r46_ui.expect(page.locator('.thread .reply').last).to_be_focused()
    r46_ui.expect(page.locator('.thread .reply .bubble').last).to_have_text(ANSWER)
    page.goto('about:blank')
    assert sent==[reply] and len(peer.seen)==calls+1
    print('Telegram receipt: opened saved turn after restart without inference or a second send')

    push(103, QUESTION, reply_to_message=dict(reply, text='Подменённая цитата'))
    wait(lambda: 104 in polls, 'altered quote not acknowledged')
    assert sent == [reply] and ok('session.list', query=GOAL) == [saved]
    assert ok('session.open', id=saved['id'])['turns'] == [turn]
    previous.update(j['id'] for j in jobs)
    assert {j['id'] for j in ok('jobs.list')} == previous
    usage(calls + 1, tools)

    # Fill just the first Telegram part with real saved rows before a verified Reply.
    with sqlite3.connect(state/'sessions.sqlite3') as db:
        db.executemany('INSERT INTO turns VALUES(?,?,?,?,?,?)',
                       [(saved['id'],n,'lab',0,'x','y') for n in range(2,513)])
        db.execute('UPDATE chats SET count=512,bytes=bytes+1022,revision=revision+1 WHERE id=?',(saved['id'],))
    push(104, QUESTION, reply_to_message=reply)
    wait(lambda: len(sent) >= 2 and 105 in polls, 'missing reply to quoted answer or offset')
    follow = sent[1]
    assert sent == [reply, follow] and follow['chat']['id'] == OWNER and follow['text'] == TRANSLATION
    usage(calls + 2, tools)
    print('Plain Telegram: two turns including verified quote, one inference per turn')
    for body in peer.seen[calls + 1:]:
        assert body['model'] == destination['model'] and TOKEN not in str(body) and GOAL not in str(body)
        message, = body['messages']
        prompt = message['content']
        assert message['role'] == 'user' and prompt.count(ANSWER) == 1
        assert json.loads(prompt.rsplit('\n', 1)[-1])['goal'] == FOLLOW_UP
    jobs = [j for j in ok('jobs.list') if j['id'] not in previous]
    assert len(jobs) == 1
    assert all(j['goal'] == FOLLOW_UP and j['specialist']['cloud'] and j['status'] == 'done' for j in jobs)
    updated, = ok('session.list', query=GOAL)
    assert updated['id'] == saved['id']
    older=ok('session.page',id=saved['id'])
    newer=ok('session.open',id=older['next'])
    assert older['count']==512 and newer['previous']==saved['id']
    assert newer['turns']==[dict(turn,text=FOLLOW_UP,reply=TRANSLATION)]
    assert ok('session.open',id=saved['id'])['turns'][0]==turn
    page.goto(panel_url)
    page.locator(f'#conversations [data-id="{newer["id"]}"]').click()
    r46_ui.expect(page.locator('.thread .reply .bubble').last).to_have_text(TRANSLATION)
    page.click('#session-previous')
    r46_ui.expect(page.locator('#session-older')).to_be_visible()
    page.click('#session-next')
    r46_ui.expect(page.locator('.thread .reply .bubble').last).to_have_text(TRANSLATION)
    page.screenshot(path='target/r46-continuation.png')
    page.goto('about:blank')
    assert sent==[reply,follow] and len(peer.seen)==calls+2
    print('Telegram rollover TLS: verified Reply at 513, both history links, no replay')

    alert, watch = r47_panel.watch_delivery(page,ok,panel_url,sent,OWNER)
    tools += 3
    # An owner can stop this source from Telegram, without granting another cloud turn.
    ok('logout')
    push(105, 'Приостанови наблюдение', reply_to_message=dict(alert,text='Подмена'))
    wait(lambda: 106 in polls, 'altered finding not ignored')
    assert sent == [reply, follow, alert]
    push(106, 'Приостанови наблюдение', reply_to_message=alert)
    wait(lambda: len(sent)>=4 and 107 in polls, 'missing local feedback receipt')
    confirmation = sent[3]
    assert confirmation['chat']['id']==OWNER and 'приостановлено' in confirmation['text'].lower()
    assert 'Atlas' not in confirmation['text'] and len(peer.seen)==calls+2
    login()
    paused=next(item for item in ok('watch.list') if item['id']==watch['id'])
    assert not paused['enabled'] and paused['revision']==watch['revision']+1
    assert not ok('session.list',query='Atlas 82.0')[0]['unread']
    ok('watch.delete',id=paused['id'],revision=paused['revision'])
    print('R48: signed-out private reply paused only its watch without inference or extra tool use OK')
    status = ok('telegram.unlink', revision=status['revision'])
    assert status['linked'] is None and all(status[name] is False for name in FLAGS)
    push(107, 'Бывший владелец')
    wait(lambda: 108 in polls, 'unlinked message not acknowledged')
    status = ok('telegram.status')
    assert not status['linked'] and status['bot'] == BOT
    assert ok('telegram.disconnect', revision=status['revision'])['bot'] is None
    assert ok('telegram.status')['bot'] is None
    assert sent == [reply, follow, alert, confirmation] and ok('session.list', query=GOAL) == [updated]
    assert ok('session.open',id=saved['id'])['turns'][0]==turn
    assert ok('session.open',id=newer['id'])['turns']==newer['turns']
    assert not ok('session.list', query='Бывший владелец')
    assert {j['id'] for j in ok('jobs.list')} == previous | {j['id'] for j in jobs}
    usage(calls + 2, tools)
    page.goto(panel_url)
    page.wait_for_selector('#session-new:enabled', state='attached')
    page.wait_for_selector('#content:not([aria-busy])')
    print('R46/R47: pairing, logout, durable offset, verified quote, two metered replies and unlink OK')
