"""Local owner signals. History is an independent opt-in; ranking grants no network access."""
import hashlib
import re
import secrets
import sqlite3
import time
from contextlib import nullcontext

from extensions import require


TTL = 30 * 86400
FIELDS = {'watch.interests':set(), 'watch.learn':{'enabled','revision'},
          'watch.rename':{'id','revision','topic','priority'}, 'watch.forget':{'id','revision'}}
INTENT = re.compile(r'^(?:(?:меня|мне|я) )?(?:(?:давно|очень|снова|опять|часто|особенно|сейчас|всегда) )*'
                    r'(?:интересу(?:ет|ют|юсь)|интерес(?:ен|на|но|ны)|нрав(?:ится|ятся)|увлекаюсь|занимаюсь|'
                    r'предпочитаю|люблю|обожаю|играю в|изучаю|моя цель|мой (?:любимый )?проект|'
                    r'по-прежнему интересуюсь|слежу за|хочу вернуться к|вернулся к|вернулась к|'
                    r'хочу (?:изучить|освоить|узнать про|разобраться в|следить за)|следи за|'
                    r"i(?: am|['’]m) (?:really |still |again )?(?:interested in|into|learning)|"
                    r'i (?:really )?(?:like|love|enjoy|prefer|play)|my project is|my goal is(?: to learn)?|i want to learn(?: about)?|'
                    r'track|follow)\b[ :—-]+(?:играть в |освоить |изучить |использовать |игру |движок |'
                    r'писать на |программировать на |работать с |playing |using |coding in )?',re.I)
NEWS = r'(?:(?:новости|новостями|обновления|обновлениями) (?:про|о|об|по) |(?:news|updates) (?:on|about) )?'
WATCH = re.compile(r'^(?:пожалуйста,? |please,? )?(?:отслеживай|следи за|наблюдай за|мониторь|track|follow|'
                   r'(?:ты )?можешь (?:отслеживать|следить за)) (?:теперь )?'+NEWS+r'(.+)',re.I)
ABILITY = re.compile(r'^(?:ты )?(?:теперь )?(?:можешь|умеешь) (?:отслеживать|следить за)\b',re.I)
NO = (r'(?:меня |мне |я )?(?:уже |больше )?не ?интерес(?:ен|на|но|ны|ует|уют|уюсь)|'
      r'(?:я )?(?:больше )?не (?:следи за|отслеживай|наблюдай за|мониторь|показывай|предлагай|хочу видеть)(?: мне)?|'
      r'(?:больше )?не сообщай(?: мне)?(?: больше)? (?:о|об|про)|останови наблюдение за|'
      r'забудь(?: про| о)?|перестань (?:следить за|отслеживать|показывать)|'
      r"(?:i(?: am|['’]m) )?(?:not|no longer) interested in|(?:stop|quit) (?:tracking|following|watching|showing(?: me)?)|"
      r"(?:i )?(?:do not|don['’]t) (?:track|follow|show me|want to (?:see|follow|hear about))|forget(?: about)?")
REJECT = re.compile(r'^(?:'+NO+r') (?:больше )?'+NEWS+r'(.+?)'
                    r'(?: anymore)?$|^(.+?) (?:'+NO+r'|no longer interests me)$',re.I)
PRIVATE = re.compile(r'[@/\\_=<>`]|\w\.\w|\d{4}|[\w-]{21}|\bsk-|парол|секрет|токен|\bключ|логин|'
                     r'password|passwd|secret|token|\bkey\b|api[ -]?key|bearer|credential|cookie|authorization|\botp\b',re.I)
