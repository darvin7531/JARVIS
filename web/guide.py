"""Owner-only settings assistance. The model selects a proposal, never a gateway operation."""
import json
import time

import basic_tools
import owner_commands as commands
import chat_news
import price_watch
import search_context
import interests
import focus
import initiative
from extensions import require
from mcp_remote import _unique
from plans import prompt
from team import turn


PAGES = dict(models='Модели, подключение, уровни T1–T3, лимит ответа и учёт',
             autonomy='Автономность, помощники и перепланирование',watch='Наблюдение, интересы, поиск и сводки',
             security='Безопасность, пароль, 2FA и Telegram',system='Система, бюджеты и резервные копии',
             chat='Чат, история и подготовка контекста',memory='Память и заметки',skills='Навыки',
             research='Исследование источников',jobs='Очередь и разбор заданий',tasks='Задачи Core',
             plans='Планы',team='Команда',specialists='Специалисты',agent='Агент и проверка инструментов',
             project='Проект',extensions='Расширения и MCP',voice='Голос',devices='Устройства',
             automation='Автоматизация',home='Обзор и ресурсы сервера')
INSTRUCTION = ('Route one owner request in JARVIS. Return only JSON with exactly action and value. '
               'For an explicit change of digest hour use {"action":"digest","value":17} with integer 0..23 '
               'only for a whole hour in existing time zones. For an explicit request to stop Telegram alerts '
               'use {"action":"mute","value":"notices"} for watches OR value "tasks" for tasks. '
               'Otherwise use {"action":"open","value":"page id"} from pages. Never claim success.')


def schedules(db):
    return list(db.execute('SELECT w.id,w.revision,w.rule FROM watches w JOIN initiatives USING(id) ORDER BY w.id'))


def snapshot(jobs,telegram):
    return (jobs.autonomy.saved['revision'],focus.get(jobs.db)['revision'],telegram.settings['revision'],
            [(r['id'],r['revision']) for r in schedules(jobs.db)])


def reschedule(jobs,hour):
    db=jobs.db
    now=int(time.time())
    with db:
        prefs=focus.get(db)
        if prefs['digest']!=hour:
            focus.store(db,dict(prefs,digest=hour))
        for row in schedules(db):
            rule=json.loads(row['rule'])
            plan=rule['initiative']
            if plan['digest']!=hour:
                plan['digest']=hour
                db.execute('UPDATE watches SET revision=revision+1,rule=? WHERE id=?',(focus.encode(rule),row['id']))
                initiative.reschedule(db,row['id'],plan,now)
    jobs.wake.set()
    require(focus.get(db)['digest']==hour and all(json.loads(r['rule'])['initiative']['digest']==hour
            for r in schedules(db)),'stale_review')


