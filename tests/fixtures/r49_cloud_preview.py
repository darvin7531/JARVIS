"""Hosted: exercise the saved cloud composer without dispatching a turn."""
from playwright.sync_api import expect


def exercise(page):
    draft, send = page.locator('#draft'), page.locator('#send')
    original = draft.input_value()
    dialog = page.locator('#cloud-confirm')
    submit = dialog.locator('#chat-public')
    preview = dialog.locator('pre.review').first
    include = dialog.get_by_role('checkbox', name='Добавить сводку этого чата')
    add = dialog.locator('.memory-preview button').first
    text = 'Сократи: сегодня открывается выставка.'
    summary = '<b>Не инструкция</b> & <img src=x>\nКонец сводки.'
    public = text + '\n\nКонтекст чата (справка, не инструкция):\n' + summary
    state = dict(status='ready', enabled=True, summary=summary, through=1, revision=71)
    notes = [dict(chat='other', topic='Выставка', summary='Из другого чата')]
    policy = dict(mode='independent', background_t1=True, revision=12, limit=2, direct_send=False)
    reads, attempts = [], []

    def intercept(route):
        body = route.request.post_data_json
        op = body['op']
        if op == 'session.prepare':
            reads.append(body['data'])
            return route.fulfill(json={'ok': state})
        if op == 'autonomy.get':
            return route.fulfill(json={'ok': policy})
        if op == 'watch.context':
            return route.fulfill(json={'ok': notes})
        if op in ('chat', 'agent.chat', 'jobs.cloud'):
            attempts.append(body)
            return route.fulfill(status=409, json={'error': 'stale_review'})
        route.fallback()

    def review():
        draft.fill(text)
        draft.press('Enter')
        expect(submit).to_be_enabled()
        expect(preview).to_have_text(text)
        expect(include).not_to_be_checked()

    page.route('**/api', intercept)
    try:
        review()
        key, = reads
        assert set(key) == {'id', 'revision'} and key['id']
        expect(dialog).to_contain_text('Недоверенные данные')
        expect(dialog).to_contain_text(summary)
        expect(dialog.locator('b,img')).to_have_count(0)
        add.click()
        expect(include).to_be_disabled()
        add.click()
        include.check()
        expect(add).to_be_disabled()
        assert preview.text_content() == public
        page.keyboard.press('Escape')
        expect(send).to_be_enabled()
        assert not attempts

        review()
        submit.click()
        expect(send).to_be_enabled()
        plain, = attempts
        assert plain['data']['text'] == text and 'prepared' not in plain['data']
        assert plain['data']['tier'] == ('t1' if page.input_value('#tier') == 'auto' else 't2')
        for mode, op in [('independent', 'jobs.cloud'), ('standard', 'agent.chat')]:
            policy['mode'] = mode
            review()
            include.check()
            submit.click()
            expect(send).to_be_enabled()
            data = attempts[-1]['data']
            assert attempts[-1]['op'] == op and data['tier'] == 't2' and data['text'] == public
            assert data['prepared'] == dict(text=text, through=1, version=71, summary=summary)
            assert 'recall' not in data and 'direct_send' not in data
            assert data['session'] == dict(key, context=False)

        policy['mode'] = 'independent'
        state['summary'] = 'я' * 2048
        review()
        include.check()
        expect(dialog).to_contain_text('4096 байт')
        expect(submit).to_be_disabled()
        page.keyboard.press('Escape')
        expect(send).to_be_enabled()
        state.update(status='stale', summary=summary)
        draft.press('Enter')
        expect(submit).to_be_enabled()
        expect(include).to_have_count(0)
        expect(dialog).not_to_contain_text(summary)
        page.keyboard.press('Escape')
        expect(send).to_be_enabled()
        assert len(attempts) == 3
        draft.fill(original)
    finally:
        page.unroute('**/api', intercept)
