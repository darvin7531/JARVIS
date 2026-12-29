"""Owner-authorized recurring public reads, scheduled by Jobs without model turns."""
import asyncio
import json
import re
import secrets
import time
from urllib.parse import urlsplit

import research
from extensions import require
from mcp_remote import document
from sessions import notice


def clean(value, limit):
    require(isinstance(value,str) and value.isprintable() and value.strip() and len(value)<=limit,'invalid_request')
    return value.strip()


def definition(data):
    require(set(data)=={'topic','url','query','terms','minutes','class','background'}
            and data['class']=='public' and data['background'] is True,'invalid_request')
    minutes = data['minutes']
    require(type(minutes) is int and minutes in (15,60,360,1440),'invalid_request')
    try:
        url = research.address(data['url'])
    except ValueError:
        raise ValueError('invalid_source') from None
    require(url==data['url'] or url==data['url']+'/','invalid_source')
    query = data['query']
    if query!='':
        query = clean(query,256)
        require(urlsplit(url).path.endswith('/search') and len(query.encode())<=512,'invalid_source')
    terms = data['terms']
    require(type(terms) is list and len(terms)<=8,'invalid_request')
    return dict(topic=clean(data['topic'],96),url=url,query=query,minutes=minutes,
                terms=[clean(term,64) for term in terms])


def lines(body,mime):
    if mime=='text/html':
        page = research.Article()
        page.feed(body)
        page.close()
        body = ''.join(page.parts)
    # Compare visible blocks, not markup, whitespace, scripts or navigation.
    for block in body.splitlines():
        line = ' '.join(block.split())
        if line and line.isprintable():
            yield from re.split(r'(?<=[.!?]) +',line)


def changes(rule, old, items):
    terms = [term.casefold() for term in rule['terms']]
    seen = set(old or ())
    current, fresh = {}, []
    for title,url in items:
        folded = title.casefold()
        if terms and not any(term in folded for term in terms):
            continue
        key = url if rule['query'] else folded
        if key in current:
            continue
        current[key] = None
        if old is not None and key not in seen:
            offset = min((folded.index(t) for t in terms if t in folded),default=0)
            start = max(0,offset-100)
            sample = ('…' if start else '')+title[start:start+360]+('…' if len(title)>start+360 else '')
            fresh.append(dict(text=sample,url=url))
    require(len(current)<=4096,'too_large')
    if rule['query']:
        # A result temporarily leaving the top ten is not a new publication.
        keys = list(dict.fromkeys([*current,*(old or [])]))[:256]
    else:
        keys = list(current)
    return keys,fresh


