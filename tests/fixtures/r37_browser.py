"""Owner controls for interest discovery and limited, goal-based watches."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, ok, url):
    dialog = page.locator('#preferences')
    desktop = page.viewport_size
    usage = ok('ctl.summary')['usage']
    chats = ok('session.list')
    settings(page)
    page.click('#watch-open')
    dialog.locator('#watch-interests summary').click()
    learn = dialog.get_by_label('Изучать интересы', exact=True)
    expect(learn).to_be_enabled()
    expect(learn).not_to_be_checked()
    learn.check()
    expect(learn).to_be_enabled()
    assert ok('watch.interests')['enabled']
    page.screenshot(path='target/r37-interests.png')
    page.once('dialog', lambda prompt: prompt.accept())
    learn.uncheck()
    expect(learn).to_be_enabled()
    profile = ok('watch.interests')
    assert not profile['enabled'] and not profile['items']
    dialog.locator('#watch-interests summary').click()

    page.fill('#watch-topic', 'Релизы Atlas')
    page.fill('#watch-url', url)
    page.check('#watch-initiative')
    page.fill('#watch-goal', 'Выбрать версию Atlas')
    page.fill('#watch-days', '0')
    primary = dialog.locator('#watch-consent')
    verify = dialog.locator('#watch-verify-consent')
    cloud = dialog.locator('#watch-analysis-consent')
    save = dialog.get_by_role('button', name='Начать наблюдение')
    expect(primary).to_be_disabled()
    page.fill('#watch-days', '14')
    page.fill('#watch-verify', url + '?private')
    expect(primary).to_be_disabled()
    page.fill('#watch-verify', url + '/notes')
    page.check('#watch-analysis')
    recipient = ok('autonomy.get')['current']
    expect(dialog.locator('#watch-recipient')).to_contain_text(recipient['base_url'])
    expect(dialog.locator('#watch-recipient')).to_contain_text(recipient['models']['t1'])
    primary.check()
    expect(save).to_be_disabled()
    verify.check()
    expect(save).to_be_disabled()
    cloud.check()
    expect(save).to_be_enabled()
    save.scroll_into_view_if_needed()
    page.screenshot(path='target/r37-consent.png')
    page.set_viewport_size(dict(width=390, height=844))
    save.scroll_into_view_if_needed()
    assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth')
    page.screenshot(path='target/r37-consent-mobile.png')
    page.set_viewport_size(desktop)
    page.fill('#watch-goal', 'Проверить совместимость Atlas')
    for box in (primary, verify, cloud):
        expect(box).not_to_be_checked()
        box.check()
    page.fill('#watch-verify', '')
    expect(cloud).not_to_be_checked()
    expect(primary).not_to_be_checked()
    expect(verify).to_be_hidden()
    expect(save).to_be_disabled()
    page.uncheck('#watch-analysis')
    primary.check()
    save.click()
    row = dialog.locator('.watch-item')
    expect(row).to_contain_text('Проверить совместимость Atlas')
    expect(row).to_contain_text('Последняя проверка:', timeout=30000)
    watch, = ok('watch.list')
    goal = watch['initiative']
    assert goal['days'] == 14 and not goal['verify'] and goal['analysis'] is None
    assert watch['url'] == url and watch['enabled'] and watch['checked'] and not watch['error']
    assert not watch['pending'] and not watch['notes'] and ok('session.list') == chats
    after = ok('ctl.summary')['usage']
    assert after['inference']['used'] == usage['inference']['used']
    assert after['tool']['used'] == usage['tool']['used'] + 1
    page.screenshot(path='target/r37-goal.png')
    page.set_viewport_size(dict(width=390, height=844))
    assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth && d.getBoundingClientRect().right <= innerWidth')
    page.screenshot(path='target/r37-mobile.png')
    more = row.get_by_role('button', name='Больше такого')
    more.click()
    expect(more).to_have_attribute('aria-pressed', 'true')
    assert ok('watch.list')[0]['feedback'] == 'more'
    row.get_by_role('button', name='Приостановить').click()
    expect(row.get_by_role('button', name='Возобновить')).to_be_enabled()
    expect(more).to_be_hidden()
    assert not ok('watch.list')[0]['enabled']
    page.once('dialog', lambda prompt: prompt.accept())
    row.get_by_role('button', name='Удалить').click()
    expect(row).to_have_count(0)
    assert not ok('watch.list')
    page.click('#settings-close')
    page.set_viewport_size(desktop)
