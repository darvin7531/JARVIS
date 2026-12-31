"""Saved cloud chat: share an edited public read, then cancel a private Chromium excerpt."""
import json
import os
import socket
from unittest.mock import patch

from playwright.sync_api import expect


URL = 'https://cloud.example/page'
GOAL = 'Какая версия Atlas указана на странице? ' + URL
PRIVATE = 'В моём личном кабинете: ' + GOAL
EXCERPT = 'Вышла версия Atlas 3.2.'
MARKER = 'page-not-for-cloud'
ANSWER = 'На странице указана версия 3.2 [1].'
reads = []


def serve(peer):
    reads.append(peer.path)
    assert peer.headers['Host'] == 'cloud.example'
    assert not any(peer.headers.get(k) for k in ('Cookie', 'Authorization', 'Referer'))
    peer.send_response(200)
    peer.send_header('Content-Type', 'text/plain; charset=utf-8')
    peer.end_headers()
    peer.wfile.write((EXCERPT + '\n' + MARKER).encode())


def response(body):
    assert MARKER not in str(body)
    assert [t['function']['name'] for t in body['tools']] == ['memory', 'tasks', 'browser']
    messages = body['messages']
    if len(messages) == 1:
        assert messages[0] in [dict(role='user', content=text) for text in (GOAL,PRIVATE)]
        call = dict(index=0, id='read', type='function',
                    function=dict(name='browser', arguments=json.dumps(dict(url=URL))))
        return dict(tool_calls=[call]), 'tool_calls'
    prompt, action, result = messages
    assert GOAL in prompt['content'] and action['role'] == 'assistant'
    call, = action['tool_calls']
    assert call['function']['name'] == 'browser' and json.loads(call['function']['arguments']) == dict(url=URL)
    assert result == dict(role='tool', tool_call_id=call['id'], content=EXCERPT)
    return dict(content=ANSWER), 'stop'


