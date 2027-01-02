"""One provider, two model IDs. Assert the real requests, not just the badge."""
from playwright.sync_api import expect
from panel_nav import settings
import r33_cloud

FAST='atlas-small'
MAIN='atlas-t2'
SHORT='Сократи до одной строки: Маяк начинает работать в девять вечера.'
HARD='Разработай архитектуру сервиса и проанализируй риски.'
ANSWER='Маяк работает с 21:00.'


def exercise(page,ok,post,draft,usage,peer,restart,origin):
    settings(page,'models')
    page.fill('#t1',FAST)
    page.click('#save')
    page.wait_for_selector('#draft')
    stale=ok('autonomy.get')
    assert stale['stale'] and stale['current']['models']['t1']==FAST
    settings(page)
    page.click('#autonomy')
    option=page.locator('#background-t1')
    expect(option).to_be_visible()
    expect(option).not_to_be_checked()
    option.check()
    page.locator('.autonomy-form').get_by_role('button',name='Сохранить').click()
    expect(page.locator('.autonomy-form')).to_contain_text('Сохранено')
    page.click('#settings-close')
    page.goto('about:blank')
    restart()
    page.goto(origin)
    page.wait_for_selector('#draft')
    policy=ok('autonomy.get')
    assert policy['background_t1'] and not policy['stale']
    data={k:policy[k] for k in ('revision','current','specialists','limit','reads','replan','mode')}
    for patch in (dict(background_t1=1),dict(background_t1=True,mode='standard',replan=False)):
        assert not post('autonomy.save',**(data|patch)).ok
    dialog=page.locator('#cloud-confirm')
    recipient=dialog.locator('#cloud-recipient')
    def cancel(text,model):
        draft(text)
        expect(recipient).to_have_text(model+' · https://cloud.example/v1')
        page.keyboard.press('Escape')
        expect(dialog).to_be_hidden()
    cancel(HARD,MAIN)
    cancel('Переведи на английский и проверь критические риски проекта',MAIN)
    cancel('Напиши код для сервиса',MAIN)
    cancel('Проверь последние новости',MAIN)
    cancel('Составь краткую сводку: проект запущен.',FAST)
    cancel('Translate into Russian: An update is available.',FAST)
    usage(11,11)
    settings(page)
    page.select_option('#tier','t2')
    page.click('#settings-close')
    cancel(SHORT,MAIN)
    settings(page)
    page.select_option('#tier','auto')
    page.check('#text-only')
    page.click('#settings-close')
    page.fill('#draft',SHORT)
    page.press('#draft','Enter')
    expect(recipient).to_have_text(MAIN+' · https://cloud.example/v1')
    page.keyboard.press('Escape')
    expect(dialog).to_be_hidden()
    settings(page)
    page.uncheck('#text-only')
    page.click('#settings-close')
    page.set_viewport_size(dict(width=390,height=844))
    draft(SHORT)
    expect(recipient).to_have_text(FAST+' · https://cloud.example/v1')
    expect(page.locator('#chat-public')).to_be_in_viewport(ratio=1)
    expect(recipient).to_be_in_viewport(ratio=1)
    expect(dialog).to_contain_text('1 запрос к API')
    page.screenshot(path='target/r35-route.png')
    page.click('#chat-public')
    expect(page.locator('.thread .reply .bubble').last).to_have_text(ANSWER,timeout=30000)
    usage(12,11)
    assert [req['model'] for req in peer.seen[11:]]==[FAST]
    assert all('Atlas' not in str(req) and 'cloud.example/releases' not in str(req) for req in peer.seen[11:])
    page.set_viewport_size(dict(width=1360,height=920))
    draft(HARD)
    expect(recipient).to_have_text(MAIN+' · https://cloud.example/v1')
    page.click('#chat-public')
    expect(page.locator('.thread .reply .bubble').last).to_have_text(r33_cloud.TITLE,timeout=30000)
    usage(13,11)
    assert [req['model'] for req in peer.seen[12:]]==[MAIN]
    history=ok('session.open',id=ok('session.list')[0]['id'])['turns']
    assert [(x['model'],x['tokens']) for x in history[-2:]]==[(FAST,23),(MAIN,23)]
    settings(page)
    page.click('#autonomy')
    expect(option).to_be_checked()
    page.screenshot(path='target/r35-settings.png')
    option.uncheck()
    page.locator('.autonomy-form').get_by_role('button',name='Сохранить').click()
    expect(page.locator('.autonomy-form')).to_contain_text('Сохранено')
    page.click('#settings-close')
    cancel(SHORT,MAIN)
    assert not ok('autonomy.get')['background_t1']
    usage(13,11)
    print('R35: auto T1, manual T2, complex T2, saved model, restart, opt-out and no routing charge OK')
