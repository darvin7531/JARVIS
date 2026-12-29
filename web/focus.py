"""Turn private interest evidence into bounded, revocable public search watches."""
import json
import re
import secrets
from urllib.parse import urlsplit

import initiative
import interests
import research
from extensions import require

DEFAULT = dict(revision=0,history=False,endpoint='',offset=0,digest=9,analysis=None)


def setup(db):
    db.executescript("""
        CREATE TABLE IF NOT EXISTS focus_policy(id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS focus_topics(
            interest TEXT PRIMARY KEY, watch TEXT UNIQUE REFERENCES watches(id) ON DELETE SET NULL,
            seen TEXT NOT NULL DEFAULT '[]');
        CREATE TRIGGER IF NOT EXISTS forget_focus_headlines AFTER UPDATE OF watch ON focus_topics
        WHEN NEW.watch IS NULL BEGIN UPDATE focus_topics SET seen='[]' WHERE interest=NEW.interest; END;
    """)


def get(db):
    row = db.execute('SELECT settings FROM focus_policy').fetchone()
    return json.loads(row[0]) if row else DEFAULT.copy()


def store(db,prefs):
    prefs['revision'] += 1
    db.execute('INSERT OR REPLACE INTO focus_policy VALUES (1,?)',(json.dumps(prefs),))
    return prefs


def clear(db,forget=False):
    # Deletion sets watch=NULL. Retain tombstones for owner-stopped topics only.
    if not forget:
        db.execute('DELETE FROM watches WHERE due IS NULL AND id IN (SELECT watch FROM focus_topics)')
    keys = [r[0] for r in db.execute('SELECT watch FROM focus_topics WHERE watch IS NOT NULL')]
    db.execute('DELETE FROM focus_topics WHERE watch IS NOT NULL OR ?', (forget,))
    db.executemany('DELETE FROM watches WHERE id=?',((key,) for key in keys))


def revoke(db,forget=False):
    prefs = get(db)
    if prefs['endpoint'] or forget:
        clear(db,forget)
        if prefs['history'] or prefs['endpoint']:
            store(db,dict(prefs,history=False if forget else prefs['history'],endpoint='',analysis=None))


def plan(prefs,topic):
    return dict(goal=topic,days=30,verify='',priority='normal',digest=prefs['digest'],
                offset=prefs['offset'],analysis=prefs['analysis'])


def save(db,data,policy):
    old = get(db)
    require(set(data)==set(DEFAULT)|{'policy','public'} and type(data['history']) is bool
            and type(data['endpoint']) is str and data['public'] is bool(data['endpoint'])
            and type(data['digest']) is int and 0<=data['digest']<24
            and type(data['offset']) is int and -720<=data['offset']<=840,'invalid_request')
    require(type(data['revision']) is int and data['revision']==old['revision']
            and type(data['policy']) is int and data['policy']==policy['revision'],'stale_review')
    prefs = {k:data[k] for k in DEFAULT}
    endpoint = prefs['endpoint']
    if endpoint:
        require(prefs['history'] and research.address(endpoint)==endpoint
                and urlsplit(endpoint).path.endswith('/search'),'invalid_source')
        initiative.validate(plan(prefs,'Тема'),endpoint,policy)
    else:
        require(prefs['analysis'] is None,'invalid_request')
    if old==prefs:
        return old
    with db:
        store(db,prefs)  # Include local history consent in the same transaction.
        # Do not let an old snapshot, pending message or assessment cross destinations.
        if not prefs['history'] or endpoint!=old['endpoint'] or prefs['analysis']!=old['analysis']:
            clear(db,not prefs['history'])
        if prefs['history']!=old['history']:
            if prefs['history']:
                profile = interests.handle(db,'watch.interests',{})
                if not profile['enabled']:
                    interests.handle(db,'watch.learn',dict(enabled=True,revision=profile['revision']))
            interests.history(db,prefs['history'])
        if endpoint:
            for row in tracked(db):
                if not row['watch']:
                    continue
                rule = json.loads(row['rule'])
                rule['initiative']=plan(prefs,rule['topic'])
                db.execute('UPDATE watches SET revision=revision+1,rule=?,running=0 WHERE id=?',
                           (encode(rule),row['watch']))
                initiative.stop(db,row['watch'])
        return prefs


def encode(rule):
    return json.dumps(rule,ensure_ascii=False,sort_keys=True)


def tracked(db):
    return db.execute("""SELECT f.interest,f.watch,w.rule,w.due,i.feedback,i.until FROM focus_topics f
                       LEFT JOIN watches w ON f.watch=w.id LEFT JOIN initiatives i ON i.id=w.id""").fetchall()


def eligible(db,now):
    return {i['id']:i for i in interests.ranked(db,now)}


def current(db,key,topic,now):
    row = db.execute('SELECT interest FROM focus_topics WHERE watch=?',(key,)).fetchone()
    return bool(row and eligible(db,now).get(row[0],{}).get('topic')==topic)


