"""Owner-initiated local actions. Never interpret a chat answer as a module or permission."""
import json
import re
from urllib.parse import quote_plus

import basic_tools
import interests
import focus
import mcp_remote
import research
from extensions import require


NAME = r'[а-яёa-z][а-яёa-z0-9_-]{1,30}'
MODULE = re.compile(r'/модуль ('+NAME+r'):\s*(.+)',re.I)
INSTRUCTION = ('Compose a reusable local text pipeline. Return only JSON {"steps":["id","id"]}. '
               'Use 2 to 4 distinct listed transformations in order. Each takes only the previous text. '
               'If a single action suffices, return that one id. If impossible return an empty array. '
               'No code, arguments, URLs, credentials or side effects.')
LOCAL = {
    'calc':r'(?:посчитай|вычисли|сколько будет)\s*:?\s*([-+.,\d(][\d\s,.*+()/\-]*)\??',
    'units':r'(?:переведи|конвертируй)\s+([-+.,\d][\d.,]*\s*[°а-яёa-z]+\s+(?:в|to)\s+[°а-яёa-z]+)\??',
    'sort':r'отсортируй строки:\s*(.+)',
    'dedupe':r'убери дубли:\s*(.+)',
    'stats':r'статистика текста:\s*(.+)',
    'json':r'форматируй json:\s*(.+)',
}
WEATHER = re.compile(r'(?:(?:покажи|скажи|узнай|проверь|какая) (?:мне )?)?(?:сейчас )?погод[ау]'
                     r'(?: сейчас| сегодня)?(?: (?:в |во )?(.+?))?(?: сейчас| сегодня)?[?!.]*',re.I)


def transform(text):
    for key,pattern in LOCAL.items():
        if m:=re.fullmatch(pattern,text,re.I|re.S):
            return key,m[1]


def run(steps,text):
    try:
        for step in steps:
            text=basic_tools.run(step,text)
        return text
    except ValueError:
        return 'Не удалось обработать ввод. Проверьте формат и размер данных.'


def modules(db):
    return dict(db.execute('SELECT name,steps FROM owner_modules ORDER BY name'))


def weather(text):
    explicit=text.casefold().endswith(' через wttr.in')
    m=WEATHER.fullmatch(text[:-len(' через wttr.in')] if explicit else text)
    if not m:return None
    city=m[1] or ''
    if (not re.fullmatch(r'[а-яёa-z]{2,30}(?:[ -][а-яёa-z]{1,25}){0,3}',city,re.I)
            or interests.PRIVATE.search(city) or interests.LOCAL.search(city)
            or re.search(r'завтра|недел|послезавтра|выходн|сегодня|сейчас|здесь|улице|у меня',city,re.I)):
        city=''
    return city,explicit


def local(text,db,tickets,session):
    if match:=transform(text):
        return dict(reply=run([match[0]],match[1]))
    if m:=MODULE.fullmatch(text):
        found=existing(db,m[1].casefold(),m[2].strip())
        return dict(reply=found) if found else None
    if text.casefold()=='/модули':
        rows=[f'{name}: '+ ' → '.join(json.loads(steps)) for name,steps in modules(db).items()]
        return dict(reply='\n'.join(rows) or 'Сохранённых модулей нет.')
    if m:=re.fullmatch(r'/запусти ('+NAME+r'):\s*(.+)',text,re.I|re.S):
        steps=modules(db).get(m[1].casefold())
        return dict(reply=run(json.loads(steps),m[2]) if steps else 'Модуль не найден. Список: /модули')
    if m:=re.fullmatch(r'/удали модуль ('+NAME+')',text,re.I):
        name=m[1].casefold()
        rows=modules(db)
        if name not in rows:return dict(reply='Модуль не найден.')
        return dict(reply=f'Удалить модуль «{name}»?',ticket=tickets.issue(session,'guide.remove',(name,rows[name])))
    if text.casefold().startswith(('/модул','/запусти','/удали модуль')):
        return dict(reply='Команды: /модули · /запусти имя: данные · /модуль имя: описание · /удали модуль имя')

    if request:=weather(text):
        city,_=request
        if not city:return dict(reply='Для текущей погоды укажите город, например «Погода в Казани».')
        return dict(reply=f'Открыть wttr.in для «{city}»? Сайт получит название города. Один вызов инструмента.',
                    lookup=tickets.issue(session,'guide.lookup',('weather',city,None)))
    if m:=re.fullmatch(r'(?:найди|поищи) в интернете(?:[: ]+(.+))?',text,re.I|re.S):
        query=(m[1] or '').strip()
        if (not query.isprintable() or not 1<=len(query.encode())<=512 or interests.PRIVATE.search(query)
                or interests.LOCAL.search(query)):
            return dict(reply='Укажите короткий публичный запрос без личных данных.')
        prefs=focus.get(db)
        if not prefs['endpoint']:return dict(reply='Укажите поисковик в разделе «Наблюдение».')
        return dict(reply=f"Отправить «{query}» на {prefs['endpoint']}? Один вызов инструмента, без истории и модели.",
                    lookup=tickets.issue(session,'guide.lookup',('search',query,prefs)))