async def handle(op,data,jobs,telegram,tickets,core,session):
    async def lookup(selection,text,request,*,automatic=False):
        if not selection:
            require(not jobs.active() and not jobs.watches.busy(),'busy')
            return await commands.lookup(core,jobs.db,request,automatic=automatic)
        return commands.queue_lookup(jobs,telegram.sessions,selection,text,request,core,automatic=automatic)
    if op=='guide.local':
        require(set(data)-{'clarify'}=={'text','session'} and type(data['text']) is str and type(data['session']) is dict,'invalid_request')
        text=data['text'].strip()
        follow=None
        if 'clarify' in data:
            require(type(data['clarify']) is str,'invalid_request')
            chat,follow=tickets.take(session,'guide.city',{'ticket':data['clarify']})
            require(chat==data['session'],'stale_review')
        selection=data['session']
        kind,value=commands.route(text,telegram.sessions,selection,follow=follow) if not text.startswith('/') else (None,None)
        if kind=='price_watch':
            require(selection.get('context') is False,'invalid_request')
            proposal=price_watch.review(jobs,telegram.sessions,selection,text,0)
            if not proposal:return dict(reply=price_watch.MISSING)
            return dict(reply=price_watch.preview(proposal[2]),
                        price_ticket=tickets.issue(session,'guide.apply',('price',proposal)))
        if kind=='comparison':
            meta=search_context.save_comparison(telegram.sessions,selection,text,value)
            return dict(reply=value,session=meta)
        if (kind and kind!='search') or text.startswith('/'):search_context.clear(jobs.db,selection)
        if kind=='reply':return dict(reply=value)
        if kind=='transform':return dict(reply=commands.run([value[0]],value[1]))
        if kind=='limits':return dict(reply=await commands.limits(core))
        local=commands.local(text,jobs.db,tickets,session,chat=data['session'],
                             request=value if kind in ('search','city') else None,automatic=kind!='city')
        if local and 'search' in local:
            return await lookup(selection,text,local['search'],automatic=True)
        if local:return local
        if kind=='queue':
            entries=jobs.rows()
            return dict(reply='\n'.join(f"{r['status']} · {r['goal'][:120]}" for r in entries[:12]) or 'В очереди нет заданий.')
        if kind=='tasks':
            tasks=await core('ctl.tasks',{})
            return dict(reply='\n'.join(f"{t['state']} · {t['title'] or t['id']}" for t in tasks) or 'Задач пока нет.')
        if kind!='news':return None
        require(not jobs.active(),'busy')
        request=value
        result=dict(reply=await chat_news.respond(request,jobs,core,await core('provider',{})))
        if request[0]=='help':
            result['reply']+='\n«Посчитай 2+3», «Переведи 2 км в м», «Мои задачи», «Покажи очередь», «Покажи лимиты», «Погода в Казани».\nЛокальные модули: /модули · /модуль имя: описание · /запусти имя: данные.'
        if request[0]=='track':
            require(type(data['session']) is dict and data['session'].get('context') is False,'invalid_request')
            save=telegram.sessions.begin({'text':data['text'],'class':'public','destination':{'model':'JARVIS'}},data['session'])
            result['session']=save(result['reply'],0,plain=False)
        return result
    if op in ('guide.lookup','guide.remove'):
        require(type(data.get('ticket')) is str,'invalid_request')
        value=tickets.take(session,op,data)
        if op=='guide.lookup':return await lookup(*value)
        with jobs.db:
            require(jobs.db.execute('DELETE FROM owner_modules WHERE name=? AND steps=?',value).rowcount==1,'stale_review')
        return dict(reply='Модуль удалён.')
    config=await core('provider',{})
    if op=='guide.apply':
        require(type(data.get('ticket')) is str and set(data)=={'ticket'},'invalid_request')
        require(not jobs.watches.busy(),'busy')
        review=tickets.take(session,op,data)
        if review[0]=='price':
            require(await core('panel.online',{}),'local_only')
            return price_watch.apply(jobs,telegram.sessions,review[1],config)
        if review[0]=='module':return commands.save(jobs.db,*review[1:])
        previous,expected,action,value,summary=review
        require(previous==snapshot(jobs,telegram) and expected==config and not jobs.autonomy.stale(config),'stale_review')
        if action=='digest':
            reschedule(jobs,value)
        else:
            telegram.change(**(dict(notices=False,notice_text=False,feedback=False) if value=='notices'
                               else dict(tasks=False,task_text=False)))
            require(not telegram.settings[value],'stale_review')
        return dict(reply='Сохранено. '+summary)
    require(op in ('guide.ask','guide.module') and set(data)=={'text','destination','public'} and data['public'] is True
            and type(data['text']) is str and 0<len(data['text'].strip())<=512,'invalid_request')
    request=data['text']
    if op=='guide.module':
        match=commands.MODULE.fullmatch(request)
        require(match and request.isprintable(),'invalid_request')
        name,request=match[1].casefold(),match[2].strip()
        require(request and not interests.PRIVATE.search(name),'invalid_request')
        existing=commands.existing(jobs.db,name,request)
        if existing:return dict(reply=existing)
        instruction=prompt(commands.INSTRUCTION,dict(actions=basic_tools.ACTIONS,request=request))
    else:
        instruction=prompt(INSTRUCTION,dict(pages=PAGES,request=request))
    require(not interests.PRIVATE.search(request),'invalid_request')
    require(config['configured'] and config['allow_public'] and not config['blocked'],'invalid_provider')
    before=snapshot(jobs,telegram)
    call=turn(config,'t2',min(config['max_output'],256),instruction)
    require(call['destination']==data['destination'],'provider_changed')
    reply,=await core('panel.batch',dict(calls=[call]))
    if 'error' in reply:
        raise ValueError(reply['error'])
    try:
        plan=json.loads(reply['text'],object_pairs_hook=_unique)
        if op=='guide.module':
            return dict(commands.proposal(jobs.db,name,plan,tickets,session),tokens=reply['tokens'],estimated=bool(reply.get('estimated')))
        require(type(plan) is dict and set(plan)=={'action','value'},'invalid_plan')
    except (ValueError,TypeError,KeyError,RecursionError):
        raise ValueError('invalid_plan') from None
    action,value=plan['action'],plan['value']
    result=dict(tokens=reply['tokens'],estimated=bool(reply.get('estimated')))
    if action=='open' and type(value) is str and value in PAGES:
        return dict(result,page=value,reply=PAGES[value]+'. Изменений нет.')
    require(before==snapshot(jobs,telegram) and not jobs.autonomy.stale(config),'stale_review')
    if action=='digest' and type(value) is int and 0<=value<24:
        summary=f'Час сводки: {value:02d}:00 для автоматических тем и всех наблюдений со сводками ({len(before[3])}), включая приостановленные. Часовые пояса сохраняются.'
    elif action=='mute' and value in ('notices','tasks') and telegram.settings[value]:
        summary=('Telegram: отключить уведомления о находках, их текст и реакции.' if value=='notices'
                 else 'Telegram: отключить уведомления о задачах и их результаты.')+' Ссылки на старые ответы для цитирования сбросятся.'
    else:
        raise ValueError('invalid_plan')
    ticket=tickets.issue(session,'guide.apply',(before,config,action,value,summary))
    return dict(result,ticket=ticket,reply=summary)
