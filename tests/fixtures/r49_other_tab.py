from playwright.sync_api import expect


def exercise(page, ok):
    review = ok('agent.status')
    assert review['status'] == 'review'
    draft = page.locator('#draft')
    expect(draft).to_be_hidden()
    expect(page.locator('#agent-reject')).to_be_visible()
    other = page.context.new_page()
    try:
        other.goto(page.url)
        other.locator('#agent-reject').click()
        expect(other.locator('#draft')).to_be_visible()
        stopped = ok('agent.status')
        assert stopped['id']==review['id'] and stopped['status']=='cancelled'
        assert stopped['events'][-1]['status']=='rejected'
    finally:
        other.close()
        page.bring_to_front()
    expect(draft).to_be_visible(timeout=15000)
    expect(page.locator('#agent-approve, #agent-reject, #agent-cancel')).to_have_count(0)
    expect(page.locator('.thread .reply .bubble').last).to_contain_text('Задание остановлено')
    print('R49: cancellation in another tab unlocks the inline chat without reload')
