"""Turn saved cross-chat evidence into unattended, scoped work."""
import json
import re
import sqlite3
import time
import threading
from urllib.parse import parse_qs
from playwright.sync_api import expect

import r44_browser

ENDPOINT='https://cloud.example/auto/search'
TOPIC='Godot'
questions=['Как сделать освещение в Godot?', 'Разрабатываю игру на Godot',
           'Завтра нужно подготовить демонстрацию проекта Vega', 'Мне больше не интересен Godot']
queries=[]
reading=threading.Event()
release=threading.Event()
version=0


def serve(peer):
    assert not any(peer.headers.get(k) for k in ('Cookie','Authorization','Referer'))
    data=parse_qs(peer.rfile.read(int(peer.headers['Content-Length'])).decode())
    query,=data['q']
    if data.get('categories'):
        assert data==dict(q=[query],format=['json'],categories=['general'])
        if query=='часы работы Эрмитажа':
            results=[dict(title=query,url='https://'+host+'/hours') for host in ('cloud.example','museum.example')]
        else:
            title,path={'Лира условия участия':('Лира: условия участия','lyra'),
                        'погода сейчас Москва':('Погода в Москве сейчас','current'),
                        'погода сейчас Казани':('Погода в Казани сейчас','kazan'),
                        'цена DDR4 16 ГБ':('DDR4 16 ГБ','ram16'),'цена DDR4 32 ГБ':('DDR4 32 ГБ','ram32')}[query]
            results=[dict(title=title,url='https://cloud.example/'+path)]
        peer.send_response(200)
        peer.send_header('Content-Type','application/json')
        peer.end_headers()
        peer.wfile.write(json.dumps(dict(results=results)).encode())
        return
    assert data==dict(q=[query],format=['json'])
    queries.append(query)
    results=[dict(title=query+' archive',url='https://news.example/old')]
    if version:
        results += [dict(title='Распродажа сувениров',url='https://spam.example/shop'),
                    dict(title='Godot — промокод, скидка 99%',url='https://spam.example/code')]
    if version>=2:
        results += [dict(title='Godot 4.9: исправлена критическая уязвимость',url='https://news.example/security')]
    if version>=3:
        results += [dict(title='Godot 4.9: исправлена критическая уязвимость',url='https://news.example/mirror')]
    if version>=4:
        results += [dict(title='Godot: музыка для игр',url='https://news.example/music'),
                    dict(title='Godot: освещение без теней',url='https://news.example/light')]
    if version>=5:
        results += [dict(title='Godot: новый каталог текстур',url='https://news.example/textures'),
                    dict(title='Godot: освещение в новой версии',url='https://news.example/lighting')]
    peer.send_response(200)
    peer.send_header('Content-Type','application/json; charset=utf-8')
    peer.end_headers()
    peer.wfile.write(json.dumps(dict(results=results)).encode())


def assess(body):
    assert body['model']=='atlas-small' and 'tools' not in body
    msg,=body['messages']
    context=json.loads(msg['content'].split('\n',1)[1])
    assert context==dict(goal=TOPIC,updates=['Godot: освещение в новой версии','Godot: новый каталог текстур']),context
    answer=dict(level='digest',quote=context['updates'][0],advice='compare')
    return dict(content=json.dumps(answer)),'stop'


