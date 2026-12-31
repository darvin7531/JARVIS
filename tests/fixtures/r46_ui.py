"""Pair a disposable Telegram account through the owner panel, without visiting t.me."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, token, claim):
    settings(page, 'security')
    panel = page.locator('#telegram')

    def button(name):
        return panel.get_by_role('button', name=name, exact=True)

    secret = panel.get_by_label('Токен от @BotFather')
    expect(secret).to_have_attribute('type', 'password')
    secret.fill(token)
    button('Подключить бота').click()
    button('Создать ссылку').click()
    expect(secret).to_have_count(0)
    link = panel.get_by_role('link', name='Открыть в Telegram').get_attribute('href')
    assert link.startswith('https://t.me/') and '?start=' in link
    claim(link)
    confirm = button('Подтвердить привязку')
    expect(confirm).to_have_count(0)
    button('Обновить').click()
    expect(confirm).to_be_disabled()
    panel.get_by_label('Я сверил ID 12345678', exact=False).check()
    with page.expect_response(lambda r: r.url.endswith('/api') and r.request.post_data_json['op'] == 'telegram.confirm') as confirmed:
        confirm.click()
    current = confirmed.value.json()['ok']['current']

    chat = panel.locator('#telegram-chat')
    notices = panel.locator('#telegram-notices')
    tasks = panel.get_by_role('checkbox', name='завершении задач')
    replies = panel.get_by_role('checkbox', name='«Ответить»')
    notice_text = panel.get_by_role('checkbox', name='персональные совпадения')
    task_text = panel.get_by_role('checkbox', name='готовые публичные ответы')
    feedback = panel.get_by_role('checkbox', name='Разрешаю менять наблюдения ответом на сообщение бота без передачи модели', exact=True)
    grants = [(chat, replies), (notices, notice_text), (notice_text, feedback), (tasks, task_text)]
    hint = panel.get_by_text('«Приостанови наблюдение»')
    save = button('Сохранить')

    def save_settings(**expected):
        with page.expect_response(lambda r: r.url.endswith('/api') and r.request.post_data_json['op'] == 'telegram.save') as saved:
            save.click()
        data = saved.value.request.post_data_json['data']
        for key, value in expected.items():
            assert data[key] is value
        expect(panel.get_by_role('status')).to_have_text('Сохранено')

    expect(chat).to_be_enabled()
    consent = panel.locator('label:has(#telegram-chat)')
    expect(consent).to_contain_text(current['base_url'])
    expect(consent).to_contain_text(current['model'])
    expect(chat).not_to_be_checked()
    expect(notices).not_to_be_checked()
    expect(tasks).not_to_be_checked()
    for _, child in grants:
        expect(child).not_to_be_checked()
        expect(child).to_be_disabled()
    expect(save).to_be_disabled()
    tasks.check()
    expect(task_text).to_be_enabled()
    expect(task_text).not_to_be_checked()
    expect(save).to_be_enabled()
    save_settings(enabled=False, notices=False, tasks=True, notice_text=False, task_text=False, replies=False, feedback=False)
    expect(tasks).to_be_checked()
    expect(chat).not_to_be_checked()
    expect(notices).not_to_be_checked()
    expect(save).to_be_disabled()
    notices.check()
    expect(chat).not_to_be_checked()
    expect(tasks).to_be_checked()
    expect(save).to_be_enabled()
    expect(feedback).to_be_disabled()
    notice_text.check()
    expect(feedback).not_to_be_checked()
    feedback.check()
    save_settings(enabled=False, replies=False, notices=True, notice_text=True, feedback=True)
    expect(feedback).to_be_checked()
    expect(save).to_be_disabled()
    chat.check()
    for child in (replies, task_text):
        expect(child).not_to_be_checked()
        child.check()
    save_settings(enabled=True, notices=True, tasks=True, notice_text=True, task_text=True, replies=True, feedback=True)
    settings(page, 'security')
    expect(panel).to_contain_text('ID 12345678')
    expect(chat).to_be_checked()
    expect(notices).to_be_checked()
    expect(tasks).to_be_checked()
    expect(save).to_be_disabled()
    for parent, child in grants:
        expect(child).to_be_checked()
        parent.uncheck()
        expect(child).to_be_disabled()
        expect(child).not_to_be_checked()
        if parent is notices:
            expect(feedback).to_be_disabled()
            expect(feedback).not_to_be_checked()
        if parent is chat:
            expect(feedback).to_be_checked()
        parent.check()
        expect(child).not_to_be_checked()
        expect(save).to_be_enabled()
        child.check()
        if parent is notices:
            expect(feedback).not_to_be_checked()
            feedback.check()
        expect(save).to_be_disabled()
    desktop = page.viewport_size
    for suffix, size in [('', desktop), ('-mobile', dict(width=390, height=844))]:
        page.set_viewport_size(size)
        feedback.uncheck()
        expect(save).to_be_enabled()
        feedback.check()
        expect(save).to_be_disabled()
        height = panel.evaluate('p => p.offsetHeight')
        if height >= size['height']:
            page.set_viewport_size(dict(width=size['width'], height=height + 32))
        panel.evaluate("p => p.scrollIntoView({block:'center'})")
        expect(panel).to_be_in_viewport(ratio=1)
        expect(hint).to_be_in_viewport(ratio=1)
        for phrase in ('«Прочитано»', '«Больше такого»', '«Меньше такого»', 'в панели'):
            expect(hint).to_contain_text(phrase)
        assert panel.evaluate('p => p.scrollWidth <= p.clientWidth && document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path=f'target/r46-telegram{suffix}.png')
    page.set_viewport_size(desktop)
    if desktop['width'] <= 800:
        page.click('header .menu')
    page.click('#session-new')
    page.wait_for_selector('#draft')
