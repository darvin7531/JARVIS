"""Local owner requests. Never use a model, quoted message or page to build a query."""
import re

from aiohttp import ClientError

import focus
import interests
import research
from extensions import require


NEWS = re.compile(r'(?:ну )?(?:(?:давай|собери|покажи|найди|расскажи|какие|можешь собрать) (?:мне )?)?'
                  r'(?:(?:последние|свежие|новые) )?новости (?:по поводу|про|о|об|по) (.+?)'
                  r'(?: можешь (?:мне )?собрать| за неделю| за последнюю неделю)?[?!.]*',re.I)
SOURCES = re.compile(r'(?:(?:найди|подбери|покажи|поищи|собери) (?:мне )?)?источники (?:по теме|по|про|для|о|об) (.+?)[?!.]*',re.I)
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
        return 'sources',interests.watch_topic('Отслеживай '+match[1])
    if match:=NEWS.fullmatch(clean):
        # Reuse the same whole-topic privacy filter and canonical names as proactive search.
        return 'news',interests.watch_topic('Отслеживай '+match[1])


def describe(prefs,ready):
    state = ('Автопоиск включён.' if ready and prefs['endpoint'] else
             'Для автопоиска проверьте «Автономность» и «Наблюдение» в настройках.')
    return ('JARVIS умеет отслеживать темы в фоне и присылать сводки, даже когда чат закрыт. '+state+
            '\n«Следи за новостями про ИИ» — интерес для наблюдения. «Последние новости про ИИ» — разовая подборка.'
            '\n«Подбери источники по ИИ» — разные сайты с примерами публикаций, без подписки.'
            '\nВ панели: задачи и планы, исследования, память, голос, проекты, расширения и Telegram. '
            'Команда /настрой в веб-чате поможет изменить настройки.')


async def respond(request,jobs,core,config,*,claim=None):
    kind,topic=request
    prefs=focus.get(jobs.db)
    policy=jobs.autonomy
    ready=policy.saved['mode']=='independent' and not policy.stale(config)
    if kind=='help':
        return describe(prefs,ready)
    if not topic:
        return 'Укажите одну публичную тему, например «Последние новости про ИИ». Для произвольного запроса откройте «Исследование».'
    if not prefs['history'] or not prefs['endpoint'] or not ready or not jobs.db.execute(
            'SELECT 1 FROM interest_profile WHERE enabled').fetchone():
        return 'Поиск не запущен. Проверьте разделы «Наблюдение» и «Автономность» в настройках JARVIS.'
    if kind=='track':
        return (f'Запрос на наблюдение: «{topic}». Учитываю его при выборе до трёх активных тем. '
                'Первые результаты служат для сравнения, в сводку попадут новые находки. '
                'Остановленные и исключённые темы проверьте в разделе «Наблюдение».')
    async def guarded(op,data):
        require(prefs==focus.get(jobs.db) and not policy.stale(config),'stale_review')
        value=await core(op,data)
        require(prefs==focus.get(jobs.db) and not policy.stale(config),'stale_review')
        return value
    if (await guarded('ctl.inbox',{}))['paused']:
        return 'Поиск на паузе. Проверьте правила в панели.'
    if claim:
        claim()  # A retry after a transport failure cannot repeat a charged request.
    try:
        hits=await research.search(guarded,{'endpoint':prefs['endpoint'],'query':topic,'class':'public'},
                                   recent=kind=='news',discover=True)
    except (ValueError,OSError,ClientError) as exc:
        if str(exc)=='tool_budget':
            return 'Лимит инструментов исчерпан. Проверьте его в разделе «Система».'
        return 'Не удалось получить новости. Проверьте поиск в разделе «Наблюдение».'
    if prefs!=focus.get(jobs.db) or policy.stale(config):
        return 'Настройки поиска изменились. Результаты не показаны.'
    items=[]
    candidates=focus.discover(topic,[hit for hit in hits if len(hit['url'])<=470])
    for hit in focus.diverse(candidates,unique=kind=='sources'):
        title,url=hit['title'],hit['url']
        items.append(f'• {title}\n{url}')
        if len(items)==5:
            break
    if not items:
        return f'По теме «{topic}» подходящих публикаций не нашлось.'
    if kind=='sources':
        return f'Сайты по теме «{topic}» · примеры публикаций из поиска. Содержание не проверено.\n\n'+'\n\n'.join(items)
    return f'«{topic}» · результаты поиска с фильтром за неделю. Даты и содержание не проверены.\n\n'+'\n\n'.join(items)