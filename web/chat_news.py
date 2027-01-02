"""Local owner requests. Never use a model, quoted message or page to build a query."""
import json
import re
import time

from aiohttp import ClientError

import focus
import interests
import research
from extensions import require


NEWS = re.compile(r'(?:ну )?(?:(?:давай|собери|покажи|найди|расскажи|какие|можешь собрать) (?:мне )?)?'
                  r'(?:(?:последние|свежие|новые) )?новости (?:по поводу|про|о|об|по) (.+?)'
                  r'( из моих источников| по ранее подобранным источникам)?'
                  r'(?: можешь (?:мне )?собрать| за неделю| за последнюю неделю)?[?!.]*',re.I)
SOURCES = re.compile(r'(?:(?P<saved>покажи (?:мне )?источники|какие источники ты отслеживаешь)|'
                     r'(?P<refresh>обнови список источников)|'
                     r'(?:(?:найди|подбери|поищи|собери) (?:мне )?)?источники) '
                     r'(?:по теме|по|про|для|о|об) (?P<topic>.+?)[?!.]*',re.I)
HELP = re.compile(r'(?:(?:что (?:ты )?умеешь|что ты можешь|какие у тебя возможности)|'
                  r'(?:ты )?(?:теперь )?(?:можешь|умеешь) (?:отслеживать|следить за) (?:новости|новостями))\??',re.I)


def intent(text):
    if len(text)>512 or not text.isprintable():
        return None
    clean = ' '.join(text.split())
    if topic:=interests.watch_topic(clean):
        return 'track',topic
    if HELP.fullmatch(clean) or interests.ABILITY.match(clean):
        return 'help',''
    if match:=SOURCES.fullmatch(clean):
        kind='saved' if match['saved'] else 'refresh' if match['refresh'] else 'sources'
        return kind,interests.watch_topic('Отслеживай '+match['topic'])
    if match:=NEWS.fullmatch(clean):
        # Reuse the same whole-topic privacy filter and canonical names as proactive search.
        return ('filtered' if match[2] else 'news'),interests.watch_topic('Отслеживай '+match[1])


def describe(prefs,ready):
    state = ('Автопоиск включён.' if ready and prefs['endpoint'] else
             'Для автопоиска проверьте «Автономность» и «Наблюдение» в настройках.')
    return ('JARVIS умеет отслеживать темы в фоне и присылать сводки, даже когда чат закрыт. '+state+
            '\n«Следи за новостями про ИИ» — интерес для наблюдения. «Последние новости про ИИ» — разовая подборка.'
            '\n«Подбери источники по ИИ» — разные сайты с примерами публикаций, без подписки.'
            '\nДля активной темы: «Покажи источники по ИИ», «Обнови список источников по ИИ», «Новости по ИИ из моих источников».'
            '\nВ панели: задачи и планы, исследования, память, голос, проекты, расширения и Telegram. '
            'Команда /настрой в веб-чате поможет изменить настройки.')


def collection(db,topic,endpoint):
    now=int(time.time())
    for row in db.execute('''SELECT w.id,w.revision,w.rule,w.sources,w.running FROM watches w
                             JOIN focus_topics f ON f.watch=w.id JOIN initiatives i ON i.id=w.id
                             WHERE w.due IS NOT NULL AND i.until>?''',(now,)):
        rule=json.loads(row['rule'])
        if (rule.get('automatic') and rule['url']==endpoint and rule['query']==rule['topic']
                and interests.identity(rule['topic'])==interests.identity(topic)
                and focus.current(db,row['id'],rule['topic'],now)):
            return row