def exercise(page, ok, work, restart, chat, draft, usage, peer, requests):
    submit = page.locator('#chat-public')
    schemas = page.locator('#cloud-schemas summary')
    sent = len(peer.seen)
    tools = ok('ctl.summary')['usage']['tool']['used']
    start = len(requests)

    def background(text):
        draft(text)
        expect(schemas).to_have_text('Описания инструментов: memory, tasks')
        expect(submit).to_have_text('Отправить и запустить в фоне')
        page.keyboard.press('Escape')

    def interactive(text=GOAL):
        draft(text)
        expect(schemas).to_have_text('Описания инструментов: memory, tasks, browser')
        expect(submit).to_have_text('Отправить как публичное')

    background(GOAL)
    page.goto('about:blank')
    with socket.socket(socket.AF_UNIX) as broker:
        path = str(work/'browser.sock')
        broker.bind(path)
        broker.listen()
        with patch.dict(os.environ, JARVIS_BROWSER_SOCKET=path):
            restart()
        chat()
        background('Какая версия Atlas вышла?')
        interactive()
        page.keyboard.press('Escape')
        provider = ok('provider')
        fields = {k:provider[k] for k in ('kind', 'base_url', 'models', 'allow_public', 'limit', 'max_output')}
        ok('save_provider', **fields, direct_send=True)
        chat()
        policy = ok('autonomy.get')
        assert policy['direct_send'] and policy['mode'] == 'independent' and not policy['stale']
        saved = next(s for s in ok('session.list') if not s.get('watch'))
        row = page.locator(f'#conversations [data-id="{saved["id"]}"]')
        row.click()
        expect(row).to_have_attribute('aria-current', 'page')
        page.wait_for_selector('#content:not([aria-busy])')
        page.set_viewport_size(dict(width=390, height=844))
        interactive()
        assert len(requests) == start and not reads
        usage(sent, tools)
        submit.click()
        approve = page.locator('#agent-approve')
        expect(approve).to_have_text('Прочитать без входа', timeout=20000)
        expect(approve).to_be_in_viewport(ratio=1)
        expect(page.locator('.agent pre.review')).to_contain_text(URL)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r45-browser.png')
        request, = requests[start:]
        data = request['data']
        assert request['op'] == 'agent.chat' and 'direct_send' not in data and 'background' not in data
        assert data['text'] == GOAL and data['session'] == dict(id=saved['id'], revision=saved['revision'], context=False)
        assert data['selected'] == [dict(builtin='memory', host='web'), dict(builtin='tasks'), dict(builtin='browser')]
        assert not reads
        usage(sent + 1, tools)
        approve.click()
        result = page.locator('#agent-result')
        expect(result).to_be_visible(timeout=20000)
        assert EXCERPT in result.input_value() and MARKER in result.input_value()
        expect(page.locator('#agent-public')).not_to_be_checked()
        page.click('#agent-share')
        expect(page.locator('#toast')).to_contain_text('Подтвердите отправку публичного фрагмента')
        assert reads == ['/page'] and ok('agent.status')['status'] == 'share'
        assert ok('session.open', id=saved['id'])['count'] == saved['count']
        usage(sent + 1, tools + 1)
        result.fill(EXCERPT)
        page.check('#agent-public')
        page.click('#agent-share')
        expect(page.locator('.thread .reply .bubble').last).to_have_text(ANSWER, timeout=20000)
        assert [r['op'] for r in requests[start:]] == ['agent.chat', 'agent.approve', 'agent.share']
        opened = ok('session.open', id=saved['id'])
        assert opened['count'] == saved['count'] + 1 and MARKER not in str(opened)
        turn = opened['turns'][-1]
        assert turn['text'] == GOAL and turn['reply'] == ANSWER and turn['tokens'] == 46
        assert reads == ['/page']
        usage(sent + 2, tools + 1)
        print('R45: confirmed interactive cloud turn, anonymous read, one charge and reviewed excerpt OK')

        start = len(requests)
        interactive(PRIVATE)
        submit.click()
        expect(page.locator('#browser-excerpt')).to_be_visible(timeout=20000)
        expect(approve).to_have_count(0)
        card = page.locator('[data-browser-request][data-browser-id]:visible')
        expect(card).to_have_attribute('data-browser-request', URL)
        review = ok('agent.status')
        assert review['status'] == 'review' and review['chat'] == saved['id']
        browser_id = card.get_attribute('data-browser-id')
        assert browser_id.strip() and browser_id != review['ticket']
        field = card.locator('textarea#browser-excerpt')
        expect(field).to_be_visible()
        expect(field).to_have_value('')
        private = 'Atlas 3.2 — chromium-not-for-cloud'
        field.fill(private)
        usage(sent + 3, tools + 1)
        use = page.locator('#browser-use')
        use.scroll_into_view_if_needed()
        expect(page.locator('#toast')).to_be_hidden(timeout=8000)
        page.screenshot(path='target/r45-excerpt.png')
        use.click()
        expect(result).to_be_visible(timeout=20000)
        expect(result).to_have_value(private)
        expect(page.locator('#agent-public')).not_to_be_checked()
        usage(sent + 3, tools + 2)
        page.click('#agent-cancel')
        expect(page.locator('#send')).to_be_enabled()
        assert ok('agent.status')['status'] == 'cancelled'
        turn, approval = requests[start:]
        assert turn['op'] == 'agent.chat' and turn['data']['session'] == dict(data['session'], revision=opened['revision'])
        assert approval == dict(op='agent.approve', data=dict(id=review['id'], ticket=review['ticket'], excerpt=private))
        assert reads == ['/page'] and private not in str(peer.seen)
        assert ok('session.open', id=saved['id'])['count'] == opened['count']
        usage(sent + 3, tools + 2)
        print('R45: Chromium excerpt, one charge, cancelled without another GET or model call OK')
