"""Bounded follow-ups and attention policy for owner-approved watches."""
import json
import re
import time

import interests
import digest_text
import research
from extensions import require
from sessions import notice

DAY = 86400


def setup(db):
    db.executescript("""
        CREATE TABLE IF NOT EXISTS initiatives(
            id TEXT PRIMARY KEY REFERENCES watches(id) ON DELETE CASCADE,
            until INTEGER NOT NULL, feedback TEXT NOT NULL DEFAULT '', misses INTEGER NOT NULL DEFAULT 0,
            notes TEXT NOT NULL DEFAULT '[]', pending TEXT NOT NULL DEFAULT '[]', deliver_at INTEGER,
            investigation TEXT, claimed INTEGER DEFAULT 0, last_alert INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS attention(
            id INTEGER PRIMARY KEY CHECK(id=1), day INTEGER DEFAULT 0, calls INTEGER DEFAULT 0);
        INSERT OR IGNORE INTO attention(id) VALUES(1);
        CREATE INDEX IF NOT EXISTS watch_notices_created ON watch_notices(created);
    """)
    if 'last_alert' not in {r[1] for r in db.execute('PRAGMA table_info(attention)')}:
        with db:
            db.execute('BEGIN')
            db.execute('ALTER TABLE attention ADD COLUMN last_alert INTEGER NOT NULL DEFAULT 0')
            db.execute('UPDATE attention SET last_alert=coalesce((SELECT max(last_alert) FROM initiatives),0)')
            # A rotated topic may hold the most recent interruption.
            if 'last_alert' in {r[1] for r in db.execute('PRAGMA table_info(focus_saved)')}:
                db.execute('''UPDATE attention SET last_alert=max(last_alert,
                              coalesce((SELECT max(last_alert) FROM focus_saved),0))''')
    recover_claims(db)


def recover_claims(db):
    # The paid call may have succeeded. Recover only the source evidence, never its execution.
    with db:
        interrupted = db.execute('SELECT id,investigation,notes FROM initiatives WHERE claimed=1').fetchall()
        for key,payload,old in interrupted:
            evidence = [item['text'] for item in json.loads(payload or '[]')]
            notes = list(dict.fromkeys(evidence+json.loads(old)))[:12]
            db.execute('UPDATE initiatives SET investigation=NULL,claimed=0,notes=? WHERE id=?',
                       (json.dumps(notes),key))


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


def owner_alert(db):
    return db.execute('SELECT last_alert FROM attention').fetchone()[0]


def next_hour(plan,now,urgent,last=0):
    if urgent and last:
        now=max(now,last+3600)
    local=now+plan['offset']*60
    hour=local%DAY//3600
    if urgent and 7<=hour<22:
        return now
    target=(7 if urgent else plan['digest'])*3600
    return now+(target-local%DAY)%DAY


def pending(row):
    items=json.loads(row['pending'])
    for item in items:
        # Older queues stored only the text, URL and a shared digest deadline.
        item.setdefault('urgent',False)
        item.setdefault('due',row['deliver_at'])
        if item['urgent']:
            item.setdefault('queued',item['due'])
    return items


def save_queue(db,key,items,last):
    due=min((item['due'] for item in items),default=None)
    db.execute('UPDATE initiatives SET pending=?,deliver_at=?,last_alert=? WHERE id=?',
               (json.dumps(items),due,last,key))


def reschedule(db,key,plan,now):
    row=db.execute('SELECT * FROM initiatives WHERE id=?',(key,)).fetchone()
    items=pending(row)
    last=max(row['last_alert'],owner_alert(db))
    for item in items:
        item['due']=next_hour(plan,now,item['urgent'],last)
    save_queue(db,key,items,row['last_alert'])


def relevant(db,updates):
    words=set(re.findall(r'\w{4,}', ' '.join(x['text'] for x in updates).casefold()))
    return any(item['priority']=='high' and words.intersection(re.findall(r'\w{4,}',item['topic'].casefold()))
               for item in interests.handle(db,'watch.interests',{})['items'])


