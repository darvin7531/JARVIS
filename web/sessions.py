"""Private owner conversations. The gateway lock serializes changes across tabs."""
import json
import os
import re
import secrets
import sqlite3
import stat
import time

import interests
import prepared_context
import search_context
from extensions import require


MAX_HISTORY = 32768
MAX_PAIRS = 16
MAX_THREAD = 4 * 1024 * 1024
MAX_TOTAL = 64 * 1024 * 1024


def size(pair):
    return sum(len(value.encode()) for value in pair.values())


def excerpt(text, budget):
    raw = text.encode()
    if len(raw) <= budget:
        return text
    mark = ' […] '
    half = (budget - len(mark.encode())) // 2
    return raw[:half].decode(errors='ignore') + mark + raw[-half:].decode(errors='ignore')


def project(pairs, question, summary=None):
    """Keep exact recent turns first; under pressure include the goal and relevant extracts."""
    if len(pairs) <= MAX_PAIRS and sum(map(size, pairs)) <= MAX_HISTORY:
        return pairs, False
    words = set(re.findall(r'\w{4,}', question.casefold())[:64])

    def relevance(i):
        text = ' '.join(pairs[i].values()).casefold()
        return len(words.intersection(re.findall(r'\w{4,}', text))), i

    last = len(pairs) - 1
    order = [last, 0, *range(last-1, max(0, last-4), -1)]
    if summary is not None:
        order.append(summary)
    order.extend(sorted(range(1, last-3), key=relevance, reverse=True))
    remaining = MAX_HISTORY
    packed = {}
    for i in dict.fromkeys(order):
        if remaining < 256 or len(packed) == MAX_PAIRS:
            break
        pair = pairs[i]
        # Reserve space for the original goal even if the latest answer is huge.
        cap = min(remaining, 24576 if i == last else 4096)
        if size(pair) > cap:
            prompt_limit = max(cap // 2, cap - len(pair['reply'].encode()))
            prompt = excerpt(pair['text'], prompt_limit)
            result = excerpt(pair['reply'], cap - len(prompt.encode()))
            pair = dict(text=prompt, reply=result)
        packed[i] = pair
        remaining -= size(pair)
    return [packed[i] for i in sorted(packed)], True


def revision(value):
    require(type(value) is int and 0 <= value < 2**63, 'invalid_request')
    return value


class Sessions:
    def __init__(self, state):
        self.changed = None
        path = state / 'sessions.sqlite3'
        fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
        try:
            info = os.fstat(fd)
            if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_uid != os.getuid()
                    or info.st_mode & 0o077):
                raise SystemExit('Unsafe conversation database')
        finally:
            os.close(fd)
        self.db = sqlite3.connect(path)
        self.db.row_factory = sqlite3.Row
        self.db.create_function('fold', 1, str.casefold)
        self.db.executescript('''
            PRAGMA foreign_keys=ON;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS chats(
                id TEXT PRIMARY KEY, title TEXT NOT NULL, updated REAL NOT NULL,
                revision INTEGER NOT NULL, count INTEGER NOT NULL, bytes INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS chat_parts(
                chat TEXT PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
                previous TEXT NOT NULL UNIQUE REFERENCES chats(id) ON DELETE CASCADE,
                part INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS turns(
                chat TEXT REFERENCES chats(id) ON DELETE CASCADE,
                seq INTEGER NOT NULL, model TEXT NOT NULL, tokens INTEGER NOT NULL,
                text TEXT NOT NULL, reply TEXT NOT NULL, PRIMARY KEY(chat,seq));
            CREATE TABLE IF NOT EXISTS watch_notices(
                chat TEXT, seq INTEGER, source TEXT NOT NULL, created INTEGER NOT NULL,
                unread INTEGER NOT NULL DEFAULT 1, PRIMARY KEY(chat,seq),
                FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
            CREATE TABLE IF NOT EXISTS estimated_turns(
                chat TEXT, seq INTEGER, PRIMARY KEY(chat,seq),
                FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
            CREATE TABLE IF NOT EXISTS chat_work(
                chat TEXT NOT NULL, seq INTEGER NOT NULL, jobs TEXT NOT NULL, PRIMARY KEY(chat,seq),
                FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
        ''')
        if 'watch_id' not in {r[1] for r in self.db.execute('PRAGMA table_info(watch_notices)')}:
            self.db.execute('ALTER TABLE watch_notices ADD COLUMN watch_id TEXT')
        if 'display' not in {r[1] for r in self.db.execute('PRAGMA table_info(watch_notices)')}:
            self.db.execute('ALTER TABLE watch_notices ADD COLUMN display TEXT')

        # Upgrade existing links and their preparation grants together, including paused jobs.
        if not any(r['name']=='seq' and r['pk'] for r in self.db.execute('PRAGMA table_info(chat_work)')):
            self.db.executescript("""
                BEGIN IMMEDIATE;
                DROP TRIGGER IF EXISTS telegram_task_done;
                ALTER TABLE chat_work RENAME TO old_chat_work;
                CREATE TABLE chat_work(chat TEXT NOT NULL, seq INTEGER NOT NULL, jobs TEXT NOT NULL,
                    PRIMARY KEY(chat,seq), FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
                INSERT INTO chat_work SELECT * FROM old_chat_work;
                CREATE TABLE IF NOT EXISTS prepared_jobs(chat TEXT,seq INTEGER,revision INTEGER);
                ALTER TABLE prepared_jobs RENAME TO old_prepared_jobs;
                CREATE TABLE prepared_jobs(chat TEXT NOT NULL,seq INTEGER NOT NULL,revision INTEGER NOT NULL,
                    PRIMARY KEY(chat,seq), FOREIGN KEY(chat,seq) REFERENCES chat_work(chat,seq) ON DELETE CASCADE);
                INSERT INTO prepared_jobs SELECT * FROM old_prepared_jobs;
                DROP TABLE old_prepared_jobs;
                DROP TABLE old_chat_work;
                COMMIT;
            """)
        interests.setup(self.db)
        search_context.init(self.db)
        self.prepared = prepared_context.Prepared(self)

    async def close(self, app):
        self.db.close()

    def get(self, identity, expected=None):
        require(isinstance(identity, str) and len(identity) <= 64, 'invalid_request')
        chat = self.db.execute('SELECT * FROM chats WHERE id=?', (identity,)).fetchone()
        require(chat and (expected is None or chat['revision'] == expected), 'session_stale')
        result=dict(chat)
        for link in self.db.execute('SELECT chat,previous FROM chat_parts WHERE chat=? OR previous=?',(identity,identity)):
            if link['chat']==identity:result['previous']=link['previous']
            else:result['next']=link['chat']
        return result

    def listing(self, query):
        require(isinstance(query, str) and len(query) <= 256 and '\x00' not in query, 'invalid_request')
        items = [dict(row) for row in self.db.execute(
            'SELECT id,title,updated,revision,count FROM chats ORDER BY updated DESC,rowid DESC')]
        watches = dict(self.db.execute('SELECT chat,sum(unread) FROM watch_notices GROUP BY chat'))
        for item in items:
            if item['id'] in watches:
                item.update(watch=True,unread=watches[item['id']])
        term = query.strip().casefold()
        if not term:
            return items
        matches = {}
        for row in self.db.execute('SELECT chat,text,reply FROM turns WHERE instr(fold(text),?) '
                                   'OR instr(fold(reply),?) ORDER BY rowid DESC', (term, term)):
            if row['chat'] in matches:
                continue
            text = row['text'] if term in row['text'].casefold() else row['reply']
            start = max(0, text.casefold().find(term) - 45)
            matches[row['chat']] = text[start:start+160]
        return [dict(item, excerpt=matches.get(item['id'], '')) for item in items
                if term in item['title'].casefold() or item['id'] in matches]

    def handle(self, op, data):
        if op == 'session.list':
            require(set(data) <= {'query'}, 'invalid_request')
            return self.listing(data.get('query', ''))
        if op == 'session.open':
            require(set(data) == {'id'}, 'invalid_request')
            chat = self.get(data['id'])
            chat['turns'] = [dict(row) for row in self.db.execute(
                'SELECT text,reply,model,tokens FROM turns WHERE chat=? ORDER BY seq', (chat['id'],))]
            for seq, in self.db.execute('SELECT seq FROM estimated_turns WHERE chat=?',(chat['id'],)):
                chat['turns'][seq-1]['estimated'] = True
            for alert in self.db.execute('SELECT * FROM watch_notices WHERE chat=?',(chat['id'],)):
                turn=chat['turns'][alert['seq']-1]
                turn.update(source=alert['source'],created=alert['created'])
                if alert['display']:
                    turn.update(original=turn['reply'],reply=alert['display'])
                chat['watch'] = True
            for pending in self.db.execute('SELECT seq,jobs FROM chat_work WHERE chat=?',(chat['id'],)):
                chat['turns'][pending['seq']-1]['jobs'] = json.loads(pending['jobs'])
            return chat
        if op=='session.seen':
            require(set(data)=={'id','revision'},'invalid_request')
            chat = self.get(data['id'],revision(data['revision']))
            with self.db:
                self.db.execute('UPDATE watch_notices SET unread=0 WHERE chat=?',(chat['id'],))
            return True
        require(op in ('session.rename', 'session.delete'), 'invalid_request')
        keys = {'id','revision','title'} if op == 'session.rename' else {'id','revision'}
        require(set(data) == keys, 'invalid_request')
        chat = self.get(data['id'], revision(data['revision']))
        with self.db:
            if op == 'session.delete':
                require(not self.db.execute('SELECT 1 FROM chat_work WHERE chat=?',(chat['id'],)).fetchone(),'busy')
                self.db.execute('DELETE FROM chats WHERE id=?', (chat['id'],))
                if self.changed:
                    self.changed()
                return True
            title = data['title']
            require(isinstance(title, str) and 1 <= len(title.strip()) <= 96 and title.isprintable(),
                    'invalid_request')
            self.db.execute('UPDATE chats SET title=?,revision=revision+1,updated=? WHERE id=?',
                            (title.strip(), time.time(), chat['id']))
            return self.get(chat['id'])

    def begin(self, data, selection, *, owner_length=None, admission=None, queued=False, telegram=False):
        require(type(selection) is dict and set(selection) == {'id','revision','context'}, 'invalid_request')
        context = selection['context']
        require(type(context) is bool and data.get('class') == 'public', 'invalid_request')
        dest = data.get('destination')
        require(type(dest) is dict and (not context or dest.get('kind') == 'local'), 'invalid_request')
        prompt = data.get('text')
        require(isinstance(prompt, str) and prompt.strip() and len(prompt.encode()) <= 32768, 'invalid_prompt')
        owner_text = prompt[:owner_length]
        identity = selection['id']
        rev = revision(selection['revision'])
        total, count = self.db.execute('SELECT coalesce(sum(bytes),0),count(*) FROM chats').fetchone()
        # Check the final prompt (including any verified quote) before admitting work.
        space = len(prompt.encode()) + 262144
        chat = self.get(identity, rev) if identity is not None else None
        if chat:
            pending=self.db.execute('SELECT 1 FROM chat_work WHERE chat=?',(identity,)).fetchone()
            if telegram and (chat['count']>=512 or chat['bytes']+space>MAX_THREAD):
                require(not context,'invalid_request')
                require(not pending,'segment_pending')
                identity,rev=None,0
            elif pending:
                # Queue independent public turns only behind direct page reads, never a review or a model.
                require(queued and not context and not self.db.execute('''SELECT 1 FROM chat_work w
                    JOIN turns t USING(chat,seq) WHERE w.chat=? AND t.model!='JARVIS / web_search' ''',
                    (identity,)).fetchone(),'busy')
        if identity is None:
            require(rev == 0, 'session_stale')
            require(count < 256, 'sessions_full')
            chat = dict(id=secrets.token_urlsafe(18), title=' '.join(owner_text.split())[:72],
                        revision=0, count=0, bytes=0)
        require(total + space <= MAX_TOTAL and chat['bytes'] + space <= MAX_THREAD
                and chat['count'] < 512, 'sessions_full')
        pairs, compacted = [], False
        if context and chat['count']:
            with self.db:
                prefix,brief = prepared_context.local(self.db,identity,chat['count'])
            # Keep goal and relevant original exchanges even when a summary is available.
            rows = self.db.execute("""SELECT seq,text,reply FROM turns t WHERE chat=? AND model!='JARVIS / web_search' AND NOT EXISTS
                (SELECT 1 FROM watch_notices n WHERE n.chat=t.chat AND n.seq=t.seq) ORDER BY seq""",(identity,)).fetchall()
            original = [dict(text=r['text'],reply=r['reply']) for r in rows]
            marker = None
            if brief and (len(original)>MAX_PAIRS or sum(map(size,original))>MAX_HISTORY):
                marker = sum(r['seq']<=prefix for r in rows)
                original.insert(marker,dict(text=prepared_context.LABEL,reply=brief))
            pairs, compacted = project(original, prompt,marker)
            if pairs:
                data['history'] = pairs

        grant = self.prepared.grant(identity,data) if owner_length is None else None
        if admission is not None and admission!=grant:
            grant = None

        def commit(reply, tokens, jobs=None, *, on_turn=None, input_tokens=None, plain=True, estimated=False, owner_only=False):
            learnable = not data.get('attachments') and not data.get('files')
            length = space if jobs else len(prompt.encode()) + len(reply.encode())
            with self.db:
                if identity is None:
                    self.db.execute('INSERT INTO chats VALUES(?,?,0,0,0,0)', (chat['id'],chat['title']))
                changed = self.db.execute('UPDATE chats SET revision=revision+1, count=count+1, '
                    'bytes=bytes+?, updated=? WHERE id=? AND revision=?',
                    (length, time.time(), chat['id'], rev))
                require(changed.rowcount == 1, 'session_stale')
                self.db.execute('INSERT INTO turns VALUES(?,?,?,?,?,?)',
                    (chat['id'],chat['count']+1,'JARVIS / web_search' if owner_only else dest['model'],tokens,prompt,reply))
                if estimated:
                    self.db.execute('INSERT INTO estimated_turns VALUES(?,?)',(chat['id'],chat['count']+1))
                # Keep the owner boundary even if indexing fails or history is enabled later.
                self.db.execute("""UPDATE interest_turns SET owner_length=?,
                    pending=? AND EXISTS(SELECT 1 FROM interest_profile WHERE enabled) WHERE chat=? AND seq=?""",
                    (owner_length if learnable else 0,learnable,chat['id'],chat['count']+1))
                if jobs:
                    self.db.execute('INSERT INTO chat_work VALUES(?,?,?)',
                                    (chat['id'],chat['count']+1,json.dumps(jobs)))
                if on_turn:
                    # A channel must acknowledge its inbound event in this same transaction.
                    on_turn(chat['id'],chat['count']+1)
                if not jobs:
                    prepared_context.record(self.db,chat['id'],chat['count']+1,
                                            grant if plain and not on_turn and not owner_only else None,input_tokens)
                elif grant is not None and not on_turn:
                    self.db.execute('INSERT INTO prepared_jobs VALUES(?,?,?)',(chat['id'],chat['count']+1,grant))
                meta = dict(self.get(chat['id']), used=len(pairs), compacted=compacted)
            if learnable:
                interests.observe(self.db)
                if self.changed:
                    self.changed()
            return meta
        return commit


