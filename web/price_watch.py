"""One reviewed price drop on a fixed set of previously read public cards."""
import asyncio
import re
import time

import focus
import initiative
import price_comparison
import price_evidence
import research
import search_context
import web_discovery
from extensions import require


REQUEST=re.compile(r'(?:следи за|отслеживай) (?:(?:ценой|цену) *)?(?:(?:на )?(первым|вторым|первый|второй) вариант(?:ом)?)?'
                   r'\s*,? *(?:и )?(?:сообщи|уведоми|напиши)(?: мне)?,? (?:если|когда) (?:он |она |цена )?'
                   r'(?:подешевеет|снизится|упад[её]т) (?:хотя бы )?на ([1-9][0-9]?) *(?:%|процент(?:а|ов)?)',re.I)
CONFIRM='Подтверждаю наблюдение'
MISSING='Нужны свежие цены в этом чате. Проверьте варианты заново, затем укажите первый или второй и процент снижения.'


def rubles(total,count):
    return f'{total/count:.2f}'.replace('.',',')+' ₽'


def proposal(sessions,selection,text,channel):
    match=REQUEST.fullmatch(' '.join(text.rstrip('!. ').split()))
    if not match or not selection.get('id') or type(selection.get('revision')) is not int:return None
    chat=sessions.get(selection['id'],selection['revision'])
    db=sessions.db
    row=db.execute('SELECT * FROM search_context WHERE chat=? AND seq=? AND channel=?',
                   (chat['id'],chat['count'],channel)).fetchone()
    prefs=focus.get(db)
    if not row or row['expires']<=time.time() or (row['endpoint'],row['policy'])!=(prefs['endpoint'],prefs['revision']):return None
    query=row['query']
    if not web_discovery.safe_query(query) or price_evidence.DATE.search(query) or len(query)>96:return None
    samples=search_context.samples(row,chat,channel)
    if len(samples)!=2:return None
    choice=match[1]
    if not choice:
        last=db.execute('SELECT text,model FROM turns WHERE chat=? AND seq=?',(chat['id'],chat['count'])).fetchone()
        selected=price_comparison.REQUEST.fullmatch(last[0].strip(' ?!.'))
        if not selected or not selected[1] or last[1]!='JARVIS / web_search':return None
        choice=selected[1]
    item=samples[int(choice.casefold().startswith('втор'))]
    if len(item)!=6:return None  # Older comparisons have no verified card addresses.
    gb,total,count,_,_,cards=item
    if not 1<=len(cards)==count<=3:return None
    topic=search_context.CAPACITY.sub(f'{gb} ГБ',query)
    if len(topic)>96:return None
    drop=int(match[2])
    goal=f'Снижение на {drop}%: {rubles(total,count)} → не выше {rubles(total*(100-drop),100*count)}'
    plan=dict(focus.plan(prefs,goal),analysis=None)
    return dict(topic=topic,minutes=60,query='',terms=[],url=cards[0][0],initiative=plan,
                price=dict(cards=cards,total=total,drop=drop,channel=channel))


def preview(rule):
    cards=rule['price']['cards']
    metric='Цена карточки' if len(cards)==1 else f'Средняя цена по тем же {len(cards)} карточкам'
    reads='одно чтение' if len(cards)==1 else f'до {len(cards)} чтений'
    return (f"{rule['topic']} · {metric}\n{rule['initiative']['goal']}\n"
            f'Раз в час до 30 дней, {reads} за проверку, без модели. '
            'Сообщу один раз, с 07:00 до 22:00 по времени сводки. Без учёта доставки.\n'+
            '\n'.join(url for url,_ in cards))


def review(jobs,sessions,selection,text,channel):
    if jobs.autonomy.saved['mode']!='independent':return None
    rule=proposal(sessions,selection,text,channel)
    if not rule:return None
    return (selection,text,rule,jobs.autonomy.saved['revision'])


def apply(jobs,sessions,approved,config,on_turn=None):
    selection,text,rule,_=approved
    require(not jobs.autonomy.stale(config) and review(jobs,sessions,selection,text,int(on_turn is not None))==approved,'stale_review')
    db=jobs.db
    existing=db.execute("""SELECT due FROM watches WHERE json_extract(rule,'$.price') IS NOT NULL
                         AND json_extract(rule,'$.topic')=?""",(rule['topic'],)).fetchone()
    if existing:
        return dict(reply='Для этого варианта уже есть правило. Проверьте его в разделе «Наблюдение».')
    answer=f"Наблюдение включено: {rule['topic']}. {rule['initiative']['goal']}. Раз в час до 30 дней."
    save=sessions.begin({'text':text,'class':'public','destination':{'model':'JARVIS'}},selection,
                        owner_length=0,telegram=on_turn is not None)
    def commit(chat,seq):
        jobs.watches.insert(rule,int(time.time()),delay=3600)
        if on_turn:on_turn(chat,seq)
    meta=save(answer,0,owner_only=True,plain=False,on_turn=commit)
    jobs.wake.set()
    return dict(reply=answer,session=meta)


def pause_telegram(db):
    for key, in db.execute("SELECT id FROM watches WHERE json_extract(rule,'$.price.channel')=1 AND due IS NOT NULL").fetchall():
        initiative.stop(db,key)
        db.execute('UPDATE watches SET revision=revision+1,running=0,due=NULL WHERE id=?',(key,))


async def check(core,db,key,rule):
    price=rule['price'];cards=price['cards'];total=0
    for url,signature in cards:
        require(research.address(url)==url,'invalid_source')
        await research.charge(core)
        async with asyncio.timeout(10):
            actual,mime,raw=await research.document(url,2*1024*1024)
        require(actual==url,'invalid_source')
        offer=price_evidence.offer(rule['topic'],raw,mime)
        require(offer and offer[1]==signature,'verify_failed')
        total+=offer[0]
    require(not (await core('ctl.inbox',{}))['paused'],'watch_paused')
    now=int(time.time())
    with db:
        db.execute('UPDATE watches SET checked=?,running=0,error=NULL WHERE id=? AND revision=?',(now,*key))
        if total*100>price['total']*(100-price['drop']):return
        count=len(cards)
        metric='Цена' if count==1 else f'Средняя цена по {count} карточкам'
        stamp=time.strftime('%d.%m %H:%M',time.gmtime(now+rule['initiative']['offset']*60))
        message=(f"{rule['topic']}. {metric}: {rubles(price['total'],count)} → {rubles(total,count)}. "
                 f"Снижение не менее {price['drop']}%. Без доставки. Проверено {stamp}.")
        initiative.record(db,key[0],rule,dict(level='urgent',updates=[dict(text=message,url=rule['url'])]),now)
        # Stop reading while the existing outbox waits for quiet hours to end.
        db.execute('UPDATE watches SET due=(SELECT until FROM initiatives WHERE id=?) WHERE id=?',(key[0],key[0]))