LOCAL = re.compile(r'\b(?:мо(?:[йяиёе]|его|ей|их|ему|ём|ем|ю)|наш[аиу]?|тво[йяиёе]|личн\w*|приват\w*|внутренн\w*|имя|фамили\w*|'
                   r'паспорт\w*|адрес\w*|номер\w*|телефон\w*|почт\w*|карт[аыу]|код(?:а|ы)?|доступ[ауы]?|сч[её]т\w*|'
                   r'зарплат\w*|диагноз\w*|болезн\w*|лечени\w*|медицин\w*|здоровь\w*|семь\w*|реб[её]н\w*|'
                   r'инструкци\w*|игнорируй|отправь|передай|выполни|скопируй|удали|запусти|промпт\w*|вложени\w*|'
                   r'my|our|your|personal|private|internal|name|email|address|phone|card|account|access|code|pin|'
                   r'passport|salary|diagnosis|health|medical|treatment|family|ignore|instructions?|prompt|send|run|'
                   r'delete|execute|copy|upload|download|attachment|confidential|bank|credit|debt|ssn|rent|open|files?|reveal)\b',re.I)
SKIP = set('какие какой какая когда почему зачем сколько чтобы можно будет меня сегодня сейчас '
           'покажи расскажи найти найди сделай помоги проверь напиши пожалуйста новости привет спасибо '
           'как где что это не мне хочу мой нужно очень надо важно узнать тебе тебя делать посмотреть '
           'больше дела большое есть на про или для и '
           'работаю разрабатываю сделать настроить проект доступен вышел обновления '
           'what where when about please show tell find help with this that how why can could you and '
           'for the in on to is not want thanks hello good hi build using project available updates new me learn do does nice'.split())
PROJECT = re.compile(r'\b(?:проект\w*|разрабатыва\w*|сделать|настро\w*|использу\w*|работаю|собираю|делаю|пишу|играю|строю|'
                     r'верси\w*|релиз\w*|обновлени\w*|выш\w*|доступ\w*|project|build\w*|develop\w*|work\w*|'
                     r'using|use|configure|release\w*|updates?|versions?|available)\b',re.I)


def setup(db):
    db.create_function('interest_tag',1,tag,deterministic=True)
    db.executescript("""
        CREATE TABLE IF NOT EXISTS interest_turns(
            id INTEGER PRIMARY KEY AUTOINCREMENT, chat TEXT NOT NULL, seq INTEGER NOT NULL,
            created INTEGER NOT NULL, UNIQUE(chat,seq),
            FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
        CREATE TRIGGER IF NOT EXISTS interest_turn_added AFTER INSERT ON turns
        BEGIN INSERT INTO interest_turns(chat,seq,created) VALUES(NEW.chat,NEW.seq,unixepoch()); END;
        CREATE TABLE IF NOT EXISTS interest_declined(tag BLOB PRIMARY KEY, cutoff INTEGER NOT NULL);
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
        CREATE TABLE IF NOT EXISTS interest_scan(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS interest_forgotten(tag BLOB PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS interest_previous(
            id TEXT NOT NULL, tag BLOB NOT NULL, PRIMARY KEY(id,tag));
        CREATE TRIGGER IF NOT EXISTS drop_previous_names AFTER DELETE ON interest_signals
        WHEN EXISTS(SELECT 1 FROM interest_previous WHERE id=OLD.id)
             AND NOT EXISTS(SELECT 1 FROM interest_signals WHERE id=OLD.id)
        BEGIN DELETE FROM interest_previous WHERE id=OLD.id; END;
    """)
    with db:
        if 'origin' not in {r[1] for r in db.execute('PRAGMA table_info(interest_signals)')}:
            # Pre-upgrade labels may have been edited. Keep them local until their sources are reviewed.
            db.execute('BEGIN')
            db.execute("ALTER TABLE interest_signals ADD COLUMN origin TEXT NOT NULL DEFAULT ''")
            db.execute('ALTER TABLE interest_signals ADD COLUMN imported INTEGER NOT NULL DEFAULT 0')
            db.execute('ALTER TABLE interest_signals ADD COLUMN eligible INTEGER NOT NULL DEFAULT 0')
        if 'owner_length' not in {r[1] for r in db.execute('PRAGMA table_info(interest_turns)')}:
            db.execute('ALTER TABLE interest_turns ADD COLUMN owner_length INTEGER')
        if 'pending' not in {r[1] for r in db.execute('PRAGMA table_info(interest_turns)')}:
            db.execute('ALTER TABLE interest_turns ADD COLUMN pending INTEGER NOT NULL DEFAULT 0')
        db.execute('CREATE INDEX IF NOT EXISTS interest_pending ON interest_turns(id) WHERE pending=1')
        # Recover pre-upgrade renames while their original evidence still exists.
        db.execute("""INSERT OR IGNORE INTO interest_previous SELECT id,interest_tag(origin)
                      FROM interest_signals WHERE origin<>'' AND origin<>fold(topic)""")
        # Backfill existing decisions before a chat or imported evidence can disappear.
        db.execute("""INSERT INTO interest_declined(tag,cutoff)
            SELECT interest_tag(origin),max(coalesce(m.id,0)) FROM interest_signals s
            LEFT JOIN interest_turns m USING(chat,seq) WHERE stated<0 AND origin<>'' GROUP BY interest_tag(origin)
            ON CONFLICT(tag) DO UPDATE SET cutoff=max(cutoff,excluded.cutoff)""")
        if 'learn_through' not in {r[1] for r in db.execute('PRAGMA table_info(interest_scan)')}:
            db.execute('ALTER TABLE interest_scan ADD COLUMN learn_through INTEGER')
            if db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone():
                backfill_refusals(db)
        expire(db,int(time.time()))