class Watches:
    def __init__(self,db,wake,core):
        self.db,self.wake,self.core = db,wake,core
        self.worker = None
        db.executescript("""
            CREATE TABLE IF NOT EXISTS watches(
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, rule TEXT NOT NULL UNIQUE,
                due INTEGER, checked INTEGER, running INTEGER NOT NULL DEFAULT 0,
                snapshot TEXT, error TEXT);
            UPDATE watches SET running=0,error='interrupted' WHERE running=1;
        """)

    def describe(self,row):
        return dict(json.loads(row['rule']),id=row['id'],revision=row['revision'],checked=row['checked'],
                    next=row['due'],enabled=row['due'] is not None,running=bool(row['running']),error=row['error'])

    def pause_all(self):
        self.db.execute('UPDATE watches SET revision=revision+1,due=NULL,running=0 WHERE due IS NOT NULL')

    def handle(self,op,data,mode):
        if op=='watch.list':
            require(not data,'invalid_request')
            return [self.describe(row) for row in self.db.execute('SELECT * FROM watches ORDER BY rowid DESC')]
        if op not in ('watch.pause','watch.delete'):
            require(mode!='review','watch_paused')
        now = int(time.time())
        with self.db:
            if op=='watch.add':
                rule = json.dumps(definition(data),ensure_ascii=False)
                require(self.db.execute('SELECT count(*) FROM watches').fetchone()[0]<24,'watch_limit')
                require(not self.db.execute('SELECT 1 FROM watches WHERE rule=?',(rule,)).fetchone(),'stale_review')
                key = secrets.token_urlsafe(18)
                self.db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,?)',(key,rule,now))
                result = self.describe(self.db.execute('SELECT * FROM watches WHERE id=?',(key,)).fetchone())
            else:
                require(set(data)=={'id','revision'} and isinstance(data['id'],str)
                        and type(data['revision']) is int,'invalid_request')
                key = data['id']
                row = self.db.execute('SELECT * FROM watches WHERE id=?',(key,)).fetchone()
                require(row and row['revision']==data['revision'],'stale_review')
                if op=='watch.delete':
                    self.db.execute('DELETE FROM watches WHERE id=?',(key,))
                else:
                    if op=='watch.pause':
                        due = None
                    elif op=='watch.resume':
                        require(row['due'] is None,'stale_review')
                        due = now + json.loads(row['rule'])['minutes']*60
                    else:
                        require(op=='watch.check' and row['due'] is not None and not row['running'],'stale_review')
                        due = now
                    self.db.execute('UPDATE watches SET revision=revision+1,due=?,running=0,error=NULL WHERE id=?',
                                    (due,key))
                result = True
        self.wake.set()
        return result

    def tick(self,now,idle):
        if self.worker and not self.worker.done():
            return 60
        row = self.db.execute('SELECT * FROM watches WHERE due IS NOT NULL ORDER BY due,rowid LIMIT 1').fetchone()
        if not row:
            return 60
        if row['due']>now:
            return row['due']-now
        if not idle:
            return 1
        rule = json.loads(row['rule'])
        # Consume this slot before any charge. A restart skips missed slots instead of replaying them.
        with self.db:
            self.db.execute('UPDATE watches SET due=?,running=1,revision=revision+1 WHERE id=?',
                            (now+rule['minutes']*60,row['id']))
        self.worker = asyncio.create_task(self.check(row,rule))
        self.worker.add_done_callback(lambda _:self.wake.set())
        return 60

    async def close(self):
        if self.worker:
            self.worker.cancel()
            await asyncio.gather(self.worker,return_exceptions=True)

    async def check(self,row,rule):
        key = (row['id'],row['revision']+1)
        def current():
            return self.db.execute('SELECT 1 FROM watches WHERE id=? AND revision=? AND running=1',key).fetchone()
        async def guarded(op,data):
            require(current(),'stale_review')
            value = await self.core(op,data)
            require(current(),'stale_review')
            return value
        try:
            require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
            if rule['query']:
                hits = await research.search(guarded,{'endpoint':rule['url'],'query':rule['query'],'class':'public'})
                items = [(hit['title'],hit['url']) for hit in hits]
            else:
                await research.charge(guarded)
                url,mime,body = await document(rule['url'],768*1024)
                require(url==rule['url'],'invalid_source')
                items = [(line,url) for line in lines(body,mime) if line]
                require(items,'remote_failed')
            if not current():
                return
            old = json.loads(row['snapshot']) if row['snapshot'] is not None else None
            snapshot,updates = changes(rule,old,items)
            now = int(time.time())
            with self.db:
                if updates:
                    notice(self.db,rule['topic'],updates,now)
                self.db.execute('UPDATE watches SET snapshot=?,checked=?,running=0,error=NULL WHERE id=? AND revision=?',
                                (json.dumps(snapshot,ensure_ascii=False),now,*key))
        except (ValueError,OSError,AssertionError,RecursionError,KeyError) as exc:
            error = str(exc) if str(exc) in ('watch_paused','tool_budget','local_only','sessions_full','too_large') else 'remote_failed'
            with self.db:
                self.db.execute('UPDATE watches SET running=0,error=?,checked=? WHERE id=? AND revision=?',
                                (error,int(time.time()),*key))
