"""One short-lived public query per saved conversation. Never parse page text as a command."""
import json
import re
import time


def init(db):
    db.execute("""CREATE TABLE IF NOT EXISTS search_context(
        chat TEXT PRIMARY KEY, seq INTEGER NOT NULL, channel INTEGER NOT NULL,
        query TEXT NOT NULL, host TEXT NOT NULL, endpoint TEXT NOT NULL,
        policy INTEGER NOT NULL, expires REAL NOT NULL,
        FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE)""")


def record(db,chat,seq,query,host,policy,channel=0):
    db.execute('INSERT OR REPLACE INTO search_context VALUES(?,?,?,?,?,?,?,?)',
               (chat,seq,channel,query.partition(' site:')[0],host,policy['endpoint'],policy['revision'],time.time()+900))


def agent(db,chat,seq,event,channel=0):
    if event and event['name']=='web_search' and event['auto'] and event.get('plan'):
        record(db,chat,seq,json.loads(event['arguments'])['query'],'',event['plan'],channel)


def clear(db,selection):
    if type(selection.get('id')) is str and type(selection.get('revision')) is int:
        with db:
            db.execute('DELETE FROM search_context WHERE chat IN (SELECT id FROM chats WHERE id=? AND revision=?)',
                       (selection['id'],selection['revision']))


CAPACITY=re.compile(r'\b[1-9]\d{0,2}\s*(?:ГБ|GB)\b',re.I)
CHANGE=re.compile(r'а (?:если )?([1-9]\d{0,2})(?: *(?:гб|gb|гиг(?:а|ов)?))?',re.I)
DAY=re.compile(r'(?:а )?(?:на )?(завтра|послезавтра|сейчас)',re.I)
PLACE=re.compile(r'а (?:в|во) (.+)',re.I)


def constrained(goal,args):
    """Never recover constraints from prior turns, attached context or a worker prompt."""
    import web_discovery as web
    if not (type(args) is dict and set(args)=={'query'} and web.safe_query(args['query']) and web.safe_query(goal)):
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
    return dict(query=query)


def refine(sessions,selection,text,channel=0):
    clean=' '.join(text.rstrip('?!. ').split())
    size,day,place=CHANGE.fullmatch(clean),DAY.fullmatch(clean),PLACE.fullmatch(clean)
    if not (size or day or place) or not selection.get('id'):return None
    if type(selection.get('revision')) is not int:raise ValueError('invalid_request')
    chat=sessions.get(selection['id'],selection['revision'])
    row=sessions.db.execute('SELECT * FROM search_context WHERE chat=? AND seq=? AND channel=? AND expires>?',
                            (chat['id'],chat['count'],channel,time.time())).fetchone()
    if not row:return None
    import web_discovery as web
    prefs=web.focus.get(sessions.db)
    if (row['endpoint'],row['policy'])!=(prefs['endpoint'],prefs['revision']):
        return 'reply','Настройки поиска изменились. Задайте вопрос полностью.'
    query,host=row['query'],row['host']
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