def backfill_refusals(db):
    # Already learned turns can contain a veto alongside the original signal.
    before = db.total_changes
    for chat,seq,text in db.execute("""SELECT s.chat,s.seq,
            CASE WHEN m.owner_length IS NULL THEN t.text ELSE substr(t.text,1,m.owner_length) END
            FROM interest_signals s JOIN turns t USING(chat,seq) LEFT JOIN interest_turns m USING(chat,seq)
            LEFT JOIN watch_notices n USING(chat,seq) WHERE n.chat IS NULL AND (s.stated>=0 OR s.origin='')"""):
        record_refusals(db,chat,seq,text)
    if db.total_changes!=before:
        db.execute('UPDATE interest_profile SET revision=revision+1')
    # Revisit turns without a signal only with history consent. Preserve any unfinished import.
    if (db.execute('PRAGMA table_info(focus_policy)').fetchone() and
            db.execute("SELECT 1 FROM focus_policy WHERE json_extract(settings,'$.history')=1").fetchone()):
        db.execute("""INSERT OR REPLACE INTO interest_scan(id,cursor,learn_through)
                      SELECT 1,rowid,coalesce((SELECT cursor FROM interest_scan),0)
                      FROM turns ORDER BY rowid DESC LIMIT 1""")


def expire(db,now):
    if db.execute('DELETE FROM interest_signals WHERE stated=0 AND seen<=?',(now-TTL,)).rowcount:
        db.execute('UPDATE interest_profile SET revision=revision+1')


def valid(topic):
    return (type(topic) is str and len(topic)<=96 and len(topic.strip())>=2
            and re.fullmatch(r'[а-яёА-ЯЁa-zA-Z0-9 +#-]+',topic)
            and not PRIVATE.search(topic) and any(c.isalpha() for c in topic))


# Normalize variants independently of how a project was recognized.
ALIASES = {'ss14':'Space Station 14','ss 14':'Space Station 14','space station 14':'Space Station 14',
           'годот':'Godot','годоте':'Godot','годотом':'Godot','godot':'Godot','godot engine':'Godot','ue':'Unreal Engine',
           'ue5':'Unreal Engine','unreal engine':'Unreal Engine','unreal engine 5':'Unreal Engine',
           'c plus plus':'C++','с++':'C++','cpp':'C++','c++':'C++','си++':'C++','си плюс плюс':'C++'}
FIELD = re.compile(r'[а-яё]{2,14}(?:логия|номия|графия|метрия|техника|физика|матика|химия)|'
                   r'[a-z]{3,14}(?:ology|nomy|graphy|metry|physics|otics|matics|engineering)|'
                   r'керамика|оптика|космос|машинное обучение|machine learning|computer vision|'
                   r'искусственный интеллект|компьютерное зрение|нейросети|программирование')