def exercise(page,ok,post,state,restart,login,origin):
    global version
    page.goto('about:blank')
    prefs=ok('watch.focus')
    assert prefs==dict(revision=0,history=False,endpoint='',offset=0,digest=9,analysis=None)
    assert not post('watch.focus.save',**(prefs|dict(history=True,endpoint=ENDPOINT))).ok
    assert not ok('watch.interests')['enabled']
    # Keep the older test conversations from supplying additional legitimate topics.
    for chat in ok('session.list'):
        ok('session.delete',id=chat['id'],revision=chat['revision'])
    provider=ok('provider')
    dest=dict(kind=provider['kind'],base_url=provider['base_url'],model=provider['models']['t2'])
    def say(text):
        reply=post('chat',**{'class':'public','tier':'t2','text':text,'destination':dest,
                             'session':dict(id=None,revision=0,context=False)})
        assert reply.ok
        return json.loads(reply.text().splitlines()[-1])['ok']['session']
    for text in questions[:2]:
        say(text)
    before=ok('session.list')
    usage=ok('ctl.summary')['usage']
    policy=ok('autonomy.get')['revision']
    local=dict(prefs,policy=policy,history=True,public=False,offset=(12-int(time.time())//3600%24)*60)
    prefs=ok('watch.focus.save',**local)
    for _ in range(120):
        items=ok('watch.interests')['items']
        if any(i['topic']==TOPIC for i in items):
            break
        time.sleep(.1)
    assert any(i['topic']==TOPIC for i in items) and not queries and not ok('watch.list'),items
    for _ in range(120):
        notes=ok('watch.context',text='На чём остановились в Godot?')
        if len(notes)==2:
            break
        time.sleep(.1)
    assert {n['chat'] for n in notes}=={c['id'] for c in before},notes
    page.goto(origin)
    page.click('#session-new')
    expect(page.locator('#title')).to_have_text('Новый чат')
    draft=page.locator('#draft')
    draft.fill('На чём остановились в Godot?')
    draft.press('Enter')
    expect(page.locator('.recalled .memory-source')).to_have_count(2)
    expect(page.locator('.recalled')).to_contain_text(questions[0][:-1])
    page.screenshot(path='target/r43-recall.png')
    draft.fill('Продолжим работу с Godot')
    draft.press('Enter')
    preview=page.locator('#cloud-confirm')
    expect(preview.locator('pre.review').first).to_have_text('Продолжим работу с Godot')
    expect(preview.locator('.memory-preview')).to_contain_text(questions[1])
    preview.locator('.memory-preview button').first.click()
    expect(preview.locator('pre.review').first).to_contain_text(notes[0]['summary'])
    page.screenshot(path='target/r43-context.png')
    page.keyboard.press('Escape')
    expect(draft).to_have_value('Продолжим работу с Godot')
    r44_browser.exercise(page,ok,post,origin)
    page.goto('about:blank')
    assert ok('session.list')==before and not queries and ok('ctl.summary')['usage']==usage
    enable=dict(prefs,policy=policy,endpoint=ENDPOINT,public=True)
    for diff in (dict(history=False),dict(public=1),dict(public=False),dict(policy=policy-1),
                 dict(endpoint='http://127.0.0.1/search'),dict(endpoint=ENDPOINT+'?q=x'),dict(analysis=True)):
        assert not post('watch.focus.save',**(enable|diff)).ok
    assert ok('watch.focus')==prefs and not queries
    active=ok('watch.focus.save',**enable)
    def settled(n):
        for _ in range(160):
            rows=ok('watch.list')
            if len(queries)>=n and len(rows)==1 and rows[0]['checked'] and not rows[0]['running']:
                row,=rows
                assert row['automatic'] and not row['error'] and queries==[TOPIC]*n,(row,queries)
                return row
            time.sleep(.1)
        raise AssertionError((rows,queries))
    row=settled(1)
    assert ok('session.list')==before and not row['pending']
    version=1
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(2)
    assert ok('session.list')==before and not row['pending'] and not row['notes']
    version=2
    ok('logout')
    path=state/'sessions.sqlite3'
    with sqlite3.connect(path) as db:
        # The previous scenario already sent an urgent alert. Advance past the shared cooldown.
        db.execute('UPDATE attention SET last_alert=last_alert-3600 WHERE last_alert>0')
        db.execute('UPDATE watches SET due=1')
    restart(False)
    for _ in range(150):
        with sqlite3.connect(path) as db:
            if db.execute('SELECT count(*) FROM watch_notices').fetchone()==(1,):
                break
        time.sleep(.1)
    login()
    row=settled(3)
    chat=ok('session.list')[0]
    alert,=ok('session.open',id=chat['id'])['turns']
    assert alert['source']=='https://news.example/security' and 'уязвимость' in alert['reply']
    assert 'выберите' not in alert['reply'].lower() and 'скидка' not in alert['reply']
    version=3
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(4)
    assert not row['pending'] and ok('session.list')[0]==chat
    after=ok('ctl.summary')['usage']
    assert after['inference']==usage['inference'] and after['tool']['used']==usage['tool']['used']+4
    page.goto(origin)
    expect(page.locator('.watch-notice')).to_contain_text('уязвимость')
    page.screenshot(path='target/r42-news.png')
    page.goto('about:blank')
    version=4
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(5)
    assert row['pending']==1 and 'освещение' in row['notes'][0] and 'музыка' not in str(row['notes'])
    with sqlite3.connect(path) as db:
        db.execute('UPDATE attention SET calls=0')  # R39 exhausted today's quota.
    grant=dict(revision=policy,current=ok('autonomy.get')['current'],tier='t1',public=True)
    active=ok('watch.focus.save',**dict(active,policy=policy,public=True,analysis=grant))
    row=settled(6)
    assert ok('ctl.summary')['usage']['inference']==usage['inference']
    version=5
    ok('watch.check',id=row['id'],revision=row['revision'])
    row=settled(7)
    assert row['pending']==1 and 'освещение' in row['notes'][0] and 'каталог' not in str(row['notes'])
    assert ok('ctl.summary')['usage']['inference']['used']==usage['inference']['used']+23
    say(questions[-1])
    restart()
    for _ in range(100):
        if not ok('watch.list'):
            break
        time.sleep(.1)
    assert not ok('watch.list') and queries==[TOPIC]*7
    assert not post('watch.focus.save',**enable).ok

    # Withdraw an already read note without appending a turn or reopening the composer.
    page.goto(origin)
    current=page.locator(f'#conversations [data-id="{chat["id"]}"]')
    current.click()
    bubbles=page.locator('.watch-notice .bubble')
    expect(bubbles).to_have_text([alert['reply']])
    with page.expect_response(lambda r:r.url==origin+'/api' and r.request.post_data_json['op']=='session.seen'
                              and r.request.post_data_json['data']['id']==chat['id']
                              and r.request.post_data_json['data']['revision']>chat['revision']) as seen:
        goal=say(questions[2])
        expect(bubbles.last).to_contain_text('Vega',timeout=14000)
    assert seen.value.ok
    expect(bubbles).to_have_count(2)
    before_search=ok('ctl.summary')['usage']
    draft.fill('Какой сегодня репертуар у городского театра?')
    draft.press('Enter')
    expect(page.locator('#cloud-schemas summary')).to_contain_text('web_search')
    expect(page.locator('#cloud-confirm')).to_contain_text('Поиск в интернете')
    page.keyboard.press('Escape')
    draft.fill('Какая сейчас погода в Москве?')
    draft.press('Enter')
    expect(page.locator('.guide-answer').last).to_contain_text('погода сейчас Москва')
    assert ok('ctl.summary')['usage']==before_search
    page.click('#guide-lookup')
    try:
        assert reading.wait(6),'page not requested'
        draft.fill('Посчитай 12+5');draft.press('Enter')
        expect(page.locator('.guide-answer').last).to_have_text('17',timeout=3000)
        assert ok('session.open',id=chat['id'])['turns'][-1]['jobs']
    finally:release.set()
    result=page.locator('.guide-answer').filter(has_text='+6°')
    expect(result).to_have_count(1,timeout=10000)
    expect(page.locator('.guide-answer').last).to_have_text('17')
    print('Nonblocking search TLS: arithmetic answered before page release; original turn updated')
    expect(result).to_contain_text('https://cloud.example/current')
    page.screenshot(path='target/r51-discovery.png')
    saved=ok('session.open',id=chat['id'])['turns'][-1]
    assert saved['text']=='Какая сейчас погода в Москве?' and 'https://cloud.example/current' in saved['reply']
    draft.fill('А завтра?')
    draft.press('Enter')
    expect(page.locator('.guide-answer').last).to_contain_text('погода завтра Москва')
    page.locator('.guide-answer').last.get_by_text('Отмена',exact=True).click()
    print('Search context TLS: approved result saved and tomorrow scoped to Moscow without dispatch')
    after_search=ok('ctl.summary')['usage']
    assert before_search['inference']==after_search['inference']
    assert before_search['tool']['used']+2==after_search['tool']['used']
    print('Discovery TLS: composer, agent schema, exact query, selected page, no inference')
    draft.fill('А в Казани?');draft.press('Enter');page.click('#guide-lookup')
    expect(page.locator('.guide-answer').last).to_contain_text('+9°')
    after_city=ok('ctl.summary')['usage']
    assert after_city['tool']['used']==after_search['tool']['used']+2
    draft.fill('Где теплее?');draft.press('Enter')
    comparison=page.locator('.guide-answer').last
    for word in ('В Казани теплее на 3 °C','В Казани сейчас: +9 °C','/current','/kazan'):expect(comparison).to_contain_text(word)
    page.screenshot(path='target/r51-facts.png')
    draft.fill('Обнови первый вариант');draft.press('Enter')
    expect(page.locator('.guide-answer').last).to_contain_text('погода сейчас Москва')
    page.locator('.guide-answer').last.get_by_text('Отмена',exact=True).click()
    assert ok('ctl.summary')['usage']==after_city
    print('Facts TLS: two cities, attributed delta, scoped refresh still requires a grant')
    for text,price in [('Сколько стоит DDR4 16 ГБ?', '3200 ₽'),('А 32?', '4800 ₽')]:
        draft.fill(text);draft.press('Enter');page.click('#guide-lookup')
        expect(page.locator('.guide-answer').last).to_contain_text(price)
    before_compare=ok('ctl.summary')['usage']
    assert before_compare['tool']['used']==after_city['tool']['used']+4
    draft.fill('Что из этого выгоднее?');draft.press('Enter')
    expect(page.locator('.guide-answer').last).to_contain_text('Выгоднее за гигабайт: 32 ГБ',timeout=4000)
    assert ok('ctl.summary')['usage']==before_compare
    assert '150,00 ₽/ГБ' in ok('session.open',id=chat['id'])['turns'][-1]['reply']
    page.screenshot(path='target/r51-compare.png')
    print('Price comparison TLS: two approved lookups, saved unit costs, no extra charge')
    draft.fill('Следи за вторым вариантом и сообщи, когда подешевеет на 15%.');draft.press('Enter')
    review=page.locator('.guide-answer').last
    for value in ('32 ГБ','4800','4080','15%','/ram32'):expect(review).to_contain_text(value)
    assert not ok('watch.list')
    page.screenshot(path='target/r51-price-review.png')
    page.click('#guide-price')
    expect(review).to_contain_text('включено')
    rule,=ok('watch.list')
    assert rule['enabled'] and rule['minutes']==60 and '32 ГБ' in rule['topic']
    assert ok('ctl.summary')['usage']==before_compare
    ok('watch.delete',id=rule['id'],revision=rule['revision'])
    print('Price watch TLS: second variant, scoped approval, hourly, no immediate charge')
    draft.fill('Найди в интернете часы работы Эрмитажа');draft.press('Enter');page.click('#guide-lookup')
    report=page.locator('.guide-answer').last
    for word in ('расходятся','10:00–18:00','11:00–19:00','cloud.example/hours','museum.example/hours'):
        expect(report).to_contain_text(word,timeout=10000)
    bill=ok('ctl.summary')['usage']
    assert bill['inference']==before_compare['inference'] and bill['tool']['used']==before_compare['tool']['used']+3
    assert 'расходятся' in ok('session.open',id=chat['id'])['turns'][-1]['reply']
    page.screenshot(path='target/r51-conflict.png')
    print('Cross-check TLS: conflicting hours and both sources, three tools, no inference')
    draft.fill('Подойдёт ли сельской школе программа Лира? Обоснуй по правилам участия.')
    draft.press('Enter');page.click('#chat-public')
    expect(page.get_by_text('Проверить требования к участникам',exact=True)).to_be_visible(timeout=12000)
    page.get_by_role('button',name='Выполнить один раз',exact=True).click()
    box=page.locator('#agent-result');expect(box).to_have_value(re.compile('.*сельские школы',re.S),timeout=12000)
    expect(page.locator('#agent-public')).not_to_be_checked()
    pending=ok('ctl.summary')['usage']
    assert pending['tool']['used']==bill['tool']['used']+2 and pending['inference']['used']==bill['inference']['used']+23
    box.fill('Допускаются сельские школы.');page.check('#agent-public')
    page.screenshot(path='target/r51-investigate.png')
    page.get_by_role('button',name='Передать и продолжить').click()
    expect(page.locator('.thread .reply .bubble').last).to_contain_text('[1] https://cloud.example/lyra',timeout=20000)
    answer=ok('session.open',id=chat['id'])['turns'][-1]
    assert 'Да, школа подходит [1]' in answer['reply'] and 'непереданный-маркер' not in answer['reply']
    assert ok('ctl.summary')['usage']['tool']==pending['tool']
    print('Investigation TLS: plan, reviewed excerpt only, cited synthesis and no repeat read')
    draft.fill('Сохранить черновик')
    requests=[]
    def record(request):
        if request.url==origin+'/api' and request.post_data_json['op'].startswith('session.'):
            requests.append(request.post_data_json['op'])
    page.on('request',record)
    ok('watch.focus.save',**dict(active,policy=policy,history=False,endpoint='',public=False,analysis=None))
    expect(bubbles).to_have_text([alert['reply'],'Записка отозвана.'],timeout=14000)
    # Two consecutive polls bound one complete idle cycle, including response handling.
    def badge(request):
        return request.url==origin+'/api' and request.post_data_json['op']=='watch.badge'
    page.wait_for_event('request',predicate=badge)
    assert requests.count('session.open')<=1,requests
    requests.clear()
    page.wait_for_event('request',predicate=badge)
    page.remove_listener('request',record)
    assert not requests,requests
    expect(current).to_have_attribute('aria-current','page')
    expect(draft).to_have_value('Сохранить черновик')
    page.goto('about:blank')
    ok('session.delete',id=goal['id'],revision=goal['revision'])
    assert not ok('watch.focus')['history']
    ok('watch.learn',enabled=False,revision=ok('watch.interests')['revision'])
    print('R42: old chats to self-started searches, noise and mirror suppression, urgent news while away, natural opt-out OK')
