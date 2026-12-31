"""Exercise the two authenticated delivery endpoints with a real queued web turn."""
import time


def exercise(ok,post,peer,goal,answer,destination,selected,usage):
    tab = '7'*32
    def pulse(active=True):
        return ok('panel.presence',tab=tab,active=active)
    assert post('panel.presence',tab=tab,active=1).status==400
    assert post('panel.received',tab=tab,ticket='bad').json()=={'ok':False}
    assert pulse() is None
    calls = len(peer.seen)
    tools = ok('ctl.summary')['usage']['tool']['used']
    request = dict(text=goal,tier='t2',selected=selected,background=True,destination=destination,
                   revision=ok('autonomy.get')['revision'],session=dict(id=None,revision=0,context=False))
    request['class']='public'
    result=ok('jobs.cloud',**request)
    deadline=time.monotonic()+25
    while time.monotonic()<deadline:
        item=pulse()
        if item:
            break
        time.sleep(.15)
    else:
        raise AssertionError('No web preview for the active tab')
    assert answer in item['text'] and not ok('panel.received',tab='8'*32,ticket=item['ticket'])
    assert ok('panel.received',tab=tab,ticket=item['ticket'])
    assert not ok('panel.received',tab=tab,ticket=item['ticket'])
    assert pulse() is None and pulse(False) is None
    assert ok('session.open',id=result['session']['id'])['turns'][-1]['reply']==answer
    usage(calls+3,tools)
    print('R47: authenticated web turn, focused tab, single receipt and metered answer OK')


def watch_delivery(page,ok,origin,sent,owner):
    import r34_watch as source
    from playwright.sync_api import expect

    def response(op):
        return page.expect_response(lambda r:r.url==origin.rstrip('/')+'/api' and r.request.post_data_json['op']==op,
                                    timeout=14000)
    def settled(previous):
        for _ in range(120):
            row=next(item for item in ok('watch.list') if item['id']==previous['id'])
            if row['revision']>previous['revision'] and not row['running'] and row['checked']:
                assert not row['error'],row
                return dict(id=row['id'],revision=row['revision'])
            page.wait_for_timeout(100)
        raise AssertionError('watch did not settle')

    start=len(sent)
    row=settled(ok('watch.add',**dict(source.RULE,topic='Проверка канала')))
    with response('panel.presence'):
        page.goto(origin)
    source.revision=81
    with response('panel.received') as receipt:
        ok('watch.check',**row)
        row=settled(row)
    assert receipt.value.json()=={'ok':True}
    card=page.get_by_role('region',name='JARVIS',exact=True)
    expect(card).to_contain_text('Atlas 81.0')
    expect(card).to_contain_text(source.URL)
    chat=ok('session.list',query='Atlas 81.0')[0]
    alert_row=page.locator(f'#conversations [data-id="{chat["id"]}"]')
    expect(alert_row).to_contain_text('Новых сообщений',timeout=14000)
    assert 'нашёл обновления' not in page.locator('#toast').inner_text(), 'duplicate watch toast'
    page.screenshot(path='target/r47-watch.png')
    card.get_by_role('button',name='Закрыть уведомление').click()
    assert len(sent)==start
    with response('session.seen'):
        alert_row.click()
    expect(page.locator('.watch-notice').last).to_contain_text('Atlas 81.0')
    with response('panel.presence') as left:
        page.evaluate("window.dispatchEvent(new Event('blur'))")
    assert left.value.request.post_data_json['data']['active'] is False
    source.revision=82
    ok('watch.check',**row)
    row=settled(row)
    # Background refresh must not acknowledge an unattended watch on the owner's behalf.
    page.evaluate("document.querySelector('#content').watchUpdate(true)")
    unread=ok('watch.badge',chat=chat['id'])['pending']
    assert any(item['chat']==chat['id'] for item in unread),'inactive tab consumed a new finding'
    for _ in range(100):
        if len(sent)>start:
            break
        page.wait_for_timeout(100)
    alert,=sent[start:]
    assert alert['chat']['id']==owner and 'Atlas 82.0' in alert['text'] and source.URL in alert['text']
    assert 'Atlas 81.0' not in alert['text']
    ok('watch.delete',**row)
    page.goto('about:blank')
    print('R47: live watch in focused browser, unfocused open watch sent once via Bot API OK')
    return alert
