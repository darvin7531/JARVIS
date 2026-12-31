"""Private, source-backed reminders. Only turn references survive a scan."""
from datetime import date
import re

import focus
import interests
import sessions

DAY = 86400
TITLES = {'goal':'Цель','prefer':'Предпочтение','blocked':'Препятствие','ask':'Открытый вопрос',
          'interest':'Интерес','wait':'Отложено','work':'Проект','done':'Опыт'}
PATTERNS = [(kind,re.compile(r'\b(?:'+pattern+r')\b',re.I)) for kind,pattern in (
    ('unprefer',r'(?:больше )?не (?:предпочитаю|нравится|люблю)|no longer (?:prefer|like)'),
    ('close',r'отмени|отменил[аи]?|отмен[её]н[аоы]?|закры[лт][аоы]?|заверш[её]н[аоы]?|завершил[аи]?|'
             r'готов[аоы]?|закончил[аи]?|отказался от|реш[её]н[аоы]?|решил[аи]? проблему|больше не актуальн\w*|'
             r'(?:больше )?не (?:хочу|планирую)|передумал[аи]?|cancelled|finished|resolved|completed'),
    ('blocked',r'не (?:могу|получается|работает|уда[её]тся|знаю как)|мешает|блокер|застрял[аи]?|'
               r'не хватает|жду|blocked|stuck|cannot|can[’\']t'),
    ('wait',r'отложил[аи]?|отложим|откладываю|вернусь|верн[её]мся|напомни|пауза|postponed|revisit|remind me'),
    ('prefer',r'предпочитаю|нравится|люблю|мне важно|i prefer|i like'),
    ('interest',r'интересует|интересуюсь|увлекаюсь|interested in'),
    ('goal',r'цель|планирую|хочу|собираюсь|надо|нужно|my goal|i plan|i want|i need'),
    ('done',r'настроил[аи]?|внедрил[аи]?|исправил[аи]?|реализовал[аи]?|добавил[аи]?|'
            r'появил(?:ся|ась|ось|ись)|выш(?:ел|ла|ло)|implemented|configured|fixed|released'),
    ('work',r'работаю|разрабатываю|делаю|использую|используем|пишу|building|working on|using'),
    ('ask',r'как|почему|какой|остался вопрос|открытый вопрос|how|why|which'))]
NEGATIVE = re.compile(r"\b(?:не|нет|ни|никогда|отказался|not|never|no|don['’]t|won['’]t|didn['’]t)\b",re.I)
DATE = re.compile(r'\b\d{4}-\d{2}-\d{2}\b')
SKIP = interests.SKIP | set('моя my is to проекте проекта проекту цель освоить изучить уже больше нужно версии версия '
    'поддержка поддержкой поддержки релиза релиз после когда появится выйдет включить использовать '
    'вернуться задача вопрос открытый остался завтра неделю продолжаю ещё пока всегда совсем опять снова потом все вместе '
    'проектом через until after about support release проблему проблема задачу задачи решена срок если when if'.split())
RECALL = re.compile(r'что (?:ты )?(?:знаешь|помнишь) обо мне|какие у меня (?:цели|проекты|предпочтения)|'
                    r'напомни мои (?:цели|проекты|предпочтения)|на ч[её]м (?:мы )?остановились|'
                    r'what do you (?:know|remember) about me|what are my goals|where did we leave off',re.I)
FUTURE = re.compile(r'планир|ожида|анонс|добавят|появится|выйдет|скоро|\b(?:будет|will|planned|soon|expected)\b',re.I)
CHANGE = re.compile(r'добавлен|исправлен|реализован|появил|выш(?:ел|ла|ло)|доступ[не]|выпущен|'
                    r'\b(?:added|fixed|available|released|launched)\b',re.I)


