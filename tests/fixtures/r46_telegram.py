"""Hosted R30 namespace: owner panel → Bot API → saved cloud jobs → private reply."""
import json
import re
import threading
import time

import r46_ui


TOKEN = '123456789:' + 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghi'
BOT = dict(id=123456789, username='JarvisFixtureBot')
OWNER = 12345678
GOAL = 'Предложи короткое название для яхты'
ANSWER = 'Морская звезда'
updates, polls, sent = [], [], []
changed = threading.Condition()
replay = threading.Event()


def push(number, text, user=OWNER, *, username='anna_renamed'):
    message = dict(message_id=number, date=int(time.time()), text=text, chat=dict(id=user, type='private'))
    message['from'] = dict(id=user, is_bot=False, first_name='Анна', username=username)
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
            sent.append((body['chat_id'], body['text']))
            changed.notify_all()
            result = dict(message_id=len(sent), date=int(time.time()), chat=dict(id=body['chat_id'], type='private'),
                          text=body['text'])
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


def exercise(page, ok, restart, usage, peer, destination, login):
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
        assert status['enabled'] and status['ready'] and status['current'] == destination
        assert status['notices'] is True and status['tasks'] is True
        assert TOKEN not in str(status)
        return status

    r46_ui.exercise(page, TOKEN, claim)
    page.wait_for_selector('#content:not([aria-busy])')
    page.goto('about:blank')
    linked()
    push(101, 'Сообщение постороннего', OWNER + 1, username='anna_0wner')
    wait(lambda: 102 in polls, 'stranger not acknowledged')
    assert not sent
    assert {j['id'] for j in ok('jobs.list')} == previous
    assert not ok('session.list', query='Сообщение постороннего')
    usage(calls, tools)

    ok('logout')
    push(102, GOAL)
    wait(lambda: (OWNER, ANSWER) in sent and 103 in polls, 'missing private reply or offset')
    deliveries = [(OWNER, ANSWER)]
    assert sent == deliveries
    assert [body['model'] for body in peer.seen[calls:]] == [destination['model']] * 3
    assert TOKEN not in str(peer.seen[calls:])
    login()
    usage(calls + 3, tools)
    jobs = [j for j in ok('jobs.list') if j['id'] not in previous]
    assert len(jobs) == 2
    assert all(j['goal'] == GOAL and j['specialist']['cloud'] and j['status'] == 'done' for j in jobs)
    saved, = ok('session.list', query=GOAL)
    turn, = ok('session.open', id=saved['id'])['turns']
    assert turn['text'] == GOAL and turn['reply'] == ANSWER and turn['tokens'] == 3 * 23

    # A stale delivery must not cause another job, charge or answer.
    with changed:
        first = len(polls)
        replay.set()
    wait(lambda: len(polls) >= first + 2, 'no poll after replay')
    assert not replay.is_set() and polls[first:first + 2] == [103, 103]
    assert sent == deliveries and len(peer.seen) == calls + 3
    first = len(polls)
    restart()
    resumed = len(polls)
    wait(lambda: len(polls) >= resumed + 2, 'polling did not resume')
    assert set(polls[first:]) == {103}
    status = linked()
    assert sent == deliveries
    status = ok('telegram.unlink', revision=status['revision'])
    assert status['linked'] is None and not status['enabled'] and not status['notices'] and not status['tasks']
    push(103, 'Бывший владелец')
    wait(lambda: 104 in polls, 'unlinked message not acknowledged')
    status = ok('telegram.status')
    assert not status['linked'] and status['bot'] == BOT
    assert ok('telegram.disconnect', revision=status['revision'])['bot'] is None
    assert ok('telegram.status')['bot'] is None
    assert sent == deliveries and ok('session.list', query=GOAL) == [saved]
    assert ok('session.open', id=saved['id'])['turns'] == [turn]
    assert not ok('session.list', query='Бывший владелец')
    assert {j['id'] for j in ok('jobs.list')} == previous | {j['id'] for j in jobs}
    usage(calls + 3, tools)
    print('R46: owner pairing, isolated Bot API, one metered cloud reply, durable offset and unlink OK')
