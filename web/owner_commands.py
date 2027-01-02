"""Owner-initiated local actions. Never interpret a chat answer as a module or permission."""
import asyncio
import json
import re
import secrets
import time
from urllib.parse import quote_plus

import basic_tools
import chat_news
import interests
import focus
import web_discovery as web
import mcp_remote
import research
import search_context
import price_watch
from extensions import require


NAME = r'[а-яёa-z][а-яёa-z0-9_-]{1,30}'
SETTINGS = re.compile(r'/(?:настрой|settings)\s+(.+)|'
                      r'((?:перенеси|настрой|измени|поставь|отключи|выключи|поменяй) .*(?:сводк|уведомлени|настройки JARVIS|настройки панели).*)',re.I)
MODULE = re.compile(r'/модуль ('+NAME+r'):\s*(.+)',re.I)
INSTRUCTION = ('Compose a reusable local text pipeline. Return only JSON {"steps":["id","id"]}. '
               'Use 2 to 4 distinct listed transformations in order. Each takes only the previous text. '
               'If a single action suffices, return that one id. If impossible return an empty array. '
               'No code, arguments, URLs, credentials or side effects.')
LOCAL = {
    'calc':r'(?:посчитай|вычисли|сколько\s+будет)\s*:?\s*([-+.,\d(][\d\s,.*+()/\-]*)\??',
    'units':r'(?:переведи|конвертируй)\s+([-+.,\d][\d.,]*\s*[°а-яёa-z]+\s+(?:в|to)\s+[°а-яёa-z]+)\??',
    'sort':r'отсортируй строки:\s*(.+)',
    'dedupe':r'убери дубли:\s*(.+)',
    'stats':r'статистика текста:\s*(.+)',
    'json':r'форматируй json:\s*(.+)',
}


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


def route(text,sessions,selection,*,follow=None,confirming=False,channel=0):
    """Classify only the owner's current text. Session rights stay with the transport."""
    key=' '.join(text.casefold().rstrip('?!., ').split())
    if follow is not None or confirming:
        if key in ('нет','не надо','не нужно','отмена','отмени','отмени поиск','стоп','передумал','спасибо'):
            return 'reply','Поиск отменён.'
    if key in ('покажи очередь','мои задания','что в очереди'):return 'queue',None
    if key in ('мои задачи','покажи задачи'):return 'tasks',None
    if key in ('покажи лимиты','сколько осталось токенов','остаток токенов'):return 'limits',None
    if match:=transform(text):return 'transform',match
    if price_watch.REQUEST.fullmatch(' '.join(text.rstrip('!. ').split())):return 'price_watch',None
    if request:=chat_news.intent(text):return 'news',request
    if query:=web.question(text):return 'search',query
    if follow is not None:
        if query:=web.city_reply(text,*follow):return 'city',query
        return 'reply','Не удалось определить город. Поиск не запускал. Напишите, например, «Погода в Казани».'
    if confirming and key in ('да','ок','хорошо','подтверждаю'):
        return 'retry',None
    if not confirming:
        return search_context.refine(sessions,selection,text,channel) or (None,None)
    return None,None


async def limits(core):
    usage=(await core('ctl.summary',{}))['usage']
    lines=[]
    for k,label in (('inference','Токены'),('tool','Инструменты')):
        used,cap=usage[k]['used'],usage[k]['limit']
        lines.append(f'{label}: учтено {used}'+(f', осталось {max(0,cap-used)} из {cap}' if cap is not None else ''))
    return '\n'.join(lines)


def local(text,db,tickets,session,*,chat,request=None,automatic=True):
    if m:=SETTINGS.fullmatch(text):return dict(ask=m[1] or m[2])
    if m:=MODULE.fullmatch(text):
        found=existing(db,m[1].casefold(),m[2].strip())
        return dict(reply=found) if found else dict(ask=text,module=True)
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

    if request:
        query,city,host=request
        if city=='':
            return dict(reply=web.preview(db,request)[0],clarify=tickets.issue(session,'guide.city',(chat,city_scope(request))))
        if city and (host=='wttr.in' or (not host and not focus.get(db)['endpoint'])):
            if web.FORECAST.search(query):return dict(reply='Для прогноза нужен поисковик с поддержкой веб-поиска.')
            return dict(reply=f'Открыть wttr.in для «{city}»? Сайт получит название города. Один вызов инструмента.',
                        lookup=tickets.issue(session,'guide.lookup',(chat,text,('weather',city,None))))
        reply,lookup=web.preview(db,request)
        if automatic and lookup and web.automatic(db,query):return dict(search=lookup)
        return dict(reply=reply,lookup=tickets.issue(session,'guide.lookup',(chat,text,lookup))) if lookup else dict(reply=reply)


async def forecast(city):
    url='https://wttr.in/'+quote_plus(city)
    async with mcp_remote._session(url,{'Accept':'text/plain'}) as (client,target):
        async with client.get(target,params={'format':'4','lang':'ru','m':''},allow_redirects=False) as response:
            mcp_remote._check(response)
            line=(await mcp_remote._read(response,1024)).decode().strip()
    require(len(line)<=240 and line.isprintable() and re.search(r'[-+]?\d{1,3}\s*[°⁰]C',line)
            and '<' not in line and '://' not in line,'remote_failed')
    return line+'\n'+url


def city_scope(request):
    day=web.FORECAST.search(request[0])
    return request[2],day[0].lower() if day else 'сейчас'


async def lookup(core,db,request,*,automatic=False):
    kind,query,prefs=request
    if kind=='search':return await web.answer(core,db,query,prefs,standing=automatic)
    return dict(reply=await current_weather(core,query))


def queue_lookup(jobs,sessions,selection,text,request,core,*,on_turn=None,automatic=False):
    require(selection.get('context') is False,'invalid_request')
    save=sessions.begin({'text':text,'class':'public','destination':{'model':'JARVIS'}},selection,
                        queued=True,telegram=on_turn is not None)
    key=secrets.token_urlsafe(18)
    # The durable row is not a network grant. Restart, expiry or logout must fail closed.
    deadline=time.monotonic()+70
    async def execute():
        def check():
            require(time.monotonic()<deadline,'agent_expired')
            if jobs.get(key)['phase']=='stopping':raise asyncio.CancelledError
            if automatic:
                require(web.automatic(jobs.db,request[1][0].partition(' site:')[0]),'stale_review')
        async def checked(op,args):
            check()
            if op=='panel.charge':
                with jobs.db:jobs.db.execute("UPDATE agent_jobs SET phase='tool' WHERE id=?",(key,))
            result=await core(op,args)
            check()
            return result
        check()
        async with asyncio.timeout(deadline-time.monotonic()):
            result=await lookup(checked,jobs.db,request,automatic=automatic)
        check()
        return result,request,int(on_turn is not None)
    task=dict(goal='Поиск в интернете',lookup=True,selected=[])
    meta=jobs.enqueue([(key,task,int(time.time()),[],None)],
                      chat=lambda:save('',0,[key],owner_only=True,on_turn=on_turn))
    jobs.lookups[key]=execute
    return dict(session=meta,ids=[key])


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
