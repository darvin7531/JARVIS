"""Turn private interest evidence into bounded, revocable public search watches."""
import json
import re
import secrets
import time
from collections import Counter
from urllib.parse import urlsplit

import initiative
import initiative_context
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
        CREATE TABLE IF NOT EXISTS focus_saved(
            interest TEXT PRIMARY KEY, watch TEXT UNIQUE, rule TEXT, revision INTEGER, due INTEGER,
            checked INTEGER, snapshot TEXT, error TEXT, seen TEXT, until INTEGER, feedback TEXT,
            misses INTEGER, notes TEXT, pending TEXT, deliver_at INTEGER, investigation TEXT, last_alert INTEGER);
        CREATE TRIGGER IF NOT EXISTS forget_focus_headlines AFTER UPDATE OF watch ON focus_topics
        WHEN NEW.watch IS NULL BEGIN UPDATE focus_topics SET seen='[]' WHERE interest=NEW.interest; END;
    """)
    if 'sources' not in {r[1] for r in db.execute('PRAGMA table_info(focus_saved)')}:
        db.execute('ALTER TABLE focus_saved ADD COLUMN sources TEXT')
    with db:
        if not db.execute('PRAGMA table_info(focus_stops)').fetchone():
            # Only legacy deletions lack a stop for the exact watch topic.
            db.execute('BEGIN')
            db.execute('CREATE TABLE focus_stops(tag BLOB PRIMARY KEY, interest TEXT NOT NULL, paused INTEGER NOT NULL)')
            db.execute("""INSERT OR IGNORE INTO focus_stops
                          SELECT interest_tag(coalesce(nullif(s.origin,''),s.topic)),f.interest,0 FROM focus_topics f
                          JOIN interest_signals s ON s.id=f.interest WHERE f.watch IS NULL
                          AND interest_tag(s.origin) NOT IN (SELECT tag FROM interest_declined)""")
        if db.execute('PRAGMA table_info(focus_feedback)').fetchone():
            return
        db.execute("""CREATE TABLE focus_feedback(
                      tag BLOB PRIMARY KEY, feedback TEXT NOT NULL CHECK(feedback IN ('more','less')))""")
        if get(db)['endpoint']:
            # Backfill both live and rotated watches before reconciliation can discard them.
            db.execute("""INSERT OR IGNORE INTO focus_feedback
                          SELECT interest_tag(json_extract(rule,'$.topic')),feedback FROM focus_topics f
                          JOIN watches w ON f.watch=w.id JOIN initiatives i ON i.id=w.id
                          WHERE feedback IN ('more','less') UNION ALL
                          SELECT interest_tag(json_extract(rule,'$.topic')),feedback FROM focus_saved
                          WHERE feedback IN ('more','less')""")


def remember_feedback(db,key,value):
    db.execute("""INSERT OR REPLACE INTO focus_feedback
                  SELECT interest_tag(json_extract(rule,'$.topic')),? FROM watches WHERE id=?""",(value,key))


def get(db):
    row = db.execute('SELECT settings FROM focus_policy').fetchone()
    return json.loads(row[0]) if row else DEFAULT.copy()


def store(db,prefs):
    prefs['revision'] += 1
    db.execute('INSERT OR REPLACE INTO focus_policy VALUES (1,?)',(json.dumps(prefs),))
    return prefs


def suppress(db,key,paused=False):
    row = db.execute('SELECT interest,rule FROM focus_topics JOIN watches ON watch=id WHERE watch=?',(key,)).fetchone()
    if row:
        db.execute('INSERT OR REPLACE INTO focus_stops VALUES(?,?,?)',
                   (interests.tag(json.loads(row['rule'])['topic']),row['interest'],paused))


def forget(db,interest_id):
    tags = interests.tags_to_forget(db,interest_id)
    db.executemany('DELETE FROM focus_feedback WHERE tag=?',tags)
    db.executemany('DELETE FROM focus_stops WHERE tag=?',tags)
    db.execute('DELETE FROM focus_stops WHERE interest=?',(interest_id,))
    db.execute('DELETE FROM watches WHERE id=(SELECT watch FROM focus_topics WHERE interest=?)',(interest_id,))
    db.execute('DELETE FROM focus_topics WHERE interest=?',(interest_id,))
    db.execute('DELETE FROM focus_saved WHERE interest=?',(interest_id,))


def clear(db,forget=False):
    if forget:
        db.execute('DELETE FROM focus_feedback')
        db.execute('DELETE FROM focus_stops')
    else:
        for row in tracked(db):
            if row['paused']:
                suppress(db,row['watch'],paused=True)
    db.execute('DELETE FROM focus_saved')
    db.execute('DELETE FROM watches WHERE id IN (SELECT watch FROM focus_topics)')
    db.execute('DELETE FROM focus_topics')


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
            now = int(time.time())
            for row in tracked(db):
                if not row['watch']:
                    continue
                rule = json.loads(row['rule'])
                rule['initiative']=plan(prefs,rule['topic'])
                # A schedule change does not invalidate a search or an already claimed assessment.
                db.execute('UPDATE watches SET revision=revision+(running=0),rule=? WHERE id=?',
                           (encode(rule),row['watch']))
                initiative.reschedule(db,row['watch'],rule['initiative'],now)
        return prefs


def encode(rule):
    return json.dumps(rule,ensure_ascii=False,sort_keys=True)


def tracked(db):
    # Completing a goal records a permanent stop; a manual pause can outlast the watch.
    return db.execute("""SELECT f.interest,f.watch,w.rule,w.due,i.until,
                       CASE WHEN w.id IS NOT NULL AND w.due IS NULL THEN NOT EXISTS(
                           SELECT 1 FROM focus_stops WHERE tag=interest_tag(json_extract(w.rule,'$.topic'))
                           AND paused=0) END AS paused FROM focus_topics f
                       LEFT JOIN watches w ON f.watch=w.id LEFT JOIN initiatives i ON i.id=w.id""").fetchall()


def eligible(db,now):
    return {i['id']:i for i in interests.ranked(db,now)}


def current(db,key,topic,now):
    if interests.pending(db):return False
    row = db.execute('SELECT interest FROM focus_topics WHERE watch=?',(key,)).fetchone()
    return bool(row and eligible(db,now).get(row[0],{}).get('topic')==topic)


def park(db,key):
    # Only eligible topics can be parked: the same bounded evidence set limits this table.
    db.execute("""INSERT INTO focus_saved
                  SELECT f.interest,w.id,w.rule,w.revision+1,w.due,w.checked,w.snapshot,w.error,f.seen,
                         i.until,i.feedback,i.misses,i.notes,i.pending,i.deliver_at,
                         CASE WHEN NOT i.claimed THEN i.investigation END,i.last_alert,w.sources
                  FROM focus_topics f JOIN watches w ON f.watch=w.id JOIN initiatives i ON i.id=w.id
                  WHERE w.id=?""",(key,))
    db.execute('DELETE FROM focus_topics WHERE watch=?',(key,))
    db.execute('DELETE FROM watches WHERE id=?',(key,))


def restore(db,row,prefs,now):
    key = row['watch']
    rule = json.loads(row['rule'])
    schedule = plan(prefs,rule['topic'])
    db.execute("""INSERT INTO watches(id,revision,rule,due,checked,snapshot,error,sources)
                  SELECT watch,revision,?,due,checked,snapshot,error,sources FROM focus_saved WHERE watch=?""",
               (encode(dict(rule,initiative=schedule)),key))
    db.execute("""INSERT INTO initiatives(id,until,feedback,misses,notes,pending,deliver_at,investigation,last_alert)
                  SELECT watch,until,feedback,misses,notes,pending,deliver_at,investigation,last_alert
                  FROM focus_saved WHERE watch=?""",(key,))
    db.execute('INSERT INTO focus_topics SELECT interest,watch,seen FROM focus_saved WHERE watch=?',(key,))
    db.execute('DELETE FROM focus_saved WHERE watch=?',(key,))
    if rule['initiative']!=schedule:
        initiative.reschedule(db,key,schedule,now)


def reconcile(db,prefs,now):
    """Rotate only live, eligible topics. A stop follows the topic, not the originating chat."""
    if not prefs['endpoint']:
        return
    topics = eligible(db,now)
    active,saved = {},{}
    paused = 0
    for row in tracked(db):
        identity,key = row['interest'],row['watch']
        item = topics.get(identity)
        if not key:
            db.execute('DELETE FROM focus_topics WHERE interest=?',(identity,))
        elif (not item or item['topic']!=json.loads(row['rule'])['topic']
              or (row['until']<=now and (row['due'] is not None or row['paused']))):
            if row['paused']:
                suppress(db,key,paused=True)
            db.execute('DELETE FROM focus_topics WHERE interest=?',(identity,))
            db.execute('DELETE FROM watches WHERE id=?',(key,))
        elif row['due'] is None:
            paused += 1
            del topics[identity]
        else:
            active[identity] = row
    for row in db.execute('SELECT interest,watch,rule,until FROM focus_saved').fetchall():
        identity = row['interest']
        item = topics.get(identity)
        if not item or row['until']<=now or item['topic']!=json.loads(row['rule'])['topic']:
            db.execute('DELETE FROM focus_saved WHERE interest=?',(identity,))
        else:
            saved[identity] = row
    feedback = dict(db.execute('SELECT tag,feedback FROM focus_feedback'))
    for item in topics.values():
        item['feedback'] = feedback.get(interests.tag(item['topic']),'')
        item['score'] += {'less':-40,'more':40}.get(item['feedback'],0)
    manual = [json.loads(row[0]) for row in db.execute(
        'SELECT rule FROM watches WHERE id NOT IN (SELECT watch FROM focus_topics WHERE watch IS NOT NULL)')]
    reserved = {interests.tag(value) for rule in manual for value in (rule['topic'],rule['query']) if value}
    stops = dict(db.execute('SELECT tag,paused FROM focus_stops'))
    slots = max(0,24-len(manual)-paused)
    ordered = sorted(topics.values(),key=lambda i:(i['score'],i['updated'],i['id'] in active),reverse=True)
    choices,resumable = [],[]
    for item in ordered:
        tag = interests.tag(item['topic'])
        if tag in reserved:
            continue
        reserved.add(tag)
        if tag not in stops and len(choices)<min(3,slots):
            choices.append(item)
        elif stops.get(tag):
            resumable.append(item)
    selected = {i['id'] for i in choices}
    for identity,row in active.items():
        if identity not in selected:
            park(db,row['watch'])
    for item in choices+resumable[:slots-len(choices)]:
        identity,topic = item['id'],item['topic']
        if identity in saved:
            restore(db,saved[identity],prefs,now)
            active[identity] = saved[identity]
        if identity in active:
            # Extend a live topic on new evidence, not merely because the scheduler woke up.
            until = item['updated']+30*initiative.DAY
            db.execute('UPDATE initiatives SET until=? WHERE id=? AND until<?',(until,active[identity]['watch'],until))
            continue
        key = secrets.token_urlsafe(18)
        rule = dict(topic=topic,query=topic,url=prefs['endpoint'],minutes=360,terms=[],automatic=True,
                    initiative=plan(prefs,topic))
        due = now if identity in selected else None
        if due is None:
            db.execute('DELETE FROM focus_stops WHERE tag=?',(interests.tag(topic),))
        db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,?)',(key,encode(rule),due))
        db.execute('INSERT INTO initiatives(id,until,feedback) VALUES(?,?,?)',
                   (key,now+30*initiative.DAY,item['feedback']))
        db.execute('INSERT INTO focus_topics(interest,watch) VALUES(?,?)',(identity,key))


NOISE = re.compile(r'скидк|распродаж|промокод|розыгрыш|реклам|купить|спонсор|партнёрский|'
                   r'\b(?:sponsored|coupon|giveaway|sale|discount|advertisement|promo code)\b',re.I)
URGENT = re.compile(r'критическ\w* (?:уязвим|ошиб|сбой)|эксплуатиру\w* уязвим|прекращает поддержку|'
                    r'дедлайн|critical (?:security|vulnerabilit|bug)|actively exploited|end of support|deadline',re.I)
USEFUL = re.compile(r'релиз|обновлен|вышл|опубликован|исправлен|изменени|запуск|открыт|нов(?:ая|ые|ый|ое)\b|'
                    r'исследован|анонс|поддержк|\d+\.\d+|release|update|available|announc|launch|patch|security',re.I)


def title_key(text):
    # Retain language suffixes: C++23, C# and plain C are distinct.
    return ' '.join(re.findall(r'\w+(?:\+\+|#)?',text.casefold()))


def mentions(title,topic):
    target = interests.identity(topic)
    words = title.split()
    for n in range(1,max(3,len(target.split()))+1):
        if any(interests.identity(' '.join(words[i:i+n]))==target for i in range(len(words)-n+1)):
            return True
    return False


GENERIC = set('интересует интересно интересуюсь нравится предпочитаю изменения новая новый новое новые '
              'работе работает работать перенести перейти добавить проверить исправить настроек настройки '
              'могу получается мешает без над при нужен нужна ограничение '
              'interested would engine change changes fix add need task issue problem'.split())


def specific(word):
    return word not in GENERIC and not interests.PROJECT.fullmatch(word)


def project_terms(db,topic):
    tasks = []
    if not initiative_context.ready(db):
        return tasks
    target = interests.identity(topic)
    for fact in initiative_context.active(db):
        if fact['paused'] or fact['kind'] not in ('work','goal','blocked','ask','wait') or target not in fact['terms']:
            continue
        details = {w for w in fact['terms'] if w!=target and (len(w)>=3 or w=='c#') and specific(w)}
        if project := initiative_context.project_name(fact['summary']):
            details.discard(interests.identity(project))
        if details:
            tasks.append(details)
    return tasks


def context_terms(db,key,topic):
    # Count distinct matching turns, never occurrences in a long prompt. Nothing leaves the server.
    target = interests.identity(topic)
    rows = db.execute("""SELECT CASE WHEN m.owner_length IS NULL THEN t.text ELSE substr(t.text,1,m.owner_length) END
                         FROM focus_topics f JOIN interest_signals s ON f.interest=s.id
                         JOIN turns t ON t.chat=s.chat AND t.seq=s.seq
                         JOIN interest_turns m ON m.chat=s.chat AND m.seq=s.seq
                         WHERE f.watch=? AND s.eligible=1 AND s.stated>=0 AND s.origin=?
                           AND m.created>unixepoch()-?
                           AND m.id>coalesce((SELECT cutoff FROM interest_declined WHERE tag=?),0)
                           AND t.rowid>coalesce((SELECT max(v.rowid) FROM interest_signals x JOIN turns v USING(chat,seq)
                                                 WHERE x.id=f.interest AND x.stated<0),0)
                         ORDER BY m.id DESC LIMIT 8""",(key,target,interests.TTL,interests.tag(topic)))
    terms = Counter()
    for row in rows:
        terms.update(word for word in initiative_context.words(row[0]) if len(word)>=4 and word.isalpha()
                     and word!=target and specific(word))
    return terms


def weight(text,topic,context,tasks):
    # Only the public headline is evidence, never the advice appended by the assessment.
    title = text.partition('\n')[0]
    words = initiative_context.words(title)
    overlap = sum(context[word] for word in words)
    matches = []
    if (tasks and interests.identity(topic) in words and '?' not in title
            and not initiative_context.negative_change(title) and not initiative_context.FUTURE.search(title)):
        # Never combine unrelated constraints from two projects into one explanation.
        shared = max((task.intersection(words) for task in tasks),key=len)
        matches = [word for key,word in words.items() if key in shared]
    return (bool(URGENT.search(title)),len(matches),overlap,bool(USEFUL.search(title))),matches


def publisher(url):
    return urlsplit(url).hostname.removeprefix('www.')


def diverse(rows, *, unique=False):
    """Keep priority within each pass. A second urgent bulletin still beats ordinary news."""
    first,rest,seen = [],[],set()
    for row in rows:
        host = publisher(row['url'])
        if host not in seen:
            first.append(row)
            seen.add(host)
        elif not unique:
            rest.append(row)
    return first+rest


def discover(topic,hits):
    """Rank public titles only. A matching hostname isn't proof of authorship."""
    candidates = []
    seen = set()
    for hit in hits:
        text = hit['title']
        key = title_key(text)
        if key in seen or NOISE.search(text) or not mentions(key,topic):
            continue
        seen.add(key)
        candidates.append(hit)
    candidates.sort(key=lambda hit:(bool(URGENT.search(hit['title'])),bool(USEFUL.search(hit['title']))),reverse=True)
    return candidates


