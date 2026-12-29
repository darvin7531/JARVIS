"""An ordinary owner turn, explicit web search and a resumed memory review in chat."""
from playwright.sync_api import expect


def exercise(page, ok, endpoint, base):
    goal = 'Сравни даты открытия Atlas в интернете и сверь с заметкой'
    urls = ['https://museum.example/atlas', 'https://city.example/atlas']
    excerpt = 'Atlas: открытие 12 мая.'
    desktop = {'width':1360, 'height':920}
    requests = []

    def record(request):
        if request.url.endswith('/api') and request.method=='POST':
            body = request.post_data_json
            if body['op'] in ('jobs.search','jobs.research','jobs.start','jobs.approve','jobs.share'):
                requests.append(body)

    def reopen():
        page.set_viewport_size(desktop)
        page.reload()
        page.wait_for_selector('#session-new:enabled',state='attached')

    def capture(name):
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path=f'target/r29-{name}.png', full_page=True)

    def answer():
        bubble = page.locator('.thread .reply .bubble').last
        expect(bubble).to_contain_text('По заметке Atlas открытие 12 мая', timeout=30000)
        for text in ['Открытие 12 мая.', 'Открытие 14 мая.', *urls]:
            expect(bubble).to_contain_text(text)

    page.on('request', record)
    reopen()
    before = {item['id'] for item in ok('jobs.list')}
    page.fill('#draft', goal)
    page.click('#send')
    plan = page.locator('.thread .assistant-proposal')
    expect(plan).to_be_visible(timeout=30000)
    for text in ['Сопоставить даты и проверить заметку', 'Аналитик', 'Core / memory / web', 'lead', base]:
        expect(plan).to_contain_text(text)
    query = plan.locator('.assistant-query')
    address = plan.locator('.assistant-endpoint')
    manual = plan.locator('.assistant-urls')
    find = plan.locator('.assistant-find')
    consent = plan.locator('.assistant-consent')
    launch = plan.locator('.assistant-start')
    expect(query).to_have_value('Atlas')
    expect(address).to_have_value('')
    expect(manual).to_have_value('')
    expect(find).to_be_disabled()
    expect(launch).to_be_disabled()
    manual.fill('\n'.join(urls))
    consent.check()
    expect(launch).to_be_enabled()
    manual.fill(urls[0]+'\nhttp://city.example/atlas')
    expect(consent).not_to_be_checked()
    expect(consent).to_be_disabled()
    manual.fill('')
    address.fill(endpoint)
    allow = plan.locator('.assistant-allow')
    allow.check()
    query.fill('Atlas?')
    expect(find).to_be_disabled()
    query.fill('Atlas')
    allow.check()
    assert not requests
    find.click()
    options = plan.locator('.assistant-results label')
    expect(options).to_have_count(2)
    expect(plan.locator('a')).to_have_count(0)
    for i, url in enumerate(urls):
        option = options.nth(i)
        expect(option).to_contain_text(['Музей','Афиша'][i])
        expect(option).to_contain_text(url)
        box = option.get_by_role('checkbox')
        expect(box).not_to_be_checked()
        expect(consent).to_be_disabled()
        box.check()
    consent.check()
    options.last.get_by_role('checkbox').uncheck()
    expect(consent).not_to_be_checked()
    expect(launch).to_be_disabled()
    options.last.get_by_role('checkbox').check()
    consent.check()
    for url in urls:
        expect(plan.locator('.assistant-selected')).to_contain_text(url)
    capture('proposal')
    page.set_viewport_size({'width':390, 'height':844})
    capture('proposal-mobile')
    page.set_viewport_size(desktop)
    assert requests == [dict(op='jobs.search', data={'class':'public','endpoint':endpoint,'query':'Atlas'})]
    assert {item['id'] for item in ok('jobs.list')} == before
    launch.click()
    monitor = page.locator('.thread .assistant-monitor')
    approve = monitor.get_by_role('button', name='Выполнить один раз')
    expect(approve).to_be_visible(timeout=30000)
    assert [r['op'] for r in requests] == ['jobs.search','jobs.start']
    data = requests[-1]['data']
    assert data['urls']==urls and data['background'] is True and data['class']=='public'
    jobs = [job for job in ok('jobs.list') if job['id'] not in before]
    research, = [job for job in jobs if job.get('research')]
    assert research['status']=='done' and ok('jobs.open', id=research['id'])['urls']==urls
    review, = [job for job in jobs if job['status']=='review']
    event = ok('jobs.open', id=review['id'])['events'][-1]
    assert event['name']=='memory' and not event['auto'] and 'result' not in event
    reopen()
    expect(approve).to_be_visible(timeout=30000)
    expect(monitor.locator('.review')).to_contain_text('Atlas')
    capture('review')
    approve.click()
    result = monitor.get_by_role('textbox', name='Текст для модели')
    expect(result).to_be_visible(timeout=30000)
    assert 'Atlas' in result.input_value()
    assert requests[-1] == dict(op='jobs.approve', data=dict(id=review['id'],revision=review['revision']))
    share = ok('jobs.open', id=review['id'])
    assert share['status']=='share'
    public = monitor.get_by_role('checkbox', name='Текст публичный', exact=False)
    public.check()
    result.fill(excerpt)
    expect(public).not_to_be_checked()
    with page.expect_response(lambda r: r.url.endswith('/api') and r.request.post_data_json['op']=='jobs.list'):
        public.check()
    expect(result).to_have_value(excerpt)
    expect(public).to_be_checked()
    page.set_viewport_size({'width':390, 'height':844})
    capture('share-mobile')
    monitor.get_by_role('button', name='Передать и продолжить').click()
    answer()
    assert requests[-1] == dict(op='jobs.share', data={'id':share['id'],'revision':share['revision'],
                                                        'class':'public','text':excerpt})
    assert ok('jobs.open', id=share['id'])['events'][-1]['shared']==excerpt
    capture('answer-mobile')
    reopen()
    answer()
    assert [r['op'] for r in requests] == ['jobs.search','jobs.start','jobs.approve','jobs.share']
    capture('answer')
    # A direct public-note request finishes in the same chat with no owner action.
    page.click('#session-new')
    page.fill('#draft','Найди в памяти дату открытия Atlas')
    page.press('#draft','Enter')
    expect(page.locator('.thread .reply .bubble')).to_contain_text('По заметке Atlas открытие 12 мая',timeout=30000)
    expect(page.locator('#send')).to_be_enabled()
    assert [r['op'] for r in requests] == ['jobs.search','jobs.start','jobs.approve','jobs.share']
    assert not page.locator('.assistant-proposal, .assistant-monitor, #chat-assistant').count()
    capture('automatic')
    page.remove_listener('request', record)
