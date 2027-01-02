"""Local history opt-in and review of automatic search, without granting network access."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, ok, origin):
    page.goto(origin)
    page.wait_for_selector('#draft')
    desktop = page.viewport_size
    rules = ok('watch.list')
    before = ok('watch.focus')
    assert not before['history'] and not before['endpoint'] and not ok('watch.interests')['enabled']
    saves = []

    def record(request):
        if request.url == origin + '/api' and request.method == 'POST':
            body = request.post_data_json
            if body['op'] == 'watch.focus.save':
                saves.append(body['data'])

    page.on('request', record)
    settings(page)
    page.click('#watch-open')
    dialog = page.locator('#preferences')
    expect(dialog.locator('#watch-health')).to_contain_text('Планировщик работает')
    health=ok('watch.health')
    assert health['healthy'] and health['last_pass']>0
    page.screenshot(path='target/r42-health.png')
    panel = dialog.locator('#watch-focus')
    panel.locator('summary').click()
    history = panel.locator('#watch-history')
    search = panel.locator('#watch-focus-search')
    save = panel.get_by_role('button', name='Сохранить', exact=True)
    expect(history).to_be_enabled()
    expect(history).not_to_be_checked()
    expect(save).to_be_disabled()
    history.check()
    expect(search).not_to_be_checked()
    assert ok('watch.focus') == before
    save.click()
    expect(panel.locator('summary')).to_contain_text('только локально')
    local = ok('watch.focus')
    assert local['history'] and not local['endpoint'] and local['analysis'] is None
    assert ok('watch.interests')['enabled'] and ok('watch.list') == rules
    assert len(saves) == 1 and saves[0]['public'] is False

    search.check()
    endpoint = panel.locator('#watch-focus-url')
    public = panel.locator('#watch-focus-consent')
    cloud = panel.locator('#watch-focus-analysis')
    grant = panel.locator('#watch-focus-analysis-consent')
    endpoint.fill('https://cloud.example/search?private')
    expect(public).to_be_disabled()
    endpoint.fill('https://cloud.example/search')
    expect(public).not_to_be_checked()
    expect(cloud).not_to_be_checked()
    expect(save).to_be_disabled()
    public.check()
    expect(save).to_be_enabled()
    cloud.check()
    expect(public).not_to_be_checked()
    recipient = ok('autonomy.get')['current']
    preview = panel.locator('.watch-grant:has(#watch-focus-analysis-consent)')
    expect(preview).to_be_visible()
    expect(preview).to_contain_text(recipient['base_url'])
    expect(preview).to_contain_text(recipient['models']['t1'])
    public.check()
    expect(save).to_be_disabled()
    grant.check()
    expect(save).to_be_enabled()
    for suffix, size in [('', desktop), ('-mobile', dict(width=390, height=844))]:
        page.set_viewport_size(size)
        save.scroll_into_view_if_needed()
        assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth && d.getBoundingClientRect().right <= innerWidth')
        page.screenshot(path=f'target/r42-focus{suffix}.png')
    endpoint.fill('https://other.example/search')
    for consent in (public, grant):
        expect(consent).not_to_be_checked()
    expect(save).to_be_disabled()
    expect(panel.locator('.watch-grant:has(#watch-focus-consent)')).to_contain_text('https://other.example/search')
    assert ok('watch.focus') == local

    panel.locator('summary').click()
    dialog.locator('#watch-interests summary').click()
    learn = dialog.locator('#watch-learn')
    expect(learn).to_be_checked()
    page.once('dialog', lambda prompt: prompt.accept())
    learn.uncheck()
    expect(learn).to_be_enabled()
    expect(panel.locator('summary')).to_contain_text('выключено')
    expect(history).not_to_be_checked()
    cleared = ok('watch.focus')
    assert not cleared['history'] and not cleared['endpoint'] and cleared['analysis'] is None
    assert not ok('watch.interests')['enabled'] and ok('watch.list') == rules
    assert len(saves) == 1
    page.remove_listener('request', record)
    page.click('#settings-close')
    expect(dialog).to_be_hidden()
    page.set_viewport_size(desktop)
