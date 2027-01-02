"""One opt-in daily slot in the existing watch scheduler; all I/O stays in Watches."""
import os

from sessions import notice

DAY = 86400
LEAD = 30*60
STATUS = {'local:digest-empty':'Новых находок нет.',
          'local:digest-partial':'Часть тем не удалось проверить. Сводка может быть неполной.'}


def setup(db):
    if os.getenv('JARVIS_DAILY_DIGEST')!='1':
        return False
    db.executescript("""
        CREATE TABLE IF NOT EXISTS daily_digest(
            id INTEGER PRIMARY KEY CHECK(id=1), scheduled INTEGER NOT NULL, sent INTEGER NOT NULL);
        INSERT OR IGNORE INTO daily_digest VALUES(1,0,0);
    """)
    return True


def deadline(prefs,now):
    # The half-hour lead may start on the previous local day.
    offset=prefs['offset']*60
    hour=prefs['digest']*3600
    return (now+offset+LEAD-hour)//DAY*DAY+hour-offset


def delay(prefs,now):
    target=deadline(prefs,now)
    boundary=target if now<target else target+DAY-LEAD
    return min(60,boundary-now)


MATCHING = """FROM watches w JOIN initiatives i USING(id)
            WHERE w.due IS NOT NULL AND i.until>?
            AND json_extract(w.rule,'$.price') IS NULL
            AND json_extract(w.rule,'$.initiative.digest')=?
            AND json_extract(w.rule,'$.initiative.offset')=?"""
ACTIVE = MATCHING+" AND i.feedback!='less'"


def next_poll(plan,now):
    # Align to the digest's half-hour lead, not to the completion time of an HTTP read.
    return now+((deadline(plan,now)-LEAD-now-1)%3600+1)


def align(db,prefs,now):
    # Shorten old deadlines once, without reviving paused rules or replaying a claimed read.
    slot=next_poll(prefs,now)
    db.execute('UPDATE watches SET due=? WHERE id IN (SELECT w.id '+MATCHING+"""
                AND w.due>? AND NOT w.running AND i.investigation IS NULL)""",
               (slot,now,prefs['digest'],prefs['offset'],slot))


def tick(db,prefs,now):
    target=deadline(prefs,now)
    start=target-LEAD
    if not start<=now<target+3600:
        return False
    scheduled,sent=db.execute('SELECT scheduled,sent FROM daily_digest').fetchone()
    if sent>=target:
        return False
    args=(now,prefs['digest'],prefs['offset'])
    if now<target and scheduled<target:
        # Reserve once, in the same transaction. An overdue poll already covers this slot.
        db.execute('UPDATE watches SET due=? WHERE id IN (SELECT w.id '+ACTIVE+"""
                    AND w.due>? AND coalesce(w.checked,0)<? AND NOT w.running
                    AND i.investigation IS NULL)""",(now,*args,now,start))
        db.execute('UPDATE daily_digest SET scheduled=?',(target,))
    # After downtime, report a missed check rather than a false empty digest.
    if now>=target and scheduled<target:
        db.execute('UPDATE daily_digest SET scheduled=?',(target,))
    return now>=target


def finish(db,prefs,now):
    target=deadline(prefs,now)
    if not target<=now<target+3600:
        return
    if not db.execute('UPDATE daily_digest SET sent=? WHERE scheduled=? AND sent<?',(target,target,target)).rowcount:
        return
    rows=db.execute('SELECT w.checked,w.error,i.investigation IS NOT NULL '+ACTIVE,
                    (now,prefs['digest'],prefs['offset'])).fetchall()
    if not rows:
        return
    partial=any(not checked or checked<target-LEAD or error or busy for checked,error,busy in rows)
    if not partial and db.execute('''SELECT 1 FROM watch_notices n JOIN turns t USING(chat,seq)
                                     WHERE n.created>=? AND t.text LIKE 'Сводка · %' LIMIT 1''',
                                  (target,)).fetchone():
        return
    source='local:digest-partial' if partial else 'local:digest-empty'
    notice(db,'Сводка',[dict(text=STATUS[source],url=source)],now)
