"""Private, source-backed reminders. Only turn references survive a scan."""
from datetime import date
import re

import focus
import interests
import sessions
from watch_research import disputed, versions
from context_language import (CHANGE, CONDITION, DATE, FUTURE, GENERIC, OWNER_PAUSE,
                              RECALL, TITLES, facts, project_name, words)

DAY = 86400
PARSER = 4


def setup(db):
    indexed = db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='context_slots'").fetchone()
    db.executescript("""
        BEGIN;
        CREATE TABLE IF NOT EXISTS context_scan(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER, revision INTEGER);
        CREATE TABLE IF NOT EXISTS context_facts(
            turn INTEGER PRIMARY KEY, chat TEXT, seq INTEGER, UNIQUE(chat,seq),
            FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS context_slots(
            turn INTEGER REFERENCES context_facts(turn) ON DELETE CASCADE,
            part INTEGER, slot BLOB NOT NULL, PRIMARY KEY(turn,part));
        CREATE INDEX IF NOT EXISTS context_latest ON context_slots(slot,turn DESC,part DESC);
        CREATE TABLE IF NOT EXISTS context_pending(tag BLOB PRIMARY KEY, day INTEGER, expires INTEGER);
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
    with db:
        if 'expires' not in {r[1] for r in db.execute('PRAGMA table_info(context_pending)')}:
            db.execute('ALTER TABLE context_pending ADD COLUMN expires INTEGER')
        if 'parser' not in {r[1] for r in db.execute('PRAGMA table_info(context_scan)')}:
            db.execute('ALTER TABLE context_scan ADD COLUMN parser INTEGER NOT NULL DEFAULT 0')
        if not indexed or db.execute('SELECT 1 FROM context_scan WHERE parser<>?',(PARSER,)).fetchone():
            # A different parser can change both slot keys and fragment positions.
            db.execute('DELETE FROM context_facts')
            db.execute('DELETE FROM context_scan')


def withdraw(db,keep):
    # Notices share a conversation with owner turns: removing a row would corrupt sequence numbers.
    rows = db.execute("""SELECT tag,s.chat,s.seq,t.reply FROM context_sent s
        JOIN turns t USING(chat,seq) JOIN watch_notices n USING(chat,seq)
        WHERE n.source='local:initiative'""").fetchall()
    replacement = 'Записка отозвана.'
    for tag,chat,seq,reply in rows:
        if tag in keep and keep[tag][2]==reply:
            continue
        db.execute('UPDATE turns SET reply=? WHERE chat=? AND seq=?',(replacement,chat,seq))
        db.execute('UPDATE watch_notices SET unread=0 WHERE chat=? AND seq=?',(chat,seq))
        db.execute('UPDATE chats SET revision=revision+1,bytes=bytes-?+? WHERE id=?',
                   (len(reply.encode()),len(replacement.encode()),chat))
        db.execute('UPDATE context_sent SET chat=NULL,seq=NULL WHERE tag=?',(tag,))


def clear(db):
    withdraw(db,{})
    db.execute('DELETE FROM context_scan')
    db.execute('DELETE FROM context_facts')
    db.execute('DELETE FROM context_pending')
    db.execute('DELETE FROM context_sent')


def enabled(db):
    return focus.get(db)['history'] and db.execute('SELECT 1 FROM interest_profile WHERE enabled').fetchone()


def ready(db):
    return enabled(db) and db.execute("""SELECT 1 FROM context_scan c JOIN interest_profile p USING(id)
        WHERE c.revision=p.revision AND NOT EXISTS(SELECT 1 FROM interest_scan)
        AND NOT EXISTS(SELECT 1 FROM interest_turns WHERE pending=1)
        AND NOT EXISTS(SELECT 1 FROM turns WHERE rowid>c.cursor)""").fetchone()


def details_for(key,terms):
    return frozenset(terms)-{key}-GENERIC-{
        'подготовить','проверить','сделать','готовить','план','теперь','срок','дедлайн','deadline',
        'дата','сдачи','новый','уже','проект','проекта','проекте','перенёс','перенес','дедлайна'}


def slot(fact,text,turn):
    kind,topic,terms,_ = fact
    # A later B → C still needs the earlier A → B in the same project.
    if kind=='reschedule' and len(DATE.findall(text))==2:
        return interests.tag(f'reschedule {turn}')
    key = interests.identity(topic)
    detail = sorted(details_for(key,terms)) if kind in ('goal','wait','close','reschedule','done') else []
    return interests.tag('\x1f'.join([kind,key,*detail]))


def refresh(db,now):
    if not enabled(db):
        return False
    if db.execute('SELECT 1 FROM interest_scan').fetchone():
        return True
    if ready(db):
        return False
    db.execute('INSERT OR IGNORE INTO context_scan VALUES(1,0,-1,?)',(PARSER,))
    cursor = db.execute('SELECT cursor FROM context_scan').fetchone()[0]
    current = db.execute('SELECT revision FROM interest_profile').fetchone()[0]
    rows = db.execute("""SELECT t.rowid,t.chat,t.seq,
        CASE WHEN n.chat IS NOT NULL THEN NULL WHEN i.owner_length IS NULL THEN t.text
             ELSE substr(t.text,1,i.owner_length) END
        FROM turns t LEFT JOIN watch_notices n USING(chat,seq) LEFT JOIN interest_turns i USING(chat,seq)
        WHERE t.rowid>? ORDER BY t.rowid LIMIT 128""",
        (cursor,)).fetchall()
    for cursor,chat,seq,text in rows:
        if not text:
            continue
        entries = [(cursor,n,slot(fact,phrase,cursor)) for n,(phrase,fact) in enumerate(facts(text))]
        if entries:
            db.execute('INSERT OR REPLACE INTO context_facts VALUES(?,?,?)',(cursor,chat,seq))
            db.executemany('INSERT INTO context_slots VALUES(?,?,?)',entries)
    more = len(rows)==128
    db.execute('UPDATE context_scan SET cursor=?,revision=?',(cursor,-1 if more else current))
    if more:
        return True
    db.execute('DELETE FROM context_pending')
    pending = {key:(day,expires,message) for key,day,expires,message in suggestions(db)}
    withdraw(db,pending)
    db.executemany('INSERT INTO context_pending VALUES(?,?,?)',
                   ((key,day,expires) for key,(day,expires,_) in pending.items()))
    return False


def date_text(day):
    return date.fromordinal(date(1970,1,1).toordinal()+day).isoformat()


def sources(db):
    # Keep only references. A deleted source exposes the previous decision in that slot.
    rows = db.execute("""WITH latest AS (
        SELECT slot,max(turn) AS turn FROM context_slots GROUP BY slot)
        SELECT f.turn,f.chat,CASE WHEN i.owner_length IS NULL THEN t.text ELSE substr(t.text,1,i.owner_length) END,
               s.origin,s.topic,s.priority,i.created,coalesce(i.id,0),p.part
        FROM latest JOIN context_slots p USING(slot,turn) JOIN context_facts f USING(turn)
        JOIN turns t USING(chat,seq) LEFT JOIN interest_signals s USING(chat,seq)
        LEFT JOIN interest_turns i USING(chat,seq) ORDER BY f.turn DESC,p.part DESC""")
    last = None
    for turn,chat,original,origin,label,priority,created,serial,part in rows:
        if turn!=last:
            fragments = list(facts(original))
            last = turn
        text,fact = fragments[part]
        if len(fragments)>1:
            origin = label = priority = None
        yield turn,chat,text,origin,label,priority,created,serial,fact


def active(db):
    offset = focus.get(db)['offset']*60
    forgotten = {r[0] for r in db.execute('SELECT tag FROM interest_forgotten')}
    declined = dict(db.execute('SELECT tag,cutoff FROM interest_declined'))
    closed,veto,seen,goals = set(),set(),set(),set()
    resolved,moved,completed = {},{},{}
    paused = set()
    for turn,chat,text,origin,label,priority,created,serial,fact in sources(db):
        kind,topic,terms,day = fact
        key = interests.identity(topic)
        details = details_for(key,terms)
        if kind=='veto':
            veto.add(key)
            continue
        if kind=='unprefer':
            seen.add(('prefer',key))
            continue
        if kind=='close':
            if re.search(r'\b(?:вопрос|блокер|проблема|проблему|issue|question)\b',text,re.I):
                seen.update({('blocked',key),('ask',key)})
            elif details:
                resolved.setdefault(key,[]).append(details)
            else:
                closed.add(key)
            continue
        if key in closed:
            continue
        if kind in ('goal','wait','blocked','ask') and any(part<=details for part in resolved.get(key,())):
            continue
        candidate = interests.candidate(text)
        names = [key,*terms,origin,label,candidate and candidate[0]]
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
        started = (created+offset)//DAY if created else None
        if day is None and kind in ('wait','goal','reschedule') and created:
            if re.search(r'\b(?:завтра|tomorrow)\b',text,re.I):
                day = started+1
            elif re.search(r'\b(?:через неделю|in a week)\b',text,re.I):
                day = started+7
        # Earlier results can close other tasks even when only the latest is shown.
        if kind=='done' and details and re.search(r'\b(?:подготовил[аи]?|сделал[аи]?|реализовал[аи]?|implemented)\b',text,re.I):
            completed.setdefault(key,[]).append(details)
        if (kind,key) in seen:
            continue
        if kind=='reschedule':
            dates = DATE.findall(text)
            previous = (date.fromisoformat(dates[0])-date(1970,1,1)).days if len(dates)==2 else None
            moved.setdefault(key,[]).append((details,previous,day))
            continue
        if kind=='work' and not re.search(r'\b(?:использую|используем|use|using)\b',text,re.I):
            seen.add(('wait',key))
        if kind in ('wait','goal'):
            if (details and (day is not None or not CONDITION.search(text))
                    and any(details<=part for part in completed.get(key,()))):
                continue
            if (key,details) in goals:
                continue
            goals.add((key,details))
            if kind=='wait' and not details:
                seen.add(('goal',key))
                paused.add(key)
        else:
            seen.add((kind,key))
        if kind in ('wait','goal') and key in moved:
            original,applied = day,None
            # Replay in source order. Without a starting date, a task override wins.
            for target,previous,new in reversed(moved[key]):
                if target and target!=details:
                    continue
                if previous is not None and previous!=day:
                    continue
                if previous is None and applied and not target:
                    continue
                day,applied = new,target
            if applied is not None and day is None:
                continue
            if day!=original:
                text = re.sub(r'(?:\b(?:до|на|к|by|until|on) +)?'+DATE.pattern+r'|\b(?:завтра|tomorrow|через неделю|in a week)\b',
                              '',text,flags=re.I).rstrip(' .—-:')+' (новый срок: '+date_text(day)+')'
        yield dict(turn=turn,chat=chat,kind=kind,key=key,topic=topic,terms=terms,day=day,
                   paused=key in paused and kind!='wait',started=started,high=priority=='high',
                   summary=TITLES[kind]+': '+text.strip().rstrip('.'))


RECALL_GROUP = re.compile(r'(?:(?:какие у меня|напомни мои|мои) (цели|проекты|предпочтения|интересы)|'
                          r'(?:what are my|my) (goals|projects|preferences|interests))(?: (?:по|для|в|for|in) (.+))?',re.I)
GROUPS = {'цели':'goal','goals':'goal','проекты':'work','projects':'work','интересы':'interest',
          'interests':'interest','предпочтения':'prefer','preferences':'prefer'}


NEXT = re.compile(r"(?:что дальше по |какой следующий шаг по |what['’]s next for )(.+)|"
                  r"что у меня (?:дальше|в работе)",re.I)


def next_steps(db,project,exclude):
    target = interests.identity(project) if project else None
    work = [f for f in active(db) if not f['paused'] and f['kind'] in ('goal','blocked','work') and f['chat']!=exclude
            and (not target or target==f['key'] or target in f['terms'])]
    work.sort(key=lambda f:(f['kind']=='work',f['day'] is None,f['day'],not f['high'],f['kind']!='blocked'))
    notes = []
    for fact in work:
        if fact['kind']=='work' and any(n['topic']==fact['topic'] for n in notes):
            continue
        summary = preparation(fact,None)
        if fact['day'] is not None:
            summary = 'Срок по переписке: '+date_text(fact['day'])+'. '+summary
        notes.append(dict(topic=fact['topic'],summary=summary,chat=fact['chat']))
        if len(notes)==3:
            break
    return notes


def context(db,text,exclude=None):
    if not ready(db) or interests.refusal(text):
        return []
    original = text.strip().rstrip('?!.')
    question = original.casefold()
    if request := NEXT.fullmatch(question):
        return next_steps(db,request[1],exclude)
    category = RECALL_GROUP.fullmatch(question)
    wanted = GROUPS[category[1] or category[2]] if category else None
    if category:
        question = category[3] or ''
    general = (category and not question) or RECALL.fullmatch(question) or question=='what do you know about me'
    # Preserve case for project labels. Shared tools alone cannot identify the project.
    project = project_name(original)
    if project:
        query = {interests.identity(project)}
    elif category and question:
        query = {interests.identity(question)}
    else:
        query = set(words(original))
        if ' ' in original:
            query.add(interests.identity(original))
    matches = []
    for fact in active(db):
        if fact['chat']==exclude or (wanted and fact['kind']!=wanted):
            continue
        common = query & fact['terms'].keys()
        if common or general:
            score = (fact['key'] in common,len(common),fact['high'],fact['kind'] not in ('work','done'))
            matches.append((score,{k:fact[k] for k in ('topic','summary','chat')}))
    matches.sort(key=lambda pair:pair[0],reverse=True)
    return [row for _,row in matches[:3]]


def preparation(fact,related):
    note = fact['summary']+'. '
    if related:
        note += related['summary']+'. '
    if re.search(r'\b(?:показ\w*|демонстраци\w*|демо|презентаци\w*)\b',note,re.I):
        return note+'План показа: один пример до изменения → ключевое действие → результат на экране. Для сравнения сохраните оба кадра.'
    if re.search(r'\b(?:csv|таблиц\w*|баз[уы]|sqlite|записей|данных)\b',note,re.I):
        return note+'Тестовый пример: две записи, одна с пустым полем. Сверьте заголовки, значения и число строк до и после обработки.'
    if re.search(r'\bмакет\w*\b',note,re.I):
        return note+'Перед сдачей: проверьте самый длинный заголовок на узком экране, затем сравните отступы с полной версией.'
    return note+'Лист проверки на одном примере: исходные условия → ожидаемый результат → фактический результат. Отметьте первое расхождение.'


def negative_change(line):
    return disputed(line) or re.search(r'\b(?:без|without)\b',line,re.I)


def changes_for(db,records):
    # Only the first line of each finding is evidence, never model advice or our own annotations.
    updates = db.execute("""SELECT t.rowid,t.text,t.reply FROM watch_notices n
        JOIN turns t USING(chat,seq) WHERE n.source LIKE 'https://%' ORDER BY n.rowid DESC LIMIT 32""")
    changes = []
    for turn,title,reply in updates:
        watched = interests.identity(title.removeprefix('Сводка · '))
        for block in reversed(reply.split('\n\n')):
            line = block.partition('\n')[0]
            if focus.NOISE.search(line) or '?' in line or FUTURE.search(line):
                continue
            denied = negative_change(line)
            if denied or CHANGE.search(line) or focus.USEFUL.search(line):
                changes.append((turn,words(line),watched,line,denied))
    changes.extend((f['turn'],f['terms'],None,None,False) for f in records if f['kind']=='done' and not f['paused'])
    changes.sort(key=lambda item:item[0],reverse=True)
    return changes


def changed_constraint(fact,changes):
    topic,terms = fact['key'],fact['terms']
    details = {w for w in details_for(topic,terms) if focus.specific(w)}
    for turn,change,watched,line,denied in changes:
        if turn<=fact['turn']:
            break
        # A dependency update needs both the watched technology and a separate task constraint.
        anchor = topic if topic in change else watched
        if anchor not in terms or anchor not in change or (anchor!=topic and anchor not in details):
            continue
        shared = [w for w in terms if w in details and w!=anchor and w in change]
        if not shared:
            continue
        if denied:
            return None
        if line and fact['kind']=='wait' and not CHANGE.search(line):
            continue
        if not line:
            return f'В другом сообщении вы упомянули «{terms[shared[0]]}».'
        releases = versions(line)
        version = f' В заголовке указана версия {next(iter(releases))}.' if len(releases)==1 else ''
        return f'В заголовке поиска упоминаются «{change[anchor]}» и «{change[shared[0]]}».{version}'


def suggestions(db):
    facts = sorted(active(db),key=lambda f:(f['day'] is None,not f['high']))
    related = {(f['kind'],f['key']):f for f in facts if f['kind'] in ('blocked','work')
               and f['terms'].keys()-{f['key']}-GENERIC}
    changes = changes_for(db,facts)
    # Only projects that share a concrete name or technology can benefit from a handoff.
    links = {}
    for other in facts:
        if not other['paused'] and other['kind'] in ('goal','work','done') and not other['topic'].islower():
            for token in other['terms'].keys()-{other['key']}:
                links.setdefault(token,[]).append(other)
    for fact in facts:
        kind,topic,terms = fact['kind'],fact['topic'],fact['terms']
        if fact['paused'] or kind not in ('goal','blocked','ask','wait'):
            continue
        key = interests.tag(fact['summary']+' '+topic)
        details = terms.keys()-{fact['key']}
        detail = ' '.join(w for k,w in terms.items() if k in details)[:72]
        day = fact['day']
        evidence = related.get(('blocked',fact['key'])) or related.get(('work',fact['key']))
        anchor = day if day is not None else fact['started']
        if evidence and (anchor is None or evidence['started'] is None or abs(anchor-evidence['started'])>30):
            evidence = None
        if day is not None:
            if kind=='goal' and (details-GENERIC or evidence):
                message = f'{topic} · Подготовка к {date_text(day)}. '+preparation(fact,evidence)
                yield key,day-1,day,message
            else:
                yield key,day,day+7,(f"{topic}: наступил срок {date_text(day)}. "
                                     f"Вернуться к задаче «{detail or topic}»? Начните с проверки, "
                                     f"сохранились ли прежние ограничения.")
            continue
        if kind=='ask' and not re.search('открытый вопрос|остался вопрос',fact['summary'],re.I):
            continue
        if not details and kind!='wait':
            continue
        change = changed_constraint(fact,changes)
        if change:
            yield key,None,None,(f"{topic}: {change} {fact['summary']}. "
                                 "Повторите проверку на своей версии и сравните результат с прежним.")
        elif (kind=='wait' and fact['started'] is not None and (details-GENERIC or evidence)
              and (not topic.islower() or interests.PROJECT_LABEL.search(fact['summary']))
              and OWNER_PAUSE.search(fact['summary'].split(': ',1)[1])
              and not CONDITION.search(fact['summary'])):
            day = fact['started']+7
            message = f'{topic} · К возвращению после паузы. '+preparation(fact,evidence)
            yield key,day,day+7,message
        if kind=='wait' or topic.islower():
            continue
        for token,match in terms.items():
            if token not in details or match.islower():
                continue
            other = next((item for item in links.get(token,())
                          if item['chat']!=fact['chat'] and item['key']!=fact['key']
                          and not (kind==item['kind']=='goal' and item['turn']>fact['turn'])),None)
            if not other:
                continue
            pair = interests.tag(' '.join(sorted([topic,other['topic']]))+' '+match+' '+detail)
            yield pair,None,None,(f"{topic} и {other['topic']}: в обоих чатах упоминается {match}. "
                                  f"Для задачи «{detail}» возьмите один пример из {other['topic']}, "
                                  f"повторите его в {topic} и сравните настройки {match}, если результаты различаются.")
            break


def candidates(db,now,prefs):
    local = now+prefs['offset']*60
    if not prefs['history'] or not 7<=local%DAY//3600<22 or not ready(db):
        return set()
    today = local//DAY
    return {r[0] for r in db.execute("""SELECT tag FROM context_pending p WHERE (day IS NULL OR ? BETWEEN day AND expires)
        AND NOT EXISTS(SELECT 1 FROM context_sent WHERE sent>?)
        AND NOT EXISTS(SELECT 1 FROM context_sent WHERE tag=p.tag)""",(today,now-DAY))}


def due(db,now,prefs):
    return bool(candidates(db,now,prefs))


def tick(db,now,prefs):
    pending = candidates(db,now,prefs)
    if not pending:
        return
    for key,_,_,message in suggestions(db):
        if key in pending:
            sessions.notice(db,'Следующий шаг',[dict(text=message,url='local:initiative')],now)
            db.execute("""INSERT INTO context_sent SELECT ?,?,chat,seq FROM watch_notices
                WHERE source='local:initiative' ORDER BY rowid DESC LIMIT 1""",(key,now))
            # Our own notice cannot be evidence or invalidate recall in the next chat.
            db.execute('UPDATE context_scan SET cursor=(SELECT max(rowid) FROM turns)')
            return