async def forecast(city):
    url='https://wttr.in/'+quote_plus(city)
    async with mcp_remote._session(url,{'Accept':'text/plain'}) as (client,target):
        async with client.get(target,params={'format':'4','lang':'ru','m':''},allow_redirects=False) as response:
            mcp_remote._check(response)
            line=(await mcp_remote._read(response,1024)).decode().strip()
    require(len(line)<=240 and line.isprintable() and re.search(r'[-+]?\d{1,3}\s*[°⁰]C',line)
            and '<' not in line and '://' not in line,'remote_failed')
    return line+'\n'+url


async def lookup(core,db,kind,query,prefs):
    if kind=='search':
        def current():require(focus.get(db)==prefs,'stale_review')
        async def guarded(op,args):
            current()
            result=await core(op,args)
            current()
            return result
        require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
        hits=await research.search(guarded,{'endpoint':prefs['endpoint'],'query':query,'class':'public'},discover=True)
        current()
        links=[h['title']+'\n'+h['url'] for h in focus.diverse(hits)[:5]]
        return dict(reply='Результаты поиска · страницы не проверены.\n\n'+'\n\n'.join(links) if links
                    else 'По этому запросу ничего не нашлось.')
    return dict(reply=await current_weather(core,query))


async def current_weather(core,city):
    require(not (await core('ctl.inbox',{}))['paused'],'watch_paused')
    await research.charge(core)
    try:
        answer=await forecast(city)
    except (ValueError,OSError):
        return 'Не удалось получить текущую погоду с wttr.in. Попробуйте позже.'
    require(await core('panel.online',{}),'local_only')
    return answer


def existing(db,name,goal):
    if name in modules(db):return f'Модуль «{name}» уже есть. /запусти {name}: данные'
    if name in basic_tools.ACTIONS:return 'Встроенное действие: '+basic_tools.ACTIONS[name]
    if re.search(r'погод|прогноз|новост|источник|интернет|найди|поищи|посмотри|узнай|сайт|курс валют|сейчас|weather|search|online',goal,re.I):
        return 'Это запрос информации. Используйте поиск, «Исследование» или «Погода в Казани». Модуль не нужен.'
    if match:=transform(goal):return 'Уже умею: '+basic_tools.ACTIONS[match[0]]


def proposal(db,name,plan,tickets,session):
    require(type(plan) is dict and set(plan)=={'steps'},'invalid_plan')
    steps=plan['steps']
    require(type(steps) is list and len(steps)<=4 and all(type(s) is str and s in basic_tools.ACTIONS for s in steps)
            and len(steps)==len(set(steps)),'invalid_plan')
    if not steps:return dict(reply='Нет подходящих локальных операций. Модуль не создан.')
    if len(steps)==1:return dict(reply='Уже умею: '+basic_tools.ACTIONS[steps[0]])
    encoded=json.dumps(steps)
    for saved,value in modules(db).items():
        if value==encoded:return dict(reply=f'Уже есть: /запусти {saved}: данные')
    summary='\n'.join(f'{i}. {basic_tools.ACTIONS[s]}' for i,s in enumerate(steps,1))
    return dict(reply=f'Модуль «{name}» · только локально, без сети.\n{summary}\nЗапуск: /запусти {name}: данные',
                ticket=tickets.issue(session,'guide.apply',('module',name,encoded)))


def save(db,name,encoded):
    with db:
        rows=modules(db)
        require(name not in rows and encoded not in rows.values() and len(rows)<32,'stale_review')
        db.execute('INSERT INTO owner_modules VALUES(?,?)',(name,encoded))
        require(modules(db).get(name)==encoded,'stale_review')
    return dict(reply=f'Сохранено. /запусти {name}: данные')