def reconcile(db,prefs,now):
    """Keep the best three live topics. A manual stop must survive the next idle tick."""
    topics = eligible(db,now)
    rows = tracked(db)
    paused = set()
    active = {}
    for row in rows:
        identity = row['interest']
        item = topics.get(identity)
        key = row['watch']
        if not item or (key and item['topic']!=json.loads(row['rule'])['topic']):
            db.execute('DELETE FROM watches WHERE id=?',(key,))
            db.execute('DELETE FROM focus_topics WHERE interest=?',(identity,))
        elif key is None or row['due'] is None or row['until']<=now:
            paused.add(identity)
        else:
            active[identity] = key
            if row['feedback']=='less':
                item['score'] -= 40
            elif row['feedback']=='more':
                item['score'] += 40
    manual = [json.loads(row[0]) for row in db.execute(
        'SELECT rule FROM watches WHERE id NOT IN (SELECT watch FROM focus_topics WHERE watch IS NOT NULL)')]
    reserved = {value.casefold() for rule in manual for value in (rule['topic'],rule['query'])}
    slots = max(0,min(3,24-len(manual)-sum(bool(r['watch']) and r['interest'] in paused for r in rows)))
    ordered = sorted(topics.values(),key=lambda i:(i['score'],i['updated'],i['id'] in active),reverse=True)
    choices = [i for i in ordered if i['id'] not in paused and i['topic'].casefold() not in reserved][:slots]
    selected = {i['id'] for i in choices}
    for identity,key in active.items():
        if identity not in selected:
            db.execute('DELETE FROM watches WHERE id=?',(key,))
            db.execute('DELETE FROM focus_topics WHERE interest=?',(identity,))
    for item in choices:
        if item['id'] in active:
            # Extend a live topic on new evidence, not merely because the scheduler woke up.
            db.execute('UPDATE initiatives SET until=max(until,?) WHERE id=? AND until<?',
                       (item['updated']+30*initiative.DAY,active[item['id']],item['updated']+30*initiative.DAY))
            continue
        key = secrets.token_urlsafe(18)
        topic = item['topic']
        rule = dict(topic=topic,query=topic,url=prefs['endpoint'],minutes=360,terms=[],automatic=True,
                    initiative=plan(prefs,topic))
        db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,?)',(key,encode(rule),now))
        db.execute('INSERT INTO initiatives(id,until) VALUES(?,?)',(key,now+30*initiative.DAY))
        db.execute('INSERT INTO focus_topics(interest,watch) VALUES(?,?)',(item['id'],key))


NOISE = re.compile(r'скидк|распродаж|промокод|розыгрыш|реклам|купить|спонсор|партнёрский|'
                   r'\b(?:sponsored|coupon|giveaway|sale|discount|advertisement|promo code)\b',re.I)
URGENT = re.compile(r'критическ\w* (?:уязвим|ошиб|сбой)|эксплуатиру\w* уязвим|прекращает поддержку|'
                    r'дедлайн|critical (?:security|vulnerabilit|bug)|actively exploited|end of support|deadline',re.I)
USEFUL = re.compile(r'релиз|обновлен|вышл|опубликован|исправлен|изменени|запуск|открыт|нов(?:ая|ые|ый|ое)\b|'
                    r'исследован|анонс|поддержк|\d+\.\d+|release|update|available|announc|launch|patch|security',re.I)


def title_key(text):
    return ' '.join(re.findall(r'\w+',text.casefold()))


def context_terms(db,key,topic):
    # Compare locally. No prompt, extracted keyword or score is attached to the request.
    rows = db.execute("""SELECT t.text FROM focus_topics f JOIN interest_signals s ON f.interest=s.id
                         JOIN turns t ON t.chat=s.chat AND t.seq=s.seq
                         WHERE f.watch=? AND s.eligible=1 AND s.stated>=0 ORDER BY s.updated DESC LIMIT 8""",(key,))
    words = {word for row in rows for word in title_key(row[0]).split() if len(word)>=5}
    return words.difference(title_key(topic).split(),{'интересует','изучить','расскажи','покажи','сделать',
                           'можно','почему','какой','какие','проект','interested','about','learn','please'})


def select(db,key,topic,items,updates,analysis):
    """Use exact URL history plus normalized headlines. Never promote a mirror or an ad."""
    previous = json.loads(db.execute('SELECT seen FROM focus_topics WHERE watch=?',(key,)).fetchone()[0])
    known = set(previous)
    terms = set(title_key(topic).split())
    context = context_terms(db,key,topic) if updates else set()
    candidates = []
    for update in updates:
        text = update['text']
        title = title_key(text)
        if title in known or NOISE.search(text) or not terms.issubset(title.split()):
            continue
        known.add(title)
        weight = 3 if URGENT.search(text) else 2 if context.intersection(title.split()) else 1 if USEFUL.search(text) else 0
        if weight or analysis:
            candidates.append((weight,update))
    latest = list(dict.fromkeys([*(title_key(title) for title,_ in items),*previous]))[:256]
    db.execute('UPDATE focus_topics SET seen=? WHERE watch=?',(json.dumps(latest),key))
    candidates.sort(key=lambda pair:pair[0],reverse=True)
    return [update for _,update in candidates[:5]]


def decide(db,key,topic,result):
    # The model can narrow the selection. If unavailable, keep only high-signal headlines.
    if result['level'] is None:
        context = context_terms(db,key,topic)
        updates = [u for u in result['updates'] if URGENT.search(u['text']) or USEFUL.search(u['text'])
                   or context.intersection(title_key(u['text']).split())]
        if not updates:
            return dict(result,level='skip',updates=[])
        if URGENT.search(updates[0]['text']):
            return dict(result,level='urgent',updates=updates[:1])
        return dict(result,updates=updates[:2])
    return result
