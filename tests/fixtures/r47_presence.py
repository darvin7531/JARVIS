"""Run on the authenticated, focused chat page, with no modal open."""
import re

from playwright.sync_api import expect


def exercise(page):
    preview = 'Задача завершена: <b>готово</b> & <img src=x>'
    ticket = 'a' * 32
    beats, receipts = [], []

    def intercept(route):
        body = route.request.post_data_json
        if body['op'] == 'panel.presence':
            beats.append(body['data'])
            sent = receipts and receipts[-1]['ticket'] == ticket
            event = dict(ticket=ticket, text=preview) if body['data']['active'] and not sent else None
        elif body['op'] == 'panel.received':
            receipts.append(body['data'])
            event = True
        else:
            return route.fallback()
        route.fulfill(json={'ok': event})

    def response(op, timeout=3000):
        return page.expect_response(lambda r: r.url.endswith('/api') and r.request.post_data_json['op'] == op,
                                    timeout=timeout)

    page.bring_to_front()
    expect(page.locator('#session-new')).to_be_enabled()
    original = page.viewport_size
    card = page.get_by_role('region', name='JARVIS', exact=True)
    try:
        page.set_viewport_size(dict(width=390, height=844))
        with response('panel.received', 12000):
            page.route('**/api', intercept)
            page.keyboard.press('Shift')
        tab = beats[0]['tab']
        assert re.fullmatch('[0-9a-f]{32}', tab)
        assert beats[0] == dict(tab=tab, active=True) and beats[0]['active'] is True
        assert receipts == [dict(tab=tab, ticket=ticket)]
        expect(card).to_be_visible()
        expect(card).to_contain_text('Полный текст')
        expect(card.get_by_role('status')).to_have_text(preview)
        expect(card.locator('b,img')).to_have_count(0)
        expect(page.locator('#toast')).not_to_contain_text(preview)
        assert card.evaluate('c => c.scrollWidth <= c.clientWidth && c.getBoundingClientRect().right <= innerWidth')
        page.screenshot(path='target/r47-presence.png')

        # Headless tabs can all report focus; dispatch window lifecycle events explicitly.
        with response('panel.presence'):
            page.evaluate("window.dispatchEvent(new Event('blur'))")
        assert beats[-1] == dict(tab=tab, active=False) and beats[-1]['active'] is False
        expect(card).to_have_count(0)
        ticket = 'b' * 32
        with response('panel.received'):
            page.evaluate("window.dispatchEvent(new Event('focus'))")
        assert beats[-1] == dict(tab=tab, active=True)
        assert len(receipts) == 2 and receipts[-1] == dict(tab=tab, ticket=ticket)
        card.get_by_role('button', name='Закрыть уведомление').click()
        expect(card).to_have_count(0)
    finally:
        page.unroute('**/api', intercept)
        page.set_viewport_size(original)