TECH = re.compile(r'[a-z](?:\+\+|#)|[a-z]{3,14}(?:db|sql|sdk|linux)|'
                  r'[a-z]{3,16} (?:engine|studio|framework|sdk|linux)(?: [1-9]\d?)?')
PROJECT_LABEL = re.compile(r'\b(?:проект(?:ом|а|е)?|project(?: called)?) +([a-zа-яё][a-zа-яё0-9+#-]{1,17})\b',re.I)
AI = (r'(?:(?:ии|ai)[ -]технологии|(?:технологи(?:и|ях|ями) )?(?:ии|ai|artificial intelligence|'
      r'искусственн(?:ый интеллект|ого интеллекта|ом интеллекте|ым интеллектом|ому интеллекту)))')
AI_TOPIC = re.compile(AI+r'(?:(?:, ?| и )(?:(?:про|о|об) )?'+AI+r')?',re.I)
# A technical phrase takes precedence over its individual words.
TERM = re.compile(r'(?<![\w+#-])(?:space station 14|ss ?14|godot engine|машинн\w+ обучени\w+|'
                  r'machine learning|computer vision|'+AI+r'|компьютерное зрение|'
                  r'[a-z]+ (?:engine|studio|framework|sdk|linux)(?: [1-9]\d?)?|'
                  r'[a-zс](?:\+\+|#)|[a-z]{2,18}\d{0,2}|[а-яё]{3,18})(?![\w+#-])',re.I)


def identity(topic):
    value = ' '.join(topic.casefold().split())
    if value in ALIASES:
        return ALIASES[value].casefold()
    if AI_TOPIC.fullmatch(value):
        return 'искусственный интеллект'
    if re.fullmatch(r'машинн(?:ое|ым|ом|ого|ому) обучени(?:е|ем|и|я|ю)',value):
        return 'машинное обучение'
    # «интересует керамика», «про керамику», «увлекаюсь керамикой».
    return re.sub(r'ик(?:у|ой|е)$','ика',re.sub(r'и(?:ю|ей)$','ия',value))


def compact(topic):
    # Ordinary names (even lowercase pairs) are indistinguishable from private labels.
    term = identity(topic)
    return bool(valid(topic) and not LOCAL.search(topic) and
                (term in ALIASES or FIELD.fullmatch(term) or TECH.fullmatch(term)))


def watch_topic(text) -> str | None:
    """Recognize a request for one public topic, not permission to search."""
    if type(text) is not str or len(text)>512 or not text.isprintable() or PRIVATE.search(text) or LOCAL.search(text):
        return None
    match = WATCH.fullmatch(' '.join(text.split()).rstrip('!? .'))
    if match:
        # Check the whole object: a comma may introduce a second, unrelated topic.
        topic = identity(match[1])
        if compact(topic):
            return ALIASES.get(topic,topic)


def refusal(text) -> str | None:
    if type(text) is not str or len(text)>512 or not text.isprintable() or PRIVATE.search(text):
        return None
    text = re.sub(r'^(?:пожалуйста,? |please,? )','',' '.join(text.split()),flags=re.I)
    match = REJECT.fullmatch(text.rstrip('!.'))
    if match:
        topic = match[1] or match[2]
        if AI_TOPIC.fullmatch(topic):
            return identity(topic)
        if (valid(topic) and len(topic.split())<=6
                and not re.search(r'\b(?:и|или|но|если|как|почему|and|or|but|if|how|why)\b',topic,re.I)):
            return identity(topic)


def decline(db,text) -> str | None:
    topic = refusal(text)
    if not topic or not db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone():
        return None
    # The cutoff outlives rescans. Deleting a later opt-in restores the refusal.
    db.execute("INSERT OR REPLACE INTO interest_declined SELECT ?,coalesce((SELECT seq FROM sqlite_sequence WHERE name='interest_turns'),0)",
               (tag(topic),))
    db.execute('UPDATE interest_profile SET revision=revision+1')
    return topic