def setup(db):
    db.executescript("""
        CREATE TABLE IF NOT EXISTS context_scan(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER, revision INTEGER);
        CREATE TABLE IF NOT EXISTS context_facts(
            turn INTEGER PRIMARY KEY, chat TEXT, seq INTEGER, UNIQUE(chat,seq),
            FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS context_pending(tag BLOB PRIMARY KEY, day INTEGER);
        CREATE TRIGGER IF NOT EXISTS context_schedule AFTER INSERT ON focus_policy BEGIN
            UPDATE context_scan SET revision=-1;
        END;
        CREATE TABLE IF NOT EXISTS context_sent(tag BLOB PRIMARY KEY, sent INTEGER, chat TEXT, seq INTEGER);
        CREATE INDEX IF NOT EXISTS context_recent ON context_sent(sent);
        CREATE TRIGGER IF NOT EXISTS context_edit AFTER UPDATE OF text ON turns BEGIN
            DELETE FROM context_facts WHERE chat=OLD.chat AND seq=OLD.seq;
            UPDATE context_scan SET cursor=min(cursor,NEW.rowid-1), revision=-1;
        END;
        CREATE TRIGGER IF NOT EXISTS context_delete AFTER DELETE ON turns BEGIN
            UPDATE context_scan SET cursor=min(cursor,coalesce((SELECT max(rowid) FROM turns),0)), revision=-1;
        END;
    """)


def withdraw(db,keep):
    # Notices share a conversation with owner turns: removing a row would corrupt sequence numbers.
    rows = db.execute("""SELECT tag,s.chat,s.seq,length(CAST(t.reply AS BLOB)) FROM context_sent s
        JOIN turns t USING(chat,seq) JOIN watch_notices n USING(chat,seq)
        WHERE n.source='local:initiative'""").fetchall()
    replacement = 'Записка отозвана.'
    for tag,chat,seq,size in rows:
        if tag in keep:
            continue
        db.execute('UPDATE turns SET reply=? WHERE chat=? AND seq=?',(replacement,chat,seq))
        db.execute('UPDATE watch_notices SET unread=0 WHERE chat=? AND seq=?',(chat,seq))
        db.execute('UPDATE chats SET revision=revision+1,bytes=bytes-?+? WHERE id=?',
                   (size,len(replacement.encode()),chat))
        db.execute('UPDATE context_sent SET chat=NULL,seq=NULL WHERE tag=?',(tag,))


def clear(db):
    withdraw(db,set())
    db.execute('DELETE FROM context_scan')
    db.execute('DELETE FROM context_facts')
    db.execute('DELETE FROM context_pending')
    db.execute('DELETE FROM context_sent')


def words(text):
    return {interests.identity(w):w for w in interests.TERM.findall(text) if w.casefold() not in SKIP}


def parse(text):
    if topic := interests.refusal(text):
        return 'veto',topic,words(topic),None
    if len(text)>240 or not text.isprintable():
        return
    text = ' '.join(text.split())
    safe = re.sub(r'^(?:моя цель|my goal)\b','',DATE.sub('',text),flags=re.I)
    if interests.PRIVATE.search(safe) or interests.LOCAL.search(safe):
        return
    if re.search(r'[;!?] .|\. .|\b(?:может быть|возможно|maybe)\b',text,re.I):
        return
    for kind,pattern in PATTERNS:
        match = pattern.search(text)
        if not match:
            continue
        rest = text[:match.start()]+' '+text[match.end():]
        if kind!='wait' and re.search(r'\b(?:если|if)\b',text,re.I):
            return
        if NEGATIVE.search(rest) or ('?' in text and kind not in ('ask','blocked')):
            return
        terms = words(rest)
        if not terms:
            return
        project = interests.PROJECT_LABEL.search(text)
        topic = next((w for w in terms.values() if not w.islower()),next(iter(terms.values())))
        if project and interests.identity(project[1]) in terms:
            topic = terms[interests.identity(project[1])]
        if kind=='ask' and not ('?' in text or 'вопрос' in text.casefold()):
            return
        due = None
        if when := DATE.search(text):
            if not re.search(r'\b(?:до|на|к|by|until|on) +$',text[:when.start()],re.I):
                return
            try:
                due = (date.fromisoformat(when[0])-date(1970,1,1)).days
            except ValueError:
                return
        return kind,topic,terms,due


def enabled(db):
    return focus.get(db)['history'] and db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone()


def ready(db):
    return enabled(db) and db.execute("""SELECT 1 FROM context_scan c JOIN interest_profile p USING(id)
        WHERE c.revision=p.revision AND NOT EXISTS(SELECT 1 FROM interest_scan)
        AND NOT EXISTS(SELECT 1 FROM turns WHERE rowid>c.cursor)""").fetchone()