async def respond(request,jobs,core,config,*,claim=None):
    kind,topic=request
    db=jobs.db
    prefs=focus.get(db)
    policy=jobs.autonomy
    revision=policy.saved['revision']
    ready=policy.saved['mode']=='independent' and not policy.stale(config)
    if kind=='help':
        return describe(prefs,ready)
    if not topic:
        return 'Укажите одну публичную тему, например «Последние новости про ИИ». Для произвольного запроса откройте «Исследование».'
    def enabled():
        return db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone()
    if not prefs['history'] or not prefs['endpoint'] or not ready or not enabled():
        return 'Поиск не запущен. Проверьте разделы «Наблюдение» и «Автономность» в настройках JARVIS.'
    if kind=='track':
        if collection(db,topic,prefs['endpoint']):
            return f'Запрос записан: «{topic}». Автоматическое наблюдение по этой теме уже включено.'
        return (f'Запрос записан: «{topic}». JARVIS выбирает до трёх тем. '
                'Проверить, началось ли наблюдение, можно в разделе «Наблюдение».')
    watch=None
    if kind in ('saved','refresh','filtered'):
        watch=collection(db,topic,prefs['endpoint'])
        if not watch:
            return f'Нет активного автоматического наблюдения по теме «{topic}». Проверьте раздел «Наблюдение».'
        hosts=json.loads(watch['sources'] or '[]')
        if kind!='refresh' and not hosts:
            return f'Пока нет сохранённых источников по теме «{topic}». Сначала обновите список источников.'
        if kind=='saved':
            return f'«{topic}» · сайты последней подборки наблюдения:\n'+'\n'.join(hosts)
        if kind=='refresh' and watch['running']:
            return 'Идёт проверка темы. Повторите обновление позже.'
    def current():
        return (policy.saved['revision']==revision and policy.saved['mode']=='independent' and not policy.stale(config)
                and prefs==focus.get(db) and enabled() and (not watch or watch==collection(db,topic,prefs['endpoint'])))
    async def check_search():
        require(not policy.stale(await guarded('provider',{})),'stale_review')
        require(not (await guarded('ctl.inbox',{}))['paused'],'stale_review')
    async def guarded(op,data):
        require(current(),'stale_review')
        if watch and op=='panel.charge':
            await check_search()
        value=await core(op,data)
        require(current(),'stale_review')
        return value
    stale='Настройки поиска или наблюдение изменились. Результаты не показаны.'
    if (await core('ctl.inbox',{}))['paused']:
        return 'Поиск на паузе. Проверьте правила в панели.'
    if not current():
        return stale
    if claim:
        claim()  # A retry after a transport failure cannot repeat a charged request.
    try:
        hits=await research.search(guarded,{'endpoint':prefs['endpoint'],'query':topic,'class':'public'},
                                   recent=kind in ('news','filtered'),discover=True)
        if watch:
            await check_search()
        require(current(),'stale_review')
    except (ValueError,OSError,ClientError) as exc:
        if str(exc)=='tool_budget':
            return 'Лимит инструментов исчерпан. Проверьте его в разделе «Система».'
        if str(exc)=='stale_review':
            return stale
        return 'Не удалось получить новости. Проверьте поиск в разделе «Наблюдение».'
    if kind=='refresh':
        hosts=[focus.publisher(hit['url']) for hit in focus.diverse(focus.discover(topic,hits),unique=True)[:10]]
        if not hosts:
            return f'По теме «{topic}» сайтов не нашлось. Список не изменён.'
        with db:
            changed=db.execute('''UPDATE watches SET sources=? WHERE id=? AND revision=? AND sources IS ? AND running=0''',
                               (json.dumps(hosts),watch['id'],watch['revision'],watch['sources']))
            if not changed.rowcount:
                return 'Наблюдение изменилось. Повторите обновление.'
        return f'«{topic}» · обновил список источников наблюдения:\n'+'\n'.join(hosts)
    if kind=='filtered':
        # Reject mirrors before deduplicating titles so they cannot hide an allowed result.
        hits=[hit for hit in hits if focus.publisher(hit['url']) in hosts]
    items=[]
    candidates=focus.discover(topic,[hit for hit in hits if len(hit['url'])<=470])
    for hit in focus.diverse(candidates,unique=kind=='sources'):
        title,url=hit['title'],hit['url']
        items.append(f'• {title}\n{url}')
        if len(items)==5:
            break
    scope=' в сохранённых источниках' if kind=='filtered' else ''
    if not items:
        return f'По теме «{topic}»{scope} подходящих публикаций не нашлось.'
    if kind=='sources':
        return f'Сайты по теме «{topic}» · примеры публикаций из поиска. Содержание не проверено.\n\n'+'\n\n'.join(items)
    return f'«{topic}» · результаты поиска{scope} с фильтром за неделю. Даты и содержание не проверены.\n\n'+'\n\n'.join(items)