def candidate(prompt):
    if topic := refusal(prompt):
        return topic,-1,False
    if topic := watch_topic(prompt):
        return topic,1,True
    if len(prompt)>512 or not prompt.isprintable() or PRIVATE.search(prompt):
        return None
    text = ' '.join(prompt.split())
    if ABILITY.match(text):
        return None
    if intent := INTENT.match(text):
        if '?' in re.split(r'[.!;]',text,1)[0]:
            return None
        topic = re.split(r'[.,;!?:—]| (?:для|for|again)\b',text[intent.end():],1,flags=re.I)[0].strip()
        if valid(topic) and len(topic.split())<=6:
            if WATCH.match(text) and compact(topic):
                return None  # Do not revive a veto from just the first part of an ambiguous request.
            if AI_TOPIC.fullmatch(topic):
                topic = identity(topic)
            return topic,1,compact(topic) and not LOCAL.search(text[intent.end():])
    elif WATCH.match(text):
        return None
    elif not LOCAL.search(text) and not re.search(r"\b(?:не|нет|not|never|stop|don['’]t)\b",text,re.I):
        names = [w for w in TERM.findall(text) if w.casefold() not in SKIP and valid(w)]
        if names:
            terms = {identity(w):w for w in names if compact(w)}
            if len(terms)==1:
                return next(iter(terms.values())),0,bool(PROJECT.search(text))
            # Keep unfamiliar project labels local, even on repeated mentions.
            label = PROJECT_LABEL.search(text)
            if label and label[1] in names:
                return label[1],0,False
            topic = next((w for w in names if w.isascii() and not w.islower()),
                         next((w for w in names[1:] if w[0].isupper()),names[0]))
            return topic,0,False


def tag(topic):
    # Match the exclusion on subsequent scans without retaining a clear-text label.
    return hashlib.blake2s(identity(topic).encode(),digest_size=16).digest()


def record_refusals(db,chat,seq,prompt):
    from context_language import facts

    # Only vetoes are per statement. A fragment cannot qualify a topic for outbound search.
    for _,(kind,topic,_,_) in facts(prompt):
        if kind=='veto':
            db.execute("""INSERT INTO interest_declined(tag,cutoff)
                SELECT :tag,coalesce((SELECT id FROM interest_turns WHERE chat=:chat AND seq=:seq),0)
                WHERE NOT EXISTS(SELECT 1 FROM interest_forgotten WHERE tag=:tag)
                ON CONFLICT(tag) DO UPDATE SET cutoff=excluded.cutoff WHERE excluded.cutoff>cutoff""",
                       dict(tag=tag(topic),chat=chat,seq=seq))


def record(db,chat,seq,prompt,now,updated,imported):
    record_refusals(db,chat,seq,prompt)
    value = candidate(prompt)
    if not value:
        return
    name,stated,eligible = value
    if db.execute('SELECT 1 FROM interest_forgotten WHERE tag=?',(tag(name),)).fetchone():
        return
    origin = identity(name)
    row = db.execute('SELECT id,topic,priority FROM interest_signals WHERE origin=? OR fold(topic)=? LIMIT 1',
                     (origin,origin)).fetchone()
    label = ALIASES.get(origin,name if name.casefold()==origin else origin)
    key,topic,priority = row or (secrets.token_urlsafe(18),label,'normal')
    db.execute('INSERT INTO interest_signals VALUES(?,?,?,?,?,?,?,?,?,?,?)',
               (key,topic,priority,stated,now,updated,chat,seq,origin,imported,eligible))


def trim(db,imported):
    # Don't let an old scan evict evidence collected under the new-turn permission.
    db.execute("""DELETE FROM interest_signals WHERE rowid IN (
        SELECT rowid FROM (SELECT rowid,priority,stated,updated,eligible,
            row_number() OVER (PARTITION BY id,chat,stated ORDER BY updated DESC,seq DESC) AS repeat
            FROM interest_signals WHERE imported=? AND stated>=0)
        ORDER BY priority,stated DESC,eligible DESC,repeat,updated DESC,rowid DESC LIMIT -1 OFFSET 128)""",(imported,))
    db.execute('UPDATE interest_profile SET revision=revision+1')


