"""A chat shortcut opens local settings, not a cloud turn."""
import time

from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, ok, url):
    dialog = page.locator('#preferences')
    draft = page.locator('#draft')
    message = 'Следи за Atlas ' + url

    def counts():
        return {chat['id']: chat['count'] for chat in ok('session.list')}

    chats = counts()
    usage = ok('ctl.summary')['usage']
    draft.fill(message)
    draft.press('Enter')
    expect(dialog).to_be_visible()
    expect(page.locator('#cloud-confirm')).to_be_hidden()
    expect(dialog.locator('#watch-topic')).to_have_value('Atlas')
    expect(dialog.locator('#watch-url')).to_have_value(url)
    consent = dialog.locator('#watch-consent')
    save = dialog.get_by_role('button', name='Начать наблюдение')
    expect(save).to_be_disabled()
    expect(dialog.locator('.watch-consent')).to_contain_text(url)
    dialog.locator('#watch-minutes').select_option('60')
    consent.check()
    dialog.locator('#watch-minutes').select_option('360')
    expect(consent).not_to_be_checked()
    expect(save).to_be_disabled()
    consent.check()
    page.screenshot(path='target/r34-editor.png')
    save.click()
    row = dialog.locator('.watch-item')
    expect(row).to_contain_text('Atlas')
    expect(row).to_contain_text('Добавлено вручную')
    deadline = time.monotonic() + 30
    while True:
        watch, = ok('watch.list')
        if watch['checked'] and not watch['running']:
            break
        assert time.monotonic() < deadline, watch
        time.sleep(.25)
    assert watch['url'] == url and watch['query'] == '' and watch['minutes'] == 360
    assert not watch['error'] and watch['enabled'] and watch['next'] > watch['checked']
    assert counts() == chats
    after = ok('ctl.summary')['usage']
    assert after['inference']['used'] == usage['inference']['used']
    assert after['tool']['used'] == usage['tool']['used'] + 1
    expect(row).to_contain_text('Последняя проверка:', timeout=10000)
    desktop = page.viewport_size
    page.set_viewport_size(dict(width=390, height=844))
    assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth && d.getBoundingClientRect().right <= innerWidth')
    page.screenshot(path='target/r34-mobile.png')
    pause = row.get_by_role('button', name='Приостановить')
    pause.click()
    resume = row.get_by_role('button', name='Возобновить')
    expect(resume).to_be_enabled()
    assert not ok('watch.list')[0]['enabled']
    page.once('dialog', lambda prompt: prompt.accept())
    resume.click()
    expect(pause).to_be_enabled()
    resumed, = ok('watch.list')
    assert resumed['enabled'] and resumed['next'] > time.time() and resumed['checked'] == watch['checked']
    page.once('dialog', lambda prompt: prompt.accept())
    row.get_by_role('button', name='Удалить').click()
    expect(row).to_have_count(0)
    assert not ok('watch.list')
    page.click('#settings-close')
    page.set_viewport_size(desktop)
    expect(draft).to_have_value(message)
    settings(page)
    page.click('#watch-open')
    dialog.locator('#watch-source').select_option('search')
    dialog.locator('#watch-topic').fill('Релизы')
    dialog.locator('#watch-url').fill('https://cloud.example/search')
    dialog.locator('#watch-query').fill('Atlas 2026')
    expect(dialog.locator('.watch-consent')).to_contain_text('Atlas 2026')
    consent.check()
    dialog.locator('#watch-query').fill('Atlas 2027')
    expect(save).to_be_disabled()
    page.keyboard.press('Escape')
    expect(dialog).to_be_hidden()
    expect(draft).to_have_value(message)
    settings(page)
    page.click('#watch-open')
    expect(dialog.locator('#watch-query')).to_have_value('Atlas 2027')
    expect(consent).to_be_enabled()
    expect(consent).not_to_be_checked()
    page.click('#settings-close')
    expect(draft).to_be_visible()
    draft.fill('')
