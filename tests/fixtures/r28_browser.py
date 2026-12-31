"""Exercise the owner-approved search and comparison through the hosted panel."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, ok, endpoint, base):
    goal = 'Когда откроется выставка Atlas?'
    urls = ['https://museum.example/atlas', 'https://city.example/atlas']
    titles = ['Музей', 'Афиша']
    quotes = ['Открытие 12 мая.', 'Открытие 14 мая.']
    finding = 'Даты открытия расходятся.'

    def send(selector, op, data):
        with page.expect_response(lambda r: r.url.endswith('/api') and r.request.post_data_json['op']==op) as reply:
            page.click(selector)
        response = reply.value
        assert response.request.post_data_json == dict(op=op, data=data)
        assert response.ok, (op, response.status)
        return response.json()['ok']

    def capture(name):
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path=f'target/r28-{name}.png', full_page=True)

    settings(page,'research')
    question = page.locator('#research-goal')
    manual = page.locator('#research-urls')
    consent = page.locator('#research-consent')
    launch = page.locator('#research-launch')
    question.fill(goal)
    manual.fill('\n'.join(urls))
    consent.check()
    expect(launch).to_be_enabled()
    browser = page.locator('#research-browser')
    expect(browser).not_to_be_checked()
    browser.check()
    expect(consent).not_to_be_checked()
    expect(launch).to_be_disabled()
    consent.check()
    capture('browser-consent')
    for invalid in [urls[0], urls[1]+'?key=x', urls[1]+'#part', 'https://user'+'@'+'city.example/', 'http://city.example/']:
        manual.fill(urls[0]+'\n'+invalid)
        expect(consent).not_to_be_checked()
        expect(consent).to_be_disabled()
        expect(browser).not_to_be_checked()
    manual.fill('\n'.join(f'https://museum.example/{n}' for n in range(6)))
    expect(consent).to_be_disabled()
    manual.fill('')
    page.click('#research-search summary')
    page.fill('#research-endpoint', endpoint)
    query = page.locator('#research-query')
    search_consent = page.locator('#research-search-consent')
    expect(query).to_have_value('')
    query.fill('я'*257)
    expect(search_consent).to_be_disabled()
    query.fill('я'*256)
    search_consent.check()
    query.fill('Atlas')
    expect(search_consent).not_to_be_checked()
    expect(page.locator('#research-find')).to_be_disabled()
    search_consent.check()
    page.fill('#research-endpoint', endpoint+'/wrong')
    expect(search_consent).not_to_be_checked()
    expect(search_consent).to_be_disabled()
    page.fill('#research-endpoint', endpoint)
    expect(search_consent.locator('..')).to_contain_text(endpoint)
    search_consent.check()
    results = send('#research-find', 'jobs.search', {'endpoint':endpoint, 'query':'Atlas', 'class':'public'})
    assert results == [dict(url=url, title=title) for url,title in zip(urls,titles)]
    options = page.locator('#research-results label')
    expect(options).to_have_count(2)
    expect(search_consent).not_to_be_checked()
    expect(page.locator('#content a')).to_have_count(0)
    for i, url in enumerate(urls):
        option = options.nth(i)
        expect(option).to_contain_text(titles[i])
        expect(option).to_contain_text(url)
        box = option.get_by_role('checkbox')
        expect(box).not_to_be_checked()
        box.check()
        if i==0:
            expect(consent).to_be_disabled()
    consent.check()
    options.last.get_by_role('checkbox').uncheck()
    expect(consent).not_to_be_checked()
    expect(launch).to_be_disabled()
    options.last.get_by_role('checkbox').check()
    consent.check()
    question.fill('я'*1025)
    expect(consent).to_be_disabled()
    expect(consent).not_to_be_checked()
    question.fill(goal)
    consent.check()
    page.select_option('#research-tier', 't3')
    expect(consent).not_to_be_checked()
    expect(launch).to_be_disabled()
    for text in [*urls, 'lead', base]:
        expect(page.locator('#research-review')).to_contain_text(text)
    consent.check()
    capture('selection')
    data = {'goal':goal, 'urls':urls, 'class':'public', 'background':True, 'tier':'t3', 'max_output':512,
            'destination':dict(kind='local', model='lead', base_url=base)}
    row, = send('#research-launch', 'jobs.research', data)
    report = page.locator('#research-report')
    expect(report).to_contain_text(finding, timeout=30000)
    expect(report).to_contain_text('Расхождение')
    expect(page.locator('.job-item[aria-current]')).to_contain_text('Исследование')
    expect(page.locator('#agent-answer')).to_have_count(0)
    expect(page.locator('#job-handoff')).to_be_enabled()
    item, = [j for j in ok('jobs.list') if j['id']==row['id']]
    assert item['research'] and item['status']=='done' and item['goal']==goal
    job = ok('jobs.open', id=item['id'])
    assert job['research'] and job['stage']=='done' and job['urls']==urls
    assert job['findings']==[dict(kind='conflict', text=finding,
                                  refs=[dict(id=i, quote=q) for i,q in enumerate(quotes,1)])]
    assert finding in job['answer']
    expect(report).to_contain_text('Прочитано страниц: 2 из 2')
    expect(report.locator('a')).to_have_count(2)
    for i, url in enumerate(urls):
        source = job['sources'][i]
        assert source['url']==url and source['id']==i+1 and quotes[i] in source['excerpt']
        assert url in job['answer'] and f'[{i+1}]' in job['answer']
        quote = report.locator('blockquote').nth(i)
        expect(quote).to_be_visible()
        expect(quote).to_contain_text(f'[{i+1}]')
        expect(quote).to_contain_text(quotes[i])
        link = report.locator('a').nth(i)
        expect(link).to_have_attribute('href', url)
        expect(link).to_have_attribute('rel', 'noopener noreferrer')
    capture('report')
    page.set_viewport_size({'width':390, 'height':844})
    capture('report-mobile')
