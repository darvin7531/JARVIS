"""Prepare a saved chat through the authenticated R20 gateway and local HTTP peer."""
import json

from playwright.sync_api import expect
from panel_nav import settings


def exercise(page, ok, post, destination):
    session = dict(id=None, revision=0)
    request = {'class': 'public', 'tier': 't2', 'destination': destination}
    prompts = [f'План выставки «Маяк»: стенд {n}' for n in range(1, 42)]
    for n, text in enumerate(prompts, 1):
        context = n == 17
        if context:
            prepared = ok('session.prepare', **session)
            assert prepared['summary'].strip() and prepared['through'] > 0
        response = post('chat', **request, text=text, session=dict(session, context=context))
        frame = json.loads(response.text().splitlines()[-1])
        assert 'ok' in frame, (n, frame.get('error'))
        meta = frame['ok']['session']
        session.update(id=meta['id'], revision=meta['revision'])
        if context:
            assert meta['compacted'] is True and 0 < meta['used'] <= 16
        if n in (20, len(prompts)):
            chat = ok('session.open', id=session['id'])
            assert chat['count'] == n
            assert [(t['text'], t['reply']) for t in chat['turns']] == [(p, 'Готово') for p in prompts[:n]]

    latest = ok('session.page', id=session['id'])
    assert latest['turns'] == chat['turns'][-32:]
    older = ok('session.page', **session, before=latest['before'])
    assert older['before'] is None
    assert older['turns'] + latest['turns'] == chat['turns']

    current = ok('session.prepare', **session)
    page.reload()
    expect(page.locator('.mine')).to_have_text(prompts[-32:])
    page.click('#session-older')
    expect(page.locator('.mine')).to_have_text(prompts)
    expect(page.locator('#session-older')).to_have_count(0)
    settings(page)
    expect(page.locator('#session-context')).not_to_be_checked()
    summary = page.get_by_role('button', name='Сводка чата', exact=True)
    expect(summary).to_be_visible()
    summary.click()
    dialog = page.get_by_role('dialog', name='Сводка чата')
    expect(dialog.locator('pre')).to_have_text(current['summary'])
    page.screenshot(path='target/r49-local.png')