def record(db,key,rule,result,now,*,daily=False):
    row=db.execute('SELECT * FROM initiatives WHERE id=?',(key,)).fetchone()
    plan=rule['initiative']
    updates=result['updates']
    level=result['level']
    if level=='skip' or not updates:
        db.execute('UPDATE initiatives SET investigation=NULL,claimed=0 WHERE id=?',(key,))
        return
    if row['feedback']=='less':
        level='note'
    elif daily and level in (None,'digest'):
        # A preferred topic is not itself an emergency. Keep explicit urgent decisions.
        level='digest'
    elif row['feedback']=='more' or (level in (None,'digest') and (plan['priority']=='high' or relevant(db,updates))):
        level='urgent'
    elif level in (None,'digest'):
        ignored=db.execute('''SELECT count(*) FROM (SELECT DISTINCT n.created FROM watch_notices n JOIN turns t USING(chat,seq)
                              WHERE n.unread=1 AND t.text=? AND n.created>? LIMIT 2)''',
                           ('Сводка · '+rule['topic'],now-7*DAY)).fetchone()[0]
        if ignored>=2:
            level='note'
    notes=json.loads(row['notes'])
    notes=list(dict.fromkeys([*(u['text'] for u in updates),*notes]))[:12]
    db.execute('UPDATE initiatives SET investigation=NULL,claimed=0,notes=? WHERE id=?',(json.dumps(notes),key))
    if level!='note':
        urgent=level=='urgent'
        due=next_hour(plan,now,urgent,max(row['last_alert'],owner_alert(db)))
        items=pending(row)
        items.extend(dict(u,urgent=urgent,due=due,queued=now) for u in updates)
        save_queue(db,key,items,row['last_alert'])


def deliver(db,now):
    rows=db.execute("""SELECT i.*,w.rule FROM initiatives i JOIN watches w ON w.id=i.id
                       WHERE i.deliver_at<=? AND i.until>? AND w.due IS NOT NULL
                       ORDER BY i.deliver_at,i.last_alert,i.rowid""",(now,now))
    queues=[(row,json.loads(row['rule']),pending(row)) for row in rows]
    if not queues:
        return
    # Overlapping watches can report the same finding within one digest cycle.
    recent=db.execute('''SELECT n.source,t.reply FROM watch_notices n JOIN turns t USING(chat,seq)
                         WHERE n.created>=?''',(now-DAY,))
    sent={(url,text) for url,reply in recent for text in reply.split('\n\n')}
    owner_last=owner_alert(db)

    # Give the shared slot to the oldest unsent alert allowed to interrupt now.
    def oldest(queue):
        row,rule,items=queue
        if next_hour(rule['initiative'],now,True,max(row['last_alert'],owner_last))>now:
            return float('inf')
        return min((item['queued'] for item in items if item['urgent']
                    and (item['url'],item['text']) not in sent),default=float('inf'))

    queues.sort(key=oldest)
    delivered=set()
    deferred=[]
    for row,rule,items in queues:
        plan,last=rule['initiative'],row['last_alert']
        # deliver_at controls the first batch, not later digests in the same queue.
        first=min((item['due'] for item in items),default=None)
        alerts,digest,remaining={},{},[]
        allowed=next_hour(plan,now,True,max(last,owner_last))
        # A due digest may carry the same finding as an eligible alert.
        for item in sorted(items,key=lambda item:not item['urgent']):
            url=item['url']
            finding=(url,item['text'])
            if finding in sent or finding in delivered:
                continue
            if item['urgent']:
                if allowed>now or (url not in alerts and len(alerts)>=5):
                    item['due']=allowed if allowed>now else next_hour(plan,now,True,now)
                    remaining.append(item)
                    continue
                pages=alerts
            elif item['due']<=now or item['due']==first:
                pages=digest
            else:
                remaining.append(item)
                continue
            delivered.add(finding)
            pages.setdefault(url,[]).append(item)
        for prefix,pages in (('',alerts),('Сводка · ',digest)):
            updates=[digest_text.page(url,items) for url,items in pages.items()]
            for i in range(0,len(updates),5):
                notice(db,prefix+rule['topic'],updates[i:i+5],now,watch_id=row['id'])
        if alerts and 'price' in rule:
            db.execute('UPDATE watches SET due=NULL,revision=revision+1 WHERE id=?',(row['id'],))
            db.execute('UPDATE initiatives SET until=? WHERE id=?',(now,row['id']))
        if alerts:
            owner_last=now
            db.execute('UPDATE attention SET last_alert=?',(now,))
        deferred.append((row,remaining,now if alerts else last))
        db.execute("UPDATE watches SET error=NULL WHERE id=? AND error='sessions_full'",(row['id'],))

    # Remove delivered copies before a restart or a full history can outlast the dedup window.
    if delivered:
        future=db.execute('SELECT id,pending,deliver_at,last_alert FROM initiatives WHERE deliver_at>?',(now,))
        deferred.extend((row,pending(row),row['last_alert']) for row in future)
    for row,items,last in deferred:
        remaining=[item for item in items if (item['url'],item['text']) not in delivered]
        if row['deliver_at']<=now or len(remaining)!=len(items):
            save_queue(db,row['id'],remaining,last)