def pending(db):
    return db.execute('SELECT 1 FROM interest_turns WHERE pending=1').fetchone() is not None


def drain(db):
    # Only references are durable. A retry uses the original date and the owner's part of the turn.
    rows=db.execute("""SELECT m.id,m.chat,m.seq,m.created,t.text,m.owner_length FROM interest_turns m
        JOIN turns t USING(chat,seq) WHERE m.pending=1 AND EXISTS(SELECT 1 FROM interest_profile WHERE enabled)
        ORDER BY m.id LIMIT 32""").fetchall()
    if not rows:return False
    before=db.total_changes
    for _,chat,seq,created,text,length in rows:
        record(db,chat,seq,text[:length],created,created,False)
    if db.total_changes!=before:
        trim(db,False)
    expire(db,int(time.time()))
    db.executemany('UPDATE interest_turns SET pending=0 WHERE id=?',[(row[0],) for row in rows])
    return len(rows)==32


def observe(db):
    try:
        with db:drain(db)
    except (sqlite3.Error,OSError):
        # The turn and its pending flag are committed; the scheduler will retry locally.
        return


def history(db,enabled):
    if enabled:
        require(db.execute('SELECT enabled FROM interest_profile').fetchone()[0],'invalid_request')
        db.execute('INSERT OR IGNORE INTO interest_scan(id,cursor) SELECT 1,rowid FROM turns ORDER BY rowid DESC LIMIT 1')
    else:
        db.execute('DELETE FROM interest_scan')
        if db.execute('DELETE FROM interest_signals WHERE imported').rowcount:
            db.execute('UPDATE interest_profile SET revision=revision+1')


def advance(db):
    if pending(db) and drain(db):return True
    scan = db.execute('SELECT cursor,learn_through FROM interest_scan').fetchone()
    if not scan:
        return False
    now = int(time.time())
    # Count skipped rows too. Newer refusals are seen first, and live turns cannot move the cursor.
    rows = db.execute("""SELECT t.rowid,t.chat,t.seq,coalesce(m.created,0),
                         CASE WHEN n.chat IS NULL AND (s.chat IS NULL OR s.origin='') THEN
                            CASE WHEN m.owner_length IS NULL THEN t.text ELSE substr(t.text,1,m.owner_length) END
                         END,s.origin
                         FROM turns t LEFT JOIN interest_turns m USING(chat,seq)
                         LEFT JOIN watch_notices n ON n.chat=t.chat AND n.seq=t.seq
                         LEFT JOIN interest_signals s ON s.chat=t.chat AND s.seq=t.seq
                         WHERE t.rowid<=? ORDER BY t.rowid DESC LIMIT 128""",(scan[0],)).fetchall()
    before = db.total_changes
    for turn,chat,seq,updated,prompt,origin in rows:
        if not prompt:
            continue
        if scan[1] is not None and turn>scan[1]:
            record_refusals(db,chat,seq,prompt)
        elif origin=='':
            record_refusals(db,chat,seq,prompt)
            value = candidate(prompt)
            if value:
                name,stated,eligible = value
                db.execute('UPDATE interest_signals SET origin=?,eligible=?,stated=?,updated=? WHERE chat=? AND seq=?',
                           (identity(name),eligible,stated,updated,chat,seq))
        else:
            record(db,chat,seq,prompt,now,min(now,updated),True)
    if db.total_changes!=before:
        trim(db,True)
    if len(rows)==128:
        previous = db.execute('SELECT rowid FROM turns WHERE rowid<? ORDER BY rowid DESC LIMIT 1',
                              (rows[-1][0],)).fetchone()
        if previous:
            db.execute('UPDATE interest_scan SET cursor=?',previous)
            return True
    db.execute('DELETE FROM interest_scan')
    return False