def refresh(db,now):
    if not enabled(db):
        return False
    if db.execute('SELECT 1 FROM interest_scan').fetchone():
        return True
    if ready(db):
        return False
    db.execute('INSERT OR IGNORE INTO context_scan VALUES(1,0,-1)')
    cursor = db.execute('SELECT cursor FROM context_scan').fetchone()[0]
    current = db.execute('SELECT revision FROM interest_profile').fetchone()[0]
    rows = db.execute("""SELECT t.rowid,t.chat,t.seq,CASE WHEN n.chat IS NULL THEN t.text END
        FROM turns t LEFT JOIN watch_notices n USING(chat,seq) WHERE t.rowid>? ORDER BY t.rowid LIMIT 128""",
        (cursor,)).fetchall()
    for cursor,chat,seq,text in rows:
        if text and parse(text):
            db.execute('INSERT OR REPLACE INTO context_facts VALUES(?,?,?)',(cursor,chat,seq))
    more = len(rows)==128
    db.execute('UPDATE context_scan SET cursor=?,revision=?',(cursor,-1 if more else current))
    if more:
        return True
    db.execute('DELETE FROM context_pending')
    pending = {key:day for key,day,_ in suggestions(db)}
    withdraw(db,pending)
    db.executemany('INSERT INTO context_pending VALUES(?,?)',pending.items())
    return False


def active(db):
    offset = focus.get(db)['offset']*60
    forgotten = {r[0] for r in db.execute('SELECT tag FROM interest_forgotten')}
    declined = dict(db.execute('SELECT tag,cutoff FROM interest_declined'))
    rows = db.execute("""SELECT f.turn,f.chat,t.text,s.origin,s.topic,s.priority,i.created,coalesce(i.id,0)
        FROM context_facts f JOIN turns t USING(chat,seq)
        LEFT JOIN interest_signals s USING(chat,seq) LEFT JOIN interest_turns i USING(chat,seq)
        ORDER BY f.turn DESC LIMIT 256""")
    closed,veto,seen = set(),set(),set()
    for turn,chat,text,origin,label,priority,created,serial in rows:
        fact = parse(text)
        if not fact:
            continue
        kind,topic,terms,day = fact
        key = interests.identity(topic)
        if kind=='veto':
            veto.add(key)
            continue
        if kind=='unprefer':
            seen.add(('prefer',key))
            continue
        if kind=='close':
            if re.search(r'\b(?:вопрос|блокер|проблема|проблему|issue|question)\b',text,re.I):
                seen.update({('blocked',key),('ask',key)})
            else:
                closed.add(key)
            continue
        if key in closed or (kind,key) in seen:
            continue
        candidate = interests.candidate(text)
        names = [*terms,origin,label,candidate and candidate[0]]
        tags = {interests.tag(w) for w in names if w}
        if veto.intersection(interests.identity(w) for w in names if w):
            continue
        if tags & forgotten or any(declined[t]>=serial or kind not in ('goal','prefer','interest')
                                   for t in tags & declined.keys()):
            continue
        if label and origin and interests.identity(label)!=origin:
            if interests.LOCAL.search(label):
                continue
            topic = label
            terms[interests.identity(topic)] = topic
        if kind in ('wait','goal'):
            seen.update({('wait',key),('goal',key)})
        seen.add((kind,key))
        if day is None and kind=='wait' and created:
            if re.search(r'\b(?:завтра|tomorrow)\b',text,re.I):
                day = (created+offset)//DAY+1
            elif re.search(r'\b(?:через неделю|in a week)\b',text,re.I):
                day = (created+offset)//DAY+7
        yield dict(turn=turn,chat=chat,kind=kind,key=key,topic=topic,terms=terms,day=day,
                   high=priority=='high',summary=TITLES[kind]+': '+text.strip().rstrip('.'))


def context(db,text):
    if not ready(db) or interests.refusal(text):
        return []
    general = RECALL.fullmatch(text.strip().rstrip('?!.'))
    query = words(text)
    matches = []
    for fact in active(db):
        common = query.keys() & fact['terms'].keys()
        if common or general:
            score = (fact['key'] in common,len(common),fact['high'],fact['kind'] not in ('work','done'))
            matches.append((score,{k:fact[k] for k in ('topic','summary','chat')}))
    matches.sort(key=lambda pair:pair[0],reverse=True)
    return [row for _,row in matches[:3]]


