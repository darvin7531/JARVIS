"""Local, opt-in signals from owner text. No history scan, inference or watch grants."""
import re
import secrets
import sqlite3
import time
from contextlib import nullcontext

from extensions import require


TTL = 30 * 86400
FIELDS = {'watch.interests':set(), 'watch.learn':{'enabled','revision'},
          'watch.rename':{'id','revision','topic','priority'}, 'watch.forget':{'id','revision'}}
INTENT = re.compile(r'^(?:меня интересу(?:ет|ют)|интересуюсь|моя цель|хочу (?:изучить|освоить|узнать про|'
                    r'разобраться в|следить за)|следи за|i am interested in|my goal is|i want to learn)\b[ :—-]+',re.I)
PRIVATE = re.compile(r'[@/\\_=<>`]|\w\.\w|\d{4}|[\w-]{21}|\bsk-|парол|секрет|токен|\bключ|логин|'
                     r'password|passwd|secret|token|\bkey\b|api[ -]?key|bearer|credential|cookie|authorization|\botp\b',re.I)
SKIP = set('какие какой какая когда почему зачем сколько чтобы можно будет меня сегодня сейчас '
           'покажи расскажи найти найди сделай помоги проверь напиши пожалуйста новости привет спасибо '
           'what where when about please show tell find help with this that'.split())


def setup(db):
    db.executescript("""
        CREATE TABLE IF NOT EXISTS interest_profile(
            id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL, revision INTEGER NOT NULL);
        INSERT OR IGNORE INTO interest_profile VALUES(1,0,0);
        CREATE TABLE IF NOT EXISTS interest_signals(
            id TEXT NOT NULL, topic TEXT NOT NULL, priority TEXT NOT NULL, stated INTEGER NOT NULL,
            seen INTEGER NOT NULL, updated INTEGER NOT NULL, chat TEXT NOT NULL, seq INTEGER NOT NULL,
            PRIMARY KEY(chat,seq), FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
        CREATE TRIGGER IF NOT EXISTS interest_chat_delete BEFORE DELETE ON chats
        WHEN EXISTS(SELECT 1 FROM interest_signals WHERE chat=OLD.id)
        BEGIN UPDATE interest_profile SET revision=revision+1; END;
    """)
    with db:
        expire(db,int(time.time()))


def expire(db,now):
    if db.execute('DELETE FROM interest_signals WHERE seen<=?',(now-TTL,)).rowcount:
        db.execute('UPDATE interest_profile SET revision=revision+1')


def valid(topic):
    return (type(topic) is str and len(topic)<=96 and len(topic.strip())>=2
            and re.fullmatch(r'[а-яёА-ЯЁa-zA-Z0-9 +#-]+',topic)
            and not PRIVATE.search(topic) and any(c.isalpha() for c in topic))


def candidate(prompt):
    if len(prompt)>512 or not prompt.isprintable() or PRIVATE.search(prompt):
        return None
    text = prompt.strip()
    intent = INTENT.match(text)
    if intent:
        topic = re.split(r'[.,;!?:—]',text[intent.end():],1)[0].strip()
        if valid(topic) and len(topic.split())<=6:
            return topic,True
    else:
        # One vote per turn, even when the owner repeats a name in the question.
        words = re.findall(r'\b[^\W\d_]{4,}\b',text)
        names = [w for w in words if w.casefold() not in SKIP and valid(w)]
        if names:
            return next((w for w in names[1:] if w[0].isupper()),names[0]),False


def observe(db,chat,seq,prompt):
    # The chat is already durable. A missing or unwritable profile must not lose the reply.
    try:
        if not db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone():
            return
        value = candidate(prompt)
        if not value:
            return
        topic,stated = value
        now = int(time.time())
        with db:
            expire(db,now)
            row = db.execute('SELECT id,topic,priority FROM interest_signals WHERE fold(topic)=? LIMIT 1',
                             (topic.casefold(),)).fetchone()
            key,topic,priority = row or (secrets.token_urlsafe(18),topic,'normal')
            db.execute('INSERT INTO interest_signals VALUES(?,?,?,?,?,?,?,?)',
                       (key,topic,priority,stated,now,now,chat,seq))
            # Bound source references even when one topic dominates the conversation.
            db.execute('''DELETE FROM interest_signals WHERE rowid IN (
                SELECT rowid FROM interest_signals WHERE id=? AND stated=? ORDER BY rowid DESC LIMIT -1 OFFSET 2)''',
                       (key,stated))
            db.execute('''DELETE FROM interest_signals WHERE rowid IN (
                SELECT rowid FROM interest_signals ORDER BY priority,stated DESC,updated DESC,rowid DESC
                LIMIT -1 OFFSET 128)''')
            db.execute('UPDATE interest_profile SET revision=revision+1')
    except (sqlite3.Error,OSError):
        return


def items(db):
    rows = db.execute("""SELECT id,topic,priority,max(updated),max(stated) FROM interest_signals
                         GROUP BY id HAVING max(stated) OR count(*)>=2
                         ORDER BY priority,max(updated) DESC,max(rowid) DESC""")
    return [dict(id=key,topic=topic,priority=priority,updated=updated,
                 reason='Вы указали интерес или цель в чате' if stated else 'Тема повторилась в ваших сообщениях')
            for key,topic,priority,updated,stated in rows]


def handle(db,op,data):
    require(set(data)==FIELDS.get(op),'invalid_request')
    now = int(time.time())
    # Watch delivery reads the profile inside its own snapshot transaction.
    with nullcontext() if db.in_transaction else db:
        expire(db,now)
        enabled,revision = db.execute('SELECT enabled,revision FROM interest_profile').fetchone()
        if op=='watch.interests':
            return dict(enabled=bool(enabled),revision=revision,items=items(db))
        require(type(data['revision']) is int and data['revision']==revision,'stale_review')
        if op=='watch.learn':
            enabled = data['enabled']
            require(type(enabled) is bool,'invalid_request')
            if not enabled:
                db.execute('DELETE FROM interest_signals')
        else:
            key = data['id']
            require(type(key) is str and enabled and any(i['id']==key for i in items(db)),'stale_review')
            if op=='watch.forget':
                db.execute('DELETE FROM interest_signals WHERE id=?',(key,))
            else:
                topic,priority = data['topic'],data['priority']
                require(valid(topic) and priority in ('normal','high'),'invalid_request')
                topic = topic.strip()
                require(not db.execute('SELECT 1 FROM interest_signals WHERE id<>? AND fold(topic)=?',
                                       (key,topic.casefold())).fetchone(),'profile_duplicate')
                db.execute('UPDATE interest_signals SET topic=?,priority=?,updated=? WHERE id=?',
                           (topic,priority,now,key))
        db.execute('UPDATE interest_profile SET enabled=?,revision=revision+1',(enabled,))
        return dict(enabled=bool(enabled),revision=revision+1,items=items(db))