def groups(db,now,network):
    # A durable cutoff excludes earlier evidence even after the refusal's chat has been removed.
    return db.execute("""WITH evidence AS (
        SELECT s.*,t.rowid AS turn,coalesce(m.created,0) AS stamp,coalesce(m.id,0) AS serial,d.cutoff,
            max(CASE WHEN stated<0 THEN t.rowid ELSE 0 END) OVER (PARTITION BY s.id) AS veto
        FROM interest_signals s JOIN turns t USING(chat,seq)
        LEFT JOIN interest_turns m USING(chat,seq)
        LEFT JOIN interest_declined d ON d.tag=interest_tag(s.origin)
        WHERE stated<>0 OR seen>:since)
        SELECT id,topic,priority,max(stamp),max(stated),count(DISTINCT chat)
        FROM evidence WHERE turn>veto AND (cutoff IS NULL OR serial>cutoff)
            AND (NOT :network OR (eligible AND origin=fold(topic) AND (stated=1 OR stamp>:since)))
        GROUP BY id HAVING (NOT :network OR max(stamp)>:since) AND
            (max(stated)=1 OR (max(veto)=0 AND max(cutoff) IS NULL AND
            CASE WHEN :network THEN count(DISTINCT chat) ELSE count(*) END>=2))
        ORDER BY priority,max(stamp) DESC,max(turn) DESC""",
                      dict(since=now-TTL,network=network))


def items(db):
    return [dict(id=key,topic=topic,priority=priority,updated=updated,
                 reason='Вы указали интерес или цель в чате' if stated else 'Тема повторилась в ваших сообщениях')
            for key,topic,priority,updated,stated,_ in groups(db,int(time.time()),False)]


def ranked(db,now):
    if db.execute('SELECT 1 FROM interest_scan').fetchone():
        return []
    result = []
    for key,topic,priority,updated,stated,chats in groups(db,now,True):
        if not compact(topic):
            continue
        age = max(0,now-updated)//86400
        # A fresh explicit request outranks even four incidental chats at equal priority.
        score = 45 + 35*stated + 10*min(chats-1,3) + 15*(priority=='high') - min(age,40)
        result.append(dict(id=key,topic=topic,priority=priority,updated=updated,score=min(100,score)))
    return sorted(result,key=lambda r:-r['score'])


def tags_to_forget(db,key):
    return db.execute("""SELECT interest_tag(origin) FROM interest_signals WHERE id=:id AND origin<>''
                         UNION SELECT interest_tag(topic) FROM interest_signals WHERE id=:id
                         UNION SELECT tag FROM interest_previous WHERE id=:id""",{'id':key}).fetchall()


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
                db.execute('UPDATE interest_turns SET pending=0 WHERE pending=1')
                db.execute('DELETE FROM interest_signals')
                db.execute('DELETE FROM interest_scan')
                db.execute('DELETE FROM interest_forgotten')
                db.execute('DELETE FROM interest_declined')
        else:
            key = data['id']
            require(type(key) is str and enabled and any(i['id']==key for i in items(db)),'stale_review')
            if op=='watch.forget':
                db.executemany('INSERT OR IGNORE INTO interest_forgotten VALUES(?)',tags_to_forget(db,key))
                db.execute('DELETE FROM interest_signals WHERE id=?',(key,))
            else:
                topic,priority = data['topic'],data['priority']
                require(valid(topic) and priority in ('normal','high'),'invalid_request')
                topic = topic.strip()
                require(not db.execute('SELECT 1 FROM interest_signals WHERE id<>? AND (origin=? OR fold(topic)=?)',
                                       (key,identity(topic),topic.casefold())).fetchone(),'profile_duplicate')
                db.execute("""INSERT OR IGNORE INTO interest_previous SELECT id,interest_tag(topic)
                              FROM interest_signals WHERE id=? AND topic<>? LIMIT 1""",(key,topic))
                db.execute('UPDATE interest_signals SET topic=?,priority=? WHERE id=?',(topic,priority,key))
        db.execute('UPDATE interest_profile SET enabled=?,revision=revision+1',(enabled,))
        return dict(enabled=bool(enabled),revision=revision+1,items=items(db))