def notice(db,topic,updates,now,*,watch_id=None):
    """Append assistant-only turns and their provenance inside the snapshot transaction."""
    total,count = db.execute('SELECT coalesce(sum(bytes),0),count(*) FROM chats').fetchone()
    chat = db.execute("""SELECT * FROM chats WHERE id IN (SELECT chat FROM watch_notices)
                         AND id NOT IN (SELECT chat FROM chat_work) ORDER BY updated DESC LIMIT 1""").fetchone()
    for index,item in enumerate(updates[:5]):
        reply = item['text']
        display=item.get('display')
        if index==4 and len(updates)>5:
            suffix=f'\nЕщё изменений: {len(updates)-5}.'
            reply += suffix
            if display:display+=suffix
        length = len(topic.encode())+len(reply.encode())+len(item['url'].encode())+len((display or '').encode())
        total += length
        require(total<=MAX_TOTAL,'sessions_full')
        if not chat or chat['count']>=512 or chat['bytes']+length>MAX_THREAD:
            require(count<256,'sessions_full')
            key = secrets.token_urlsafe(18)
            db.execute('INSERT INTO chats VALUES(?,?,?,0,0,0)',(key,'Наблюдение',now))
            count += 1
            chat = dict(id=key,count=0,bytes=0)
        key,seq = chat['id'],chat['count']+1
        db.execute('INSERT INTO turns VALUES(?,?,?,?,?,?)',(key,seq,'JARVIS',0,topic,reply))
        db.execute('INSERT INTO watch_notices(chat,seq,source,created,watch_id,display) VALUES(?,?,?,?,?,?)',
                   (key,seq,item['url'],now,watch_id,display))
        db.execute('UPDATE chats SET updated=?,count=?,revision=revision+1,bytes=bytes+? WHERE id=?',
                   (time.time(),seq,length,key))
        chat = dict(id=key,count=seq,bytes=chat['bytes']+length)


