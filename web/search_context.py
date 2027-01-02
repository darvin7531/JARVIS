"""One short-lived public query per saved conversation. Never parse page text as a command."""
import json
import re
import time

import price_comparison
import result_facts


def init(db):
    db.execute("""CREATE TABLE IF NOT EXISTS search_context(
        chat TEXT PRIMARY KEY, seq INTEGER NOT NULL, channel INTEGER NOT NULL,
        query TEXT NOT NULL, host TEXT NOT NULL, endpoint TEXT NOT NULL,
        policy INTEGER NOT NULL, expires REAL NOT NULL,
        FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE)""")
    columns={r[1] for r in db.execute('PRAGMA table_info(search_context)')}
    if 'samples' not in columns:db.execute('ALTER TABLE search_context ADD COLUMN samples TEXT')
    if 'facts' not in columns:db.execute('ALTER TABLE search_context ADD COLUMN facts TEXT')


def record(db,chat,seq,query,host,policy,channel=0,prices=None,fact=None):
    query=query.partition(' site:')[0]
    now=time.time()
    samples=[];facts=[]
    sizes=CAPACITY.findall(query)
    if fact or (prices and len(sizes)==1):
        origin=(chat,seq-1)
        if channel and seq==1:
            origin=db.execute('SELECT previous,count FROM chat_parts JOIN chats ON id=previous WHERE chat=?',
                              (chat,)).fetchone() or origin
        previous=db.execute('SELECT query,samples,facts FROM search_context WHERE chat=? AND seq=? AND channel=? '
                            'AND host=? AND endpoint=? AND policy=? AND expires>?',
                            (*origin,channel,host,policy['endpoint'],policy['revision'],now)).fetchone()
    if fact:
        old=json.loads(previous['facts']) if previous and previous['facts'] else []
        fresh=[item for item in old if item['expires']>now and item['chat'] in (chat,origin[0])]
        facts=result_facts.add(fresh,dict(fact,query=query,chat=chat,expires=now+900))
    if prices and len(sizes)==1:
        gb=int(re.match(r'\d+',sizes[0])[0])
        if previous and previous['samples'] and CAPACITY.sub('#',previous['query'].casefold())==CAPACITY.sub('#',query.casefold()):
            last=json.loads(previous['samples'])[-1]
            if origin[0]!=chat and type(last[3]) is int:last[3]=[origin[0],last[3]]
            if last[0]!=gb and last[4]>now:samples.append(last)
        samples.append([gb,*prices[:2],seq,now+900,*prices[2:]])
    db.execute('INSERT OR REPLACE INTO search_context(chat,seq,channel,query,host,endpoint,policy,expires,samples,facts) '
               'VALUES(?,?,?,?,?,?,?,?,?,?)',(chat,seq,channel,query,host,policy['endpoint'],policy['revision'],
                                          now+900,json.dumps(samples) if samples else None,json.dumps(facts) if facts else None))


def with_sources(answer,events):
    # Resolve links locally after synthesis; a source URL isn't part of the reviewed excerpt.
    links=[f"[{i}] {e['source']}" for i,e in enumerate(events,1)
           if e.get('source') and 'shared' in e and f'[{i}]' in answer]
    return answer+'\n\nИсточники:\n'+'\n'.join(links) if links else answer


def agent(db,chat,seq,event,channel=0):
    if event and event['name']=='web_search' and event['auto'] and event.get('plan') and not event.get('check'):
        record(db,chat,seq,json.loads(event['arguments'])['query'],'',event['plan'],channel,event.get('prices'),event.get('fact'))


def save_comparison(sessions,selection,text,answer,on_turn=None):
    save=sessions.begin({'text':text,'class':'public','destination':{'model':'JARVIS'}},selection,
                        telegram=on_turn is not None)
    def move(chat,seq):
        # Reading the comparison moves the cursor but never renews either sample.
        if chat==selection['id']:
            sessions.db.execute('UPDATE search_context SET seq=? WHERE chat=? AND seq=?',(seq,chat,seq-1))
        else:
            old=selection['id']
            row=sessions.db.execute('SELECT samples FROM search_context WHERE chat=? AND channel=1',(old,)).fetchone()
            samples=json.loads(row[0] or '[]')
            for item in samples:
                if type(item[3]) is int:item[3]=[old,item[3]]
            sessions.db.execute('UPDATE search_context SET chat=?,seq=?,samples=? WHERE chat=?',
                                (chat,seq,json.dumps(samples) if samples else None,old))
        if on_turn:on_turn(chat,seq)
    return save(answer,0,owner_only=True,plain=False,on_turn=move)


