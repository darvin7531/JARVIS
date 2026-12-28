"""Private owner conversations. The gateway lock serializes changes across tabs."""
import os
import re
import secrets
import sqlite3
import stat
import time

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


def project(pairs, question):
    """Keep exact recent turns first; under pressure include the goal and relevant extracts."""
    if len(pairs) <= MAX_PAIRS and sum(map(size, pairs)) <= MAX_HISTORY:
        return pairs, False
    words = set(re.findall(r'\w{4,}', question.casefold())[:64])

    def relevance(i):
        text = ' '.join(pairs[i].values()).casefold()
        return len(words.intersection(re.findall(r'\w{4,}', text))), i

    last = len(pairs) - 1
    order = [last, 0, *range(last-1, max(0, last-4), -1)]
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
            CREATE TABLE IF NOT EXISTS turns(
                chat TEXT REFERENCES chats(id) ON DELETE CASCADE,
                seq INTEGER NOT NULL, model TEXT NOT NULL, tokens INTEGER NOT NULL,
                text TEXT NOT NULL, reply TEXT NOT NULL, PRIMARY KEY(chat,seq));
        ''')

    async def close(self, app):
        self.db.close()

    def get(self, identity, expected=None):
        require(isinstance(identity, str) and len(identity) <= 64, 'invalid_request')
        chat = self.db.execute('SELECT * FROM chats WHERE id=?', (identity,)).fetchone()
        require(chat and (expected is None or chat['revision'] == expected), 'session_stale')
        return dict(chat)

    def listing(self, query):
        require(isinstance(query, str) and len(query) <= 256 and '\x00' not in query, 'invalid_request')
        items = [dict(row) for row in self.db.execute(
            'SELECT id,title,updated,revision,count FROM chats ORDER BY updated DESC,rowid DESC')]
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
            return chat
        require(op in ('session.rename', 'session.delete'), 'invalid_request')
        keys = {'id','revision','title'} if op == 'session.rename' else {'id','revision'}
        require(set(data) == keys, 'invalid_request')
        chat = self.get(data['id'], revision(data['revision']))
        with self.db:
            if op == 'session.delete':
                self.db.execute('DELETE FROM chats WHERE id=?', (chat['id'],))
                return True
            title = data['title']
            require(isinstance(title, str) and 1 <= len(title.strip()) <= 96 and title.isprintable(),
                    'invalid_request')
            self.db.execute('UPDATE chats SET title=?,revision=revision+1,updated=? WHERE id=?',
                            (title.strip(), time.time(), chat['id']))
            return self.get(chat['id'])

    def begin(self, data, selection):
        require(type(selection) is dict and set(selection) == {'id','revision','context'}, 'invalid_request')
        context = selection['context']
        require(type(context) is bool and data.get('class') == 'public', 'invalid_request')
        dest = data.get('destination')
        require(type(dest) is dict and (not context or dest.get('kind') == 'local'), 'invalid_request')
        prompt = data.get('text')
        require(isinstance(prompt, str) and prompt.strip() and len(prompt.encode()) <= 32768, 'invalid_prompt')
        identity = selection['id']
        rev = revision(selection['revision'])
        total, count = self.db.execute('SELECT coalesce(sum(bytes),0),count(*) FROM chats').fetchone()
        if identity is None:
            require(rev == 0, 'session_stale')
            require(count < 256, 'sessions_full')
            chat = dict(id=secrets.token_urlsafe(18), title=' '.join(prompt.split())[:72],
                        revision=0, count=0, bytes=0)
        else:
            chat = self.get(identity, rev)
        # Reserve room for the largest accepted streaming reply before inference.
        space = len(prompt.encode()) + 262144
        require(total + space <= MAX_TOTAL and chat['bytes'] + space <= MAX_THREAD
                and chat['count'] < 512, 'sessions_full')
        pairs, compacted = [], False
        if context and chat['count']:
            rows = self.db.execute('SELECT text,reply FROM turns WHERE chat=? ORDER BY seq', (identity,))
            pairs, compacted = project([dict(row) for row in rows], prompt)
            data['history'] = pairs

        def commit(reply, tokens):
            length = len(prompt.encode()) + len(reply.encode())
            with self.db:
                if identity is None:
                    self.db.execute('INSERT INTO chats VALUES(?,?,0,0,0,0)', (chat['id'],chat['title']))
                changed = self.db.execute('UPDATE chats SET revision=revision+1, count=count+1, '
                    'bytes=bytes+?, updated=? WHERE id=? AND revision=?',
                    (length, time.time(), chat['id'], rev))
                require(changed.rowcount == 1, 'session_stale')
                self.db.execute('INSERT INTO turns VALUES(?,?,?,?,?,?)',
                    (chat['id'],chat['count']+1,dest['model'],tokens,prompt,reply))
                return dict(self.get(chat['id']), used=len(pairs), compacted=compacted)
        return commit
