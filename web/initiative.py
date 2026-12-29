"""Bounded follow-ups and attention policy for owner-approved watches."""
import json
import re
import time

import interests
import research
from extensions import require
from sessions import notice

DAY = 86400
SUGGEST = 'local:interests'


def setup(db):
    interests.setup(db)
    db.executescript("""
        CREATE TABLE IF NOT EXISTS initiatives(
            id TEXT PRIMARY KEY REFERENCES watches(id) ON DELETE CASCADE,
            until INTEGER NOT NULL, feedback TEXT NOT NULL DEFAULT '', misses INTEGER NOT NULL DEFAULT 0,
            notes TEXT NOT NULL DEFAULT '[]', pending TEXT NOT NULL DEFAULT '[]', deliver_at INTEGER,
            investigation TEXT, claimed INTEGER DEFAULT 0, last_alert INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS attention(
            id INTEGER PRIMARY KEY CHECK(id=1), day INTEGER DEFAULT 0, calls INTEGER DEFAULT 0,
            suggested TEXT DEFAULT '[]', last_offer INTEGER DEFAULT 0);
        INSERT OR IGNORE INTO attention(id) VALUES(1);
        UPDATE initiatives SET investigation=NULL,claimed=0 WHERE claimed=1;
    """)


def validate(plan,url,policy):
    require(type(plan) is dict and set(plan)=={'goal','verify','priority','days','digest','offset','analysis'}
            and type(plan['goal']) is str and plan['goal'].isprintable() and 0<len(plan['goal'].strip())<=160
            and plan['priority'] in ('high','normal') and type(plan['days']) is int and 1<=plan['days']<=365
            and type(plan['offset']) is int and -720<=plan['offset']<=840
            and type(plan['digest']) is int and 0<=plan['digest']<24,'invalid_request')
    require(policy['mode']=='independent','watch_paused')
    if plan['verify']!='':
        target=research.address(plan['verify'])
        require(target!=url and target in (plan['verify'],plan['verify']+'/'),'invalid_source')
        plan['verify']=target
    grant=plan['analysis']
    if grant is not None:
        require(type(grant) is dict and type(grant.get('revision')) is int and grant.get('public') is True
                and policy['binding'].get('kind') in ('openai','anthropic') and grant==dict(
                    current=policy['binding'],revision=policy['revision'],public=True,
                    tier='t1' if policy['background_t1'] else 't2'),'stale_review')
    return plan


def admit(db):
    day=int(time.time())//DAY
    with db:
        changed=db.execute("""UPDATE attention SET day=?,calls=CASE WHEN day<? THEN 1 ELSE calls+1 END
                              WHERE day<? OR (day=? AND calls<8)""",(day,day,day,day))
        require(changed.rowcount==1,'analysis_limit')


def describe(db,key):
    row=db.execute('SELECT * FROM initiatives WHERE id=?',(key,)).fetchone()
    return dict(until=row['until'],feedback=row['feedback'],notes=json.loads(row['notes']),
                investigating=bool(row['investigation']),
                pending=len(json.loads(row['pending'])))


def stop(db,key=None):
    db.execute("UPDATE initiatives SET pending='[]',deliver_at=NULL,investigation=NULL,claimed=0 WHERE ? IS NULL OR id=?",(key,key))


def feedback(db,row,value,now):
    key=row['id']
    require(value in ('more','less','done') and row['due'] is not None,'invalid_request')
    if value=='done':
        stop(db,key)
        db.execute('UPDATE initiatives SET until=? WHERE id=?',(now,key))
        db.execute('UPDATE watches SET revision=revision+1,running=0,due=NULL WHERE id=?',(key,))
    else:
        require(not row['running'],'stale_review')
        db.execute('UPDATE initiatives SET feedback=? WHERE id=?',(value,key))
        db.execute('UPDATE watches SET revision=revision+1 WHERE id=?',(key,))
        if value=='less':
            stop(db,key)


