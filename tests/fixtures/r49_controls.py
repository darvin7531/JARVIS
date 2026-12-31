"""Exercise the saved chat UI without granting real background access."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page):
    target = dict(kind='openai', base_url='https://cloud.example/v1', model='atlas-t2')
    summary = 'План <b>Atlas</b>\nПроверить дату.'
    state = dict(summary=summary, status='local', enabled=False, through=2,
                 tokens=0, revision=17, target=target, eligible=0)
    reads, saves, sent = [], [], []
    stale = close_before_reply = False

    def prepare(route):
        body = route.request.post_data_json
        if body['op'] == 'session.prepare':
            reads.append(body['data'])
            if body['data'].get('refresh'):
                assert body['data'] == dict(key, refresh=True)
                if stale:
                    return route.fulfill(status=409, json={'error': 'session_stale'})
                if close_before_reply:
                    page.keyboard.press('Escape')
                    expect(dialog).to_be_hidden()
                return route.fulfill(json={'ok': {k: v for k, v in state.items() if k != 'target'}})
        elif body['op'] == 'session.prepare.save':
            saves.append(body['data'])
            enabled = body['data']['enabled']
            state.update(enabled=enabled, revision=state['revision'] + 1, target=None,
                         status='stale' if enabled else 'local', tokens=23)
        else:
            if body['op'] in ('chat', 'agent.chat', 'jobs.cloud'):
                sent.append(body['op'])
            return route.fallback()
        route.fulfill(json={'ok': state})

    def open_summary():
        settings(page)
        page.get_by_role('button', name='Сводка чата', exact=True).click()
        expect(dialog.locator('pre')).to_have_text(summary)
        expect(dialog.locator('pre b')).to_have_count(0)

    draft = page.locator('#draft')
    original = draft.input_value()
    chat_id = page.locator('#conversations [aria-current="page"]').get_attribute('data-id')
    dialog = page.get_by_role('dialog', name='Сводка чата')
    consent = dialog.get_by_role('checkbox')
    enable = dialog.get_by_role('button', name='Включить сводки T2')
    insert = dialog.get_by_role('button', name='Вставить в черновик')
    page.route('**/api', prepare)
    try:
        draft.fill('Мой вопрос')
        open_summary()
        key, = reads
        assert set(key) == {'id', 'revision'} and key['id'] == chat_id
        for value in (*target.values(), 'без модели', 'без подтверждения'):
            expect(dialog).to_contain_text(value)
        expect(enable).to_be_disabled()
        consent.check()
        page.keyboard.press('Escape')
        expect(dialog).to_be_hidden()
        expect(draft).to_have_value('Мой вопрос')
        open_summary()
        expect(consent).not_to_be_checked()
        consent.check()
        assert not saves
        enable.click()
        revoke = dialog.get_by_role('button', name='Отозвать согласие')
        expect(revoke).to_be_enabled()
        expect(dialog).to_contain_text('Назначение устарело')
        expect(dialog).not_to_contain_text(summary)
        expect(insert).to_be_disabled()
        expect(dialog).to_contain_text('Токенов: 23')
        assert saves == [dict(key, version=17, enabled=True, target=target)]
        revoke.click()
        expect(enable).to_be_disabled()
        expect(consent).to_be_disabled()
        assert saves[1:] == [dict(key, version=18, enabled=False, target=None)]
        insert.click()
        expect(draft).to_be_focused()
        expect(draft).to_have_value('Мой вопрос\n\n' + summary)
        expect(page.locator('#cloud-confirm')).to_be_hidden()
        assert reads == [key, key, dict(key, refresh=True)] and not sent

        draft.fill('Не потерять')
        state.update(target=target, enabled=True, status='ready', revision=19)
        open_summary()
        state.update(revision=20)
        insert.click()
        expect(dialog.get_by_role('alert')).to_contain_text('Сводка изменилась')
        expect(draft).to_have_value('Не потерять')

        state.update(status='running', summary='')
        page.evaluate("window.dispatchEvent(new Event('focus'))")
        expect(dialog).to_contain_text('T2 готовит сводку')
        expect(insert).to_be_disabled()
        state.update(status='ready', summary='Новая сводка T2')
        expect(dialog.locator('pre')).to_have_text(state['summary'])
        expect(dialog).to_contain_text(target['model'])
        page.screenshot(path='target/r49-cloud.png')

        # A new generation can replace the text without changing the consent version.
        state.update(summary='Другой результат T2')
        insert.click()
        expect(dialog.locator('pre')).to_have_text(state['summary'])
        expect(draft).to_have_value('Не потерять')
        state.update(enabled=False, status='local', revision=21, summary=summary)
        insert.click()
        expect(dialog.locator('pre')).to_have_text(summary)
        expect(dialog).not_to_contain_text('Другой результат T2')
        expect(consent).to_be_enabled()
        expect(draft).to_have_value('Не потерять')

        # Wait for the click handler itself, including the reply after Escape.
        close_before_reply = True
        insert.evaluate('button => button.onclick()')
        expect(dialog).to_be_hidden()
        expect(draft).to_have_value('Не потерять')
        close_before_reply = False
        state.update(enabled=True, status='ready', revision=22)
        open_summary()
        stale = True
        insert.click()
        expect(dialog.get_by_role('alert')).to_contain_text('изменён или удалён')
        expect(dialog).not_to_contain_text(summary)
        expect(insert).to_be_disabled()
        expect(draft).to_have_value('Не потерять')
        revoke.click()
        expect(enable).to_be_disabled()
        assert saves[2:] == [dict(key, version=22, enabled=False, target=None)] and not sent
        page.keyboard.press('Escape')
        expect(dialog).to_be_hidden()
        draft.fill(original)
    finally:
        page.unroute('**/api', prepare)