def clear(db,selection,channel=0):
    if type(selection.get('id')) is str and type(selection.get('revision')) is int:
        with db:
            db.execute('DELETE FROM search_context WHERE channel=? AND chat IN (SELECT id FROM chats WHERE id=? AND revision=?)',
                       (channel,selection['id'],selection['revision']))


CAPACITY=re.compile(r'\b[1-9]\d{0,2}\s*(?:ГБ|GB)\b',re.I)
CHANGE=re.compile(r'а (?:если )?([1-9]\d{0,2})(?: *(?:гб|gb|гиг(?:а|ов)?))?',re.I)
DAY=re.compile(r'(?:а )?(?:на )?(завтра|послезавтра|сейчас)',re.I)
PLACE=re.compile(r'а (?:в|во) (.+)',re.I)


def constrained(goal,args):
    """Never recover constraints from prior turns, attached context or a worker prompt."""
    import web_discovery as web
    if not (type(args) is dict and set(args) in ({'query'},{'query','check'}) and web.safe_query(args['query']) and web.safe_query(goal)):
        return args  # The normal proposal validator must still reject invalid input.
    query=args['query']
    for field in (CAPACITY,web.DATE):
        wanted=field.findall(goal)
        if not wanted:continue
        proposed=field.findall(query)
        if not proposed:
            if len(wanted)!=1 or (field is CAPACITY and web.price_evidence.AMBIGUOUS.search(goal)):return None
            query+=' '+wanted[0]
        else:
            def key(value):return value.casefold().replace(' ','').replace('гб','gb')
            if sorted(map(key,wanted))!=sorted(map(key,proposed)):return None
    if not web.safe_query(query):return None
    return dict(args,query=query)


def samples(row,chat,channel):
    return [item for item in json.loads(row['samples'] or '[]') if item[4]>time.time()
            and (type(item[3]) is int or (channel and item[3][0]==chat.get('previous')))]


def refine(sessions,selection,text,channel=0):
    clean=' '.join(text.rstrip('?!. ').split())
    size,day,place=CHANGE.fullmatch(clean),DAY.fullmatch(clean),PLACE.fullmatch(clean)
    compare=price_comparison.REQUEST.fullmatch(clean)
    operation=result_facts.REQUEST.fullmatch(clean)
    if not (size or day or place or compare or operation) or not selection.get('id'):return None
    if type(selection.get('revision')) is not int:raise ValueError('invalid_request')
    chat=sessions.get(selection['id'],selection['revision'])
    row=sessions.db.execute('SELECT * FROM search_context WHERE chat=? AND seq=? AND channel=?',
                            (chat['id'],chat['count'],channel)).fetchone()
    if not row:return None
    if row['expires']<=time.time():
        return ('reply','Данные устарели. Уточните варианты для нового поиска.') if compare or operation else None
    import web_discovery as web
    prefs=web.focus.get(sessions.db)
    if (row['endpoint'],row['policy'])!=(prefs['endpoint'],prefs['revision']):
        return 'reply','Настройки поиска изменились. Задайте вопрос полностью.'
    query,host=row['query'],row['host']
    if operation and (row['facts'] or web.WEATHER.match(query)):
        facts=[f for f in json.loads(row['facts'] or '[]') if f['expires']>time.time()
               and f['chat'] in (chat['id'],chat.get('previous'))]
        return result_facts.resolve(facts,operation,host)
    if compare:
        if not web.price_evidence.requested(query):return None
        return 'comparison',price_comparison.compare(samples(row,chat,channel),compare)
    if (size and web.price_evidence.requested(query) and len(CAPACITY.findall(query))==1
            and not web.price_evidence.AMBIGUOUS.search(query)):
        updated=CAPACITY.sub(size[1]+' ГБ',query)
        if web.safe_query(updated):return 'search',(updated,None,host)
    if web.WEATHER.match(query) and not size and not web.SOURCE.search(query):
        when=web.FORECAST.search(query)
        subject=web.question(query)
        if subject and subject[1]:
            city=subject[1]
            period=day[1].lower() if day else when[0].lower() if when else 'сейчас'
            if place:
                if place[1].casefold() in ('другом городе','другом месте'):
                    return 'search',('погода '+period,'',host)
                candidate=web.city_reply(place[1],host)
                if not candidate:return 'reply','Уточните название города.'
                city=candidate[1]
                if not city[0].isupper():return 'city',web.weather_query(city,host,period)
            return 'search',web.weather_query(city,host,period)
    if size or day:return 'reply','Уточните, что именно нужно проверить.'
    return None