def deliver(db, job,lookup=None):
    """Settle a linked turn in the same transaction as the final queue transition."""
    work = db.execute('SELECT chat,seq,jobs FROM chat_work,json_each(jobs) WHERE value=?',(job,)).fetchone()
    if not work:
        return
    rows = db.execute("""SELECT status,error,tokens,progress FROM agent_jobs JOIN json_each(?) ON value=agent_jobs.id
                         ORDER BY key""",(work['jobs'],)).fetchall()
    if any(r['status'] not in ('done','cancelled','failed','blocked') for r in rows):
        return
    reports = [json.loads(r['progress']) for r in rows]
    first = reports[0]
    if lookup:
        result,request,channel=lookup
        reply=result['reply']
        kind,query,policy=request
        if kind=='search':
            search_context.record(db,work['chat'],work['seq'],query[0],query[2],policy,channel,result.get('prices'),result.get('fact'))
    elif rows[0]['status'] in ('done','failed') and first.get('owner_only'):
        event = first['events'][-1] if first['events'] else None
        search_context.agent(db,work['chat'],work['seq'],event,first.get('search_channel',0))
        reply = event['result'] if event and event['name']=='web_search' and (event['auto'] or event.get('outcome')) else first['answer']
        db.execute("UPDATE turns SET model='JARVIS / web_search' WHERE chat=? AND seq=?",
                   (work['chat'],work['seq']))
    elif rows[-1]['status']=='done':
        reply = reports[-1]['answer']
        if any(e.get('source') for e in first.get('events',[])):
            reply=search_context.with_sources(reply,first['events'])
            db.execute("UPDATE turns SET model='JARVIS / web_search' WHERE chat=? AND seq=?",(work['chat'],work['seq']))
        if 'findings' in first:
            reply += '\n\nПроверенные цитаты и источники\n'+first['answer']
    elif rows[0]['error'] in ('tool_budget','local_only','watch_paused','agent_expired','search_failed'):
        reply={'tool_budget':'Исчерпан лимит инструментов. Поиск остановлен.',
               'local_only':'Доступ к сети отключён. Поиск остановлен.',
               'watch_paused':'Работа приостановлена. Поиск остановлен.',
               'agent_expired':'Истекло время ожидания. Запрос не повторялся.',
               'search_failed':'Не удалось завершить поиск. Запрос не повторялся.'}[rows[0]['error']]
    elif any(r['error']=='usage_pending' for r in rows):
        reply = ('Задание не завершено. Расход токенов не подтверждён. '
                 'Откройте раздел «Система» и сверьте незакрытые резервы. Не повторяйте запрос.')
    elif any(r['error']=='usage_estimated' for r in rows):
        reply = ('Провайдер не вернул полный ответ. В лимите учтён весь резерв по оценке. '
                 'Запрос не повторялся. Сумма может отличаться от счёта провайдера.')
    elif any(r['error']=='budget_exhausted' for r in rows):
        reply = ('Задание не завершено. Проверьте общий остаток токенов в разделе «Система» '
                 'и лимит ответа в разделе «Модели».')
    elif any(r['error']=='stale_review' for r in rows):
        reply = 'Не удалось подтвердить разрешение на действие. Задание остановлено без автоматического повтора.'
    elif any(r['error']=='missing_evidence' for r in rows):
        reply = 'Не удалось подтвердить ссылки в ответе. Непроверенный ответ не показан.'
    elif any(r['error']=='memory_denied' for r in rows):
        reply = 'Не удалось прочитать заметки. Проверьте раздел «Память» и выбранный хост. Это не поиск в интернете.'
    elif any(r['error']=='uncertain_result' for r in rows):
        reply = 'Инструмент не подтвердил результат. Проверьте выполнение в очереди перед повтором действия.'
    elif any(r['status']=='failed' for r in rows):
        reply = 'Задание не завершено. Проверьте ход работы в очереди JARVIS перед повтором.'
    else:
        reply = 'Задание остановлено. Уже выполненные действия не отменены.'
    if len(reply.encode())>262144:
        reply = 'Ответ не помещается в чат. Полный текст сохранён в очереди.'
    db.execute('UPDATE turns SET reply=?,tokens=tokens+? WHERE chat=? AND seq=?',
               (reply,sum(r['tokens'] for r in rows),work['chat'],work['seq']))
    db.execute('UPDATE chats SET bytes=bytes-262144+?,revision=revision+1,updated=? WHERE id=?',
               (len(reply.encode()),time.time(),work['chat']))
    if any(report.get('estimated') for report in reports):
        db.execute('INSERT OR IGNORE INTO estimated_turns VALUES(?,?)',(work['chat'],work['seq']))
    pending = db.execute('SELECT revision FROM prepared_jobs WHERE chat=? AND seq=?',(work['chat'],work['seq'])).fetchone()
    grant = None
    if pending and not first.get('owner_only') and all(r['status']=='done' for r in rows):
        if all(not r.get('events') and 'findings' not in r and 'sources' not in r for r in reports):
            grant = pending[0]
    db.execute('DELETE FROM chat_work WHERE chat=? AND seq=?',(work['chat'],work['seq']))
    prepared_context.record(db,work['chat'],work['seq'],grant)
