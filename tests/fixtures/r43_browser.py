"""Local refusals never become paid turns. A schedule edit keeps existing grants."""
import json
import sqlite3
import time

from panel_nav import settings
from playwright.sync_api import expect
import r34_watch
import r42_focus


def exercise(page, ok, post, state, restart, login, origin):
    assert not ok('watch.interests')['enabled'] and not ok('watch.list')
    policy = ok('autonomy.get')
    assert policy['mode'] == 'independent' and not policy['direct_send']
    usage = ok('ctl.summary')['usage']['inference']
    page.goto(origin)
    page.wait_for_selector('#content:not([aria-busy])')
    draft, send = page.locator('#draft'), page.locator('#send')
    review = page.locator('#cloud-confirm')
    calls = []

    def record(request):
        if request.url == origin + '/api' and request.method == 'POST':
            body = request.post_data_json
            assert body['op'] not in ('chat', 'agent.chat', 'jobs.cloud')
            if body['op'] == 'watch.decline':
                calls.append(body['data'])

    def submit(text):
        draft.fill(text)
        draft.press('Enter')

    page.on('request', record)
    ok('watch.learn', enabled=True, revision=ok('watch.interests')['revision'])
    for text in ('Не следи за керамикой', 'Мне больше не интересен Godot',
                 "I'm no longer interested in Godot", 'Stop tracking robotics'):
        submit(text)
        expect(send).to_be_enabled()
        expect(review).to_be_hidden()
        expect(page.locator('#preferences')).to_be_hidden()
        expect(draft).to_have_value('')
        assert calls == [dict(text=text)]
        calls.clear()
    expect(page.locator('#toast')).to_contain_text('Больше не слежу')
    page.screenshot(path='target/r43-decline.png')

    ignored = 'Мне больше не интересно, как это работает?'
    for text in ('Расскажи о Godot', ignored):
        submit(text)
        expect(review.locator('pre.review').first).to_have_text(text)
        page.keyboard.press('Escape')
        expect(send).to_be_enabled()
        expect(draft).to_have_value(text)
    assert calls == [dict(text=ignored)]
    calls.clear()

    # Hold the real response until a second Enter and an edit have arrived.
    def delay(route):
        if route.request.post_data_json['op'] != 'watch.decline':
            return route.continue_()
        response = route.fetch()
        expect(send).to_be_disabled()
        draft.press('Enter')
        draft.fill('Новый черновик')
        route.fulfill(response=response)

    page.route(origin + '/api', delay)
    submit(ignored)
    expect(send).to_be_enabled()
    page.unroute(origin + '/api', delay)
    expect(review).to_be_hidden()
    expect(draft).to_have_value('Новый черновик')
    assert calls == [dict(text=ignored)]
    calls.clear()

    # Seed two scheduled manual rules without starting an external read.
    rule = {k:v for k,v in r34_watch.RULE.items() if k not in ('class', 'background')}
    goal = dict(goal='Релизы Atlas', days=30, verify='', priority='normal', digest=9, offset=0, analysis=None)
    future = int(time.time()) + 3600
    with sqlite3.connect(state/'sessions.sqlite3') as db:
        db.executemany('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,?)', [
            ('atlas', json.dumps(dict(rule, initiative=goal)), future), ('other', json.dumps(rule), future)])
        queue = json.dumps([dict(text='Atlas', url=rule['url'])])
        db.execute("INSERT INTO initiatives(id,until,pending,deliver_at) VALUES('atlas',?,?,?)",
                   (future, queue, future))
    stop = 'Больше не следи за Релизы Atlas'
    submit(stop)
    expect(page.locator('#preferences .watch-item')).to_have_count(2)
    expect(draft).to_have_value(stop)
    page.click('#settings-close')
    assert all(w['enabled'] for w in ok('watch.list'))
    ok('watch.delete', id='other', revision=1)
    before, = ok('watch.list')
    assert before['pending'] == 1
    prompts = []

    def cancel(prompt):
        prompts.append(prompt.message)
        prompt.dismiss()

    page.once('dialog', cancel)
    draft.press('Enter')
    expect(send).to_be_enabled()
    assert len(prompts) == 1 and 'Релизы Atlas' in prompts[0] and '1' in prompts[0]
    assert ok('watch.list') == [before]
    expect(draft).to_have_value(stop)
    page.once('dialog', lambda prompt: prompt.accept())
    draft.press('Enter')
    expect(send).to_be_enabled()
    assert calls == [dict(text=stop)] * 3 + [dict(text=stop, id='atlas', revision=1)]
    stopped, = ok('watch.list')
    assert not stopped['enabled'] and not stopped['pending']
    calls.clear()

    settings(page)
    page.click('#watch-open')
    panel = page.locator('#watch-focus')
    panel.locator('summary').click()
    panel.locator('#watch-history').check()
    panel.locator('#watch-focus-search').check()
    endpoint = panel.locator('#watch-focus-url')
    endpoint.fill(r42_focus.ENDPOINT)
    panel.locator('#watch-focus-analysis').check()
    panel.locator('#watch-focus-consent').check()
    panel.locator('#watch-focus-analysis-consent').check()
    save = panel.get_by_role('button', name='Сохранить', exact=True)
    save.click()
    expect(panel.locator('summary')).to_contain_text('поиск и облако')
    saved = ok('watch.focus')
    assert saved['endpoint'] == r42_focus.ENDPOINT and saved['analysis']
    hour = (saved['digest'] + 1) % 24
    panel.locator('#watch-focus-digest').select_option(str(hour))
    expect(panel.locator('.watch-grant:visible')).to_have_count(0)
    expect(save).to_be_enabled()
    save.scroll_into_view_if_needed()
    page.screenshot(path='target/r43-digest.png')
    with page.expect_response(lambda r:r.url==origin+'/api' and r.request.post_data_json['op']=='watch.focus.save') as event:
        save.click()
    response = event.value
    assert response.ok, response.json().get('error')
    expected = dict(saved, digest=hour, revision=saved['revision'] + 1)
    for observed in (response.json()['ok'],ok('watch.focus')):
        assert observed == expected, {k:(expected[k],observed[k]) for k in expected if expected[k]!=observed[k]}
    expect(panel.locator('fieldset')).to_be_enabled()
    expect(save).to_be_disabled()
    endpoint.fill('https://other.example/search')
    expect(save).to_be_disabled()
    for consent in ('#watch-focus-consent', '#watch-focus-analysis-consent'):
        expect(panel.locator(consent)).to_be_visible()
        expect(panel.locator(consent)).not_to_be_checked()
    page.click('#settings-close')
    ok('watch.learn', enabled=False, revision=ok('watch.interests')['revision'])
    assert not ok('watch.interests')['enabled'] and not ok('watch.focus')['endpoint']
    provider = ok('provider')
    fields = {k:provider[k] for k in ('kind', 'base_url', 'models', 'allow_public', 'limit', 'max_output')}
    ok('watch.resume', id='atlas', revision=stopped['revision'])
    ok('save_provider', **dict(fields, allow_public=False))
    page.reload()
    page.locator('details:has(#draft) summary').click()
    expect(send).to_have_count(0)
    submit(stop)
    expect(page.locator('#toast')).to_contain_text('Больше не слежу')
    assert calls == [dict(text=stop)]
    stopped, = ok('watch.list')
    assert not stopped['enabled']
    ok('watch.delete', id='atlas', revision=stopped['revision'])
    ok('save_provider', **fields)
    page.reload()
    page.wait_for_selector('#content:not([aria-busy])')
    expect(send).to_be_enabled()
    assert not ok('autonomy.get')['stale'] and not ok('watch.interests')['enabled']
    assert ok('ctl.summary')['usage']['inference'] == usage
    page.remove_listener('request', record)