def next_hour(plan,now,urgent):
    local=now+plan['offset']*60
    hour=local%DAY//3600
    if urgent and 7<=hour<22:
        return now
    target=(7 if urgent else plan['digest'])*3600
    return now+(target-local%DAY)%DAY


def relevant(db,updates):
    words=set(re.findall(r'\w{4,}', ' '.join(x['text'] for x in updates).casefold()))
    return any(item['priority']=='high' and words.intersection(re.findall(r'\w{4,}',item['topic'].casefold()))
               for item in interests.handle(db,'watch.interests',{})['items'])


def record(db,key,rule,result,now):
    row=db.execute('SELECT * FROM initiatives WHERE id=?',(key,)).fetchone()
    plan=rule['initiative']
    updates=result['updates']
    level=result['level']
    if row['feedback']=='less':
        level='note'
    elif row['feedback']=='more' or (level in (None,'digest') and (plan['priority']=='high' or relevant(db,updates))):
        level='urgent'
    elif level is None:
        ignored=db.execute('''SELECT count(*) FROM (SELECT DISTINCT n.created FROM watch_notices n JOIN turns t USING(chat,seq)
                              WHERE n.unread=1 AND t.text=? AND n.created>? LIMIT 2)''',
                           ('Сводка · '+rule['topic'],now-7*DAY)).fetchone()[0]
        if ignored>=2:
            level='note'
    notes=json.loads(row['notes'])
    pending=json.loads(row['pending'])
    due,last=row['deliver_at'],row['last_alert']
    if level!='skip' and updates:
        notes=list(dict.fromkeys([*(u['text'] for u in updates),*notes]))[:12]
        if level!='note':
            # Keep source URLs in the delivery queue; chat history is never model input.
            urgent=level=='urgent' and now-last>=3600
            when=next_hour(plan,now,urgent)
            if urgent and when==now:
                notice(db,rule['topic'],updates,now)
                last=now
            else:
                pending=(pending+updates)[-20:]
                due=when if due is None else min(due,when)
    db.execute("""UPDATE initiatives SET investigation=NULL,claimed=0,notes=?,pending=?,deliver_at=?,last_alert=? WHERE id=?""",
               (json.dumps(notes),json.dumps(pending),due,last,key))


def deliver(db,now):
    rows=db.execute("""SELECT i.*,w.rule FROM initiatives i JOIN watches w ON w.id=i.id
                       WHERE i.deliver_at<=? AND i.until>? AND w.due IS NOT NULL ORDER BY i.deliver_at""",(now,now)).fetchall()
    for row in rows:
        rule=json.loads(row['rule'])
        items=json.loads(row['pending'])
        # Group excerpts from the same page, retaining individual search-result links.
        pages={}
        for item in items:
            pages.setdefault(item['url'],[]).append(item['text'])
        notice(db,'Сводка · '+rule['topic'],[dict(text='\n\n'.join(texts),url=url) for url,texts in pages.items()],now)
        db.execute("UPDATE initiatives SET pending='[]',deliver_at=NULL,last_alert=? WHERE id=?",(now,row['id']))


def suggestions(db,now):
    row=db.execute('SELECT suggested,last_offer FROM attention').fetchone()
    if now-row['last_offer']<DAY or not 7 <= now%DAY//3600 < 19:
        return []
    items=interests.handle(db,'watch.interests',{})['items']
    if not items:
        return []
    tracked={json.loads(r[0])['topic'].casefold() for r in db.execute('SELECT rule FROM watches')}
    seen=json.loads(row['suggested'])
    return [i['id'] for i in items if i['id'] not in seen and i['topic'].casefold() not in tracked]


def offer(db,now):
    ids=suggestions(db,now)
    if ids:
        notice(db,'Интересы',[dict(url=SUGGEST,text='В разговорах появились новые темы. За какими следить? Выберите тему и укажите источник.')],now)
        previous=json.loads(db.execute('SELECT suggested FROM attention').fetchone()[0])
        db.execute('UPDATE attention SET last_offer=?,suggested=?',(now,json.dumps((ids+previous)[:64])))