def select(db,key,topic,items,updates,analysis):
    """Use exact URL history plus normalized headlines. Never promote a mirror or an ad."""
    previous = json.loads(db.execute('SELECT seen FROM focus_topics WHERE watch=?',(key,)).fetchone()[0])
    known = set(previous)
    context = context_terms(db,key,topic) if updates else Counter()
    tasks = project_terms(db,topic) if updates else []
    candidates = []
    for update in updates:
        text = update['text']
        title = title_key(text)
        if title in known or NOISE.search(text) or not mentions(title,topic):
            continue
        known.add(title)
        score,_ = weight(text,topic,context,tasks)
        if any(score) or analysis:
            candidates.append((score,update))
    latest = list(dict.fromkeys([*(title_key(title) for title,_ in items),*previous]))[:256]
    db.execute('UPDATE focus_topics SET seen=? WHERE watch=?',(json.dumps(latest),key))
    candidates.sort(key=lambda pair:pair[0],reverse=True)
    urgent = [update for score,update in candidates if score[0]]
    ordinary = [update for score,update in candidates if not score[0]]
    return (diverse(urgent)+diverse(ordinary))[:5]


def decide(db,key,topic,result,*,split=False):
    # The model can narrow the selection. If unavailable, keep only high-signal headlines.
    if result['level']=='skip':
        return result
    tasks = project_terms(db,topic)
    context = context_terms(db,key,topic) if result['level'] is None else Counter()
    updates = []
    for item in result['updates']:
        score,matches = weight(item['text'],topic,context,tasks)
        if result['level'] is None and not any(score):
            continue
        if matches:
            detail = ', '.join(matches[:3])
            note = (f'В заголовке поиска есть совпадение с вашей задачей: {detail}. Проверьте на примере из проекта, '
                    'снимает ли изменение ограничение в вашей версии.')
            item = dict(item,text=item['text']+'\n'+note)
        updates.append(item)
    if result['level'] is None:
        if not updates:
            return dict(result,level='skip',updates=[])
        if not split and URGENT.search(updates[0]['text']):
            return dict(result,level='urgent',updates=updates[:1])
        updates = updates[:2]
    return dict(result,updates=updates)