def suggestions(db):
    facts = sorted(active(db),key=lambda f:not f['high'])
    updates = db.execute("""SELECT t.rowid,substr(t.reply,1,360) FROM watch_notices n
        JOIN turns t USING(chat,seq) WHERE n.source LIKE 'https://%' ORDER BY n.rowid DESC LIMIT 32""")
    changes = []
    for turn,reply in updates:
        line = reply.split('\n')[0]
        if focus.NOISE.search(line) or NEGATIVE.search(line) or FUTURE.search(line) or '?' in line:
            continue
        if not (focus.USEFUL.search(line) or CHANGE.search(line)):
            continue
        changes.append((turn,words(line),'в наблюдении',CHANGE.search(line)))
    changes.extend((f['turn'],f['terms'],'в вашем сообщении',True) for f in facts if f['kind']=='done')
    for fact in facts:
        kind,topic,terms = fact['kind'],fact['topic'],fact['terms']
        if kind not in ('goal','blocked','ask','wait'):
            continue
        key = interests.tag(fact['summary']+' '+topic)
        details = terms.keys()-{fact['key']}
        detail = ' '.join(w for k,w in terms.items() if k in details)[:72]
        if fact['day'] is not None:
            date_text = date.fromordinal(date(1970,1,1).toordinal()+fact['day']).isoformat()
            yield key,fact['day'],(f"{topic}: наступил срок {date_text}. "
                                  f"Вернуться к задаче «{detail or topic}»? Начните с проверки, "
                                  f"сохранились ли прежние ограничения.")
            continue
        if kind=='ask' and not re.search('открытый вопрос|остался вопрос',fact['summary'],re.I):
            continue
        if not details:
            continue
        for turn,change,source,confirmed in changes:
            if kind=='wait' and not confirmed:
                continue
            common = details & change.keys()
            if turn>fact['turn'] and fact['key'] in change and common:
                match = next(terms[w] for w in terms if w in common)
                yield key,None,(f"{topic}: {source} появилось упоминание «{match}». "
                             f"Сверьте это изменение с задачей «{detail}» и проверьте на одном примере, "
                             f"снимает ли оно ограничение.")
                break
        if kind=='wait' or topic.islower():
            continue
        for other in facts:
            if other['chat']==fact['chat'] or other['key']==fact['key'] or other['kind'] not in ('goal','work','done'):
                continue
            if other['topic'].islower() or (other['kind']=='goal' and other['turn']>fact['turn'] and kind=='goal'):
                continue
            shared = details & (other['terms'].keys()-{other['key']})
            match = next((terms[w] for w in terms if w in shared and not terms[w].islower()),None)
            if not match:
                continue
            pair = interests.tag(' '.join(sorted([topic,other['topic']]))+' '+match+' '+detail)
            yield pair,None,(f"{topic} и {other['topic']}: в обоих чатах упоминается {match}. "
                          f"Для задачи «{detail}» возьмите один пример из {other['topic']}, "
                          f"повторите его в {topic} и сравните настройки {match}, если результаты различаются.")
            break


def candidates(db,now,prefs):
    local = now+prefs['offset']*60
    if not prefs['history'] or not 7<=local%DAY//3600<22 or not ready(db):
        return set()
    today = local//DAY
    return {r[0] for r in db.execute("""SELECT tag FROM context_pending p WHERE (day IS NULL OR day BETWEEN ? AND ?)
        AND NOT EXISTS(SELECT 1 FROM context_sent WHERE sent>?)
        AND NOT EXISTS(SELECT 1 FROM context_sent WHERE tag=p.tag)""",(today-7,today,now-DAY))}


def due(db,now,prefs):
    return bool(candidates(db,now,prefs))


def tick(db,now,prefs):
    pending = candidates(db,now,prefs)
    if not pending:
        return
    for key,_,message in suggestions(db):
        if key in pending:
            sessions.notice(db,'Следующий шаг',[dict(text=message,url='local:initiative')],now)
            db.execute("""INSERT INTO context_sent SELECT ?,?,chat,seq FROM watch_notices
                WHERE source='local:initiative' ORDER BY rowid DESC LIMIT 1""",(key,now))
            # Our own notice cannot be evidence or invalidate recall in the next chat.
            db.execute('UPDATE context_scan SET cursor=(SELECT max(rowid) FROM turns)')
            return
