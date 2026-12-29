"""Edit the chat policy without leaving the conversation."""
from panel_nav import settings
from playwright.sync_api import expect


def configure(page, ok):
    dialog = page.locator('#preferences')
    draft = page.locator('#draft')
    message = 'Сверь даты с заметками об Atlas'
    draft.fill(message)
    settings(page)
    entry = dialog.get_by_role('button', name='Автономность', exact=True)
    entry.click()
    standard = dialog.get_by_role('radio', name='Обычный')
    independent = dialog.get_by_role('radio', name='Самостоятельный')
    limit = dialog.get_by_role('combobox', name='Вызовов на план')
    specialists = dialog.get_by_role('checkbox', name='Привлекать специалистов')
    replan = dialog.get_by_role('checkbox', name='Пересмотреть план')
    save = dialog.get_by_role('button', name='Сохранить', exact=True)
    expect(standard).to_be_checked()
    expect(save).to_be_disabled()
    expect(limit).to_be_hidden()
    dialog.get_by_role('radio', name='Всегда спрашивать').check()
    expect(save).to_be_enabled()
    dialog.get_by_role('button', name='Назад').click()
    expect(entry).to_be_focused()
    entry.click()
    expect(standard).to_be_checked()
    independent.check()
    before = ok('autonomy.get')
    assert before['mode']=='standard' and before['available']==[]
    expect(dialog).to_contain_text(before['current']['base_url'])
    expect(dialog).to_contain_text('lead')
    expect(dialog.get_by_role('checkbox')).to_have_count(2)
    limit.select_option('2')
    specialists.check()
    replan.check()
    expect(save).to_be_enabled()
    page.screenshot(path='target/r32-settings.png')
    page.set_viewport_size({'width':390, 'height':844})
    assert dialog.evaluate('''d => d.scrollWidth <= d.clientWidth && d.getBoundingClientRect().left >= 0
                              && d.getBoundingClientRect().right <= innerWidth && d.getBoundingClientRect().bottom <= innerHeight''')
    page.screenshot(path='target/r32-mobile.png')
    save.click()
    expect(dialog.get_by_text('Сохранено', exact=True)).to_be_visible()
    after = ok('autonomy.get')
    assert after['revision'] > before['revision'] and after['binding']==before['current']
    assert after['mode']=='independent' and after['limit']==2 and after['reads']==[]
    assert after['specialists'] and after['replan'] and not after['stale']
    page.keyboard.press('Escape')
    expect(dialog).to_be_hidden()
    expect(draft).to_have_value(message)
    settings(page)
    entry.click()
    expect(independent).to_be_checked()
    expect(limit).to_have_value('2')
    expect(specialists).to_be_checked()
    expect(replan).to_be_checked()
    page.click('#settings-close')
    page.set_viewport_size({'width':1360, 'height':920})
    expect(dialog).to_be_hidden()
    expect(draft).to_have_value(message)
    draft.fill('')
