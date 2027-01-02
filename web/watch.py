"""Owner-authorized recurring public reads, with optional scoped follow-up work."""
import asyncio
import json
import os
import re
import secrets
import time
from urllib.parse import urlsplit

import daily_digest
import focus
import initiative
import initiative_context
import interests
import research
import price_watch
from watch_research import cloud_sample, investigate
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
            item = dict(text=sample,url=url)
            plan = rule.get('initiative')
            if plan and (plan['analysis'] or plan['verify']):
                item['public_text'] = cloud_sample(title,start,start+360)
            fresh.append(item)
    require(len(current)<=4096,'too_large')
    if rule['query']:
        # A result temporarily leaving the search pool is not a new publication.
        keys = list(dict.fromkeys([*current,*(old or [])]))[:256]
    else:
        keys = list(current)
    return keys,fresh


class Watches:
    def __init__(self,db,wake,core,autonomy):
        self.autonomy = autonomy
        self.retry_at = self.paused_until = 0
        self.db,self.wake,self.core = db,wake,core
        self.worker = None
        self.started = 0
        db.executescript("""
            CREATE TABLE IF NOT EXISTS watches(
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, rule TEXT NOT NULL UNIQUE,
                due INTEGER, checked INTEGER, running INTEGER NOT NULL DEFAULT 0,
                snapshot TEXT, error TEXT);
            UPDATE watches SET running=0,error='interrupted' WHERE running=1;
        """)
        if 'sources' not in {r[1] for r in db.execute('PRAGMA table_info(watches)')}:
            db.execute('ALTER TABLE watches ADD COLUMN sources TEXT')
        self.daily=daily_digest.setup(db)
        self.hourly=self.daily and os.getenv('JARVIS_HOURLY_WATCHES')=='1'
        initiative.setup(db)
        focus.setup(db)
        initiative_context.setup(db)

    def hourly_plan(self,rule):
        plan=rule.get('initiative')
        if not self.hourly or not plan or 'price' in rule:
            return False
        prefs=focus.get(self.db)
        return (plan['digest'],plan['offset'])==(prefs['digest'],prefs['offset'])

    def describe(self,row):
        result = dict(json.loads(row['rule']),id=row['id'],revision=row['revision'],checked=row['checked'],
                    next=row['due'],enabled=row['due'] is not None,running=bool(row['running']),error=row['error'])
        if self.hourly_plan(result):
            result['minutes']=60
        if result.get('automatic'):
            result['sources'] = json.loads(row['sources'] or '[]')
        if 'initiative' in result:
            result.update(initiative.describe(self.db,row['id']))
            result['running'] = result.pop('investigating') or result['running']
        return result

    def pause_all(self):
        focus.revoke(self.db)
        initiative.stop(self.db)
        self.db.execute('UPDATE watches SET revision=revision+1,due=NULL,running=0 WHERE due IS NOT NULL')

    def relate(self,turn,chat):
        # Compute locally at display time: no copy in transcripts, plans or provider payloads.
        if 'jobs' in turn or 'source' in turn or not focus.get(self.db)['history']:
            return
        # Only the last turn is enriched. Its reviewed excerpts belong to other chats.
        row = self.db.execute("""SELECT owner_length FROM interest_turns WHERE chat=:chat
            AND seq=(SELECT max(seq) FROM turns WHERE chat=:chat)""",{'chat':chat}).fetchone()
        original = turn['text'][:row[0]] if row else turn['text']
        notes = initiative_context.context(self.db,original,exclude=chat)
        if notes:
            turn['related'] = notes

    def decline(self,data):
        require(set(data) in ({'text'},{'text','id','revision'}) and type(data['text']) is str
                and len(data['text'].encode())<=32768,'invalid_request')
        text = data['text']
        topic = interests.refusal(text)
        if not topic:
            return dict(status='ignored',topic='',pending=0)
        rows = [r for r in self.handle('watch.list',{}) if r['enabled']
                and interests.identity(r['topic'])==interests.identity(topic)]
        if len(rows)>1:
            return dict(status='ambiguous',topic=topic,pending=0)
        item = rows[0] if rows else None
        if 'id' in data:
            require(item and data['id']==item['id'] and type(data['revision']) is int
                    and data['revision']==item['revision'],'stale_review')
        elif item and item.get('pending'):
            return dict(status='confirm',topic=item['topic'],id=item['id'],revision=item['revision'],pending=item['pending'])
        with self.db:
            enabled = self.db.execute('SELECT enabled FROM interest_profile').fetchone()[0]
            if enabled:
                require(interests.decline(self.db,text),'invalid_request')
            if item and not item.get('automatic'):
                key = item['id']
                initiative.stop(self.db,key)
                self.db.execute('UPDATE watches SET revision=revision+1,running=0,due=NULL,error=NULL WHERE id=?',(key,))
            if enabled and not self.db.execute('SELECT 1 FROM interest_scan').fetchone():
                focus.reconcile(self.db,focus.get(self.db),int(time.time()))
        self.wake.set()
        return dict(status='stopped' if enabled or item else 'ambiguous',topic=topic,pending=0)

    def resume_checks(self):
        self.retry_at = self.paused_until = 0
        self.wake.set()

    def insert(self,base,now,*,delay=0):
        # The caller owns the transaction, including chat and transport acknowledgment.
        rule = json.dumps(base,ensure_ascii=False,sort_keys='initiative' in base)
        require(self.db.execute('SELECT count(*) FROM watches').fetchone()[0]<24,'watch_limit')
        require(not self.db.execute('SELECT 1 FROM watches WHERE rule=?',(rule,)).fetchone(),'stale_review')
        key = secrets.token_urlsafe(18)
        self.db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,?)',(key,rule,now+delay))
        if 'initiative' in base:
            self.db.execute('INSERT INTO initiatives(id,until) VALUES(?,?)',
                            (key,now+base['initiative']['days']*initiative.DAY))
        return key

    def handle(self,op,data,*,on_change=None):
        if op=='watch.decline':
            return self.decline(data)
        if op=='watch.context':
            require(set(data)=={'text'} and type(data['text']) is str and len(data['text'].encode())<=32768,
                    'invalid_request')
            if not focus.get(self.db)['history']:
                return []
            return initiative_context.context(self.db,data['text'])
        if op=='watch.focus':
            require(not data,'invalid_request')
            return focus.get(self.db)
        if op=='watch.focus.save':
            result = focus.save(self.db,data,self.autonomy.saved)
            if not result['history']:
                with self.db:
                    initiative_context.clear(self.db)
            self.wake.set()
            return result
        if op in ('watch.interests','watch.learn','watch.rename','watch.forget'):
            with self.db:
                if op=='watch.learn' and data.get('enabled') is False:
                    focus.revoke(self.db,forget=True)
                    initiative_context.clear(self.db)
                if op=='watch.forget' and type(data.get('id')) is str:
                    focus.forget(self.db,data['id'])
                result = interests.handle(self.db,op,data)
                if op=='watch.interests' and self.hourly:
                    result['hourly']=True
            if op!='watch.interests':
                self.wake.set()
            return result
        policy = self.autonomy.saved
        if op=='watch.list':
            require(not data,'invalid_request')
            return [self.describe(row) for row in self.db.execute('SELECT * FROM watches ORDER BY rowid DESC')]
        if op not in ('watch.pause','watch.delete'):
            require(policy['mode']!='review','watch_paused')
        now = int(time.time())
        with self.db:
            if op=='watch.add':
                base = definition({k:v for k,v in data.items() if k!='initiative'})
                if 'initiative' in data:
                    base['initiative'] = initiative.validate(data['initiative'],base['url'],policy)
                key=self.insert(base,now)
                result = self.describe(self.db.execute('SELECT * FROM watches WHERE id=?',(key,)).fetchone())
            else:
                fields = {'id','revision','value'} if op=='watch.feedback' else {'id','revision'}
                require(set(data)==fields and isinstance(data['id'],str)
                        and type(data['revision']) is int,'invalid_request')
                key = data['id']
                row = self.db.execute('SELECT * FROM watches WHERE id=?',(key,)).fetchone()
                require(row and row['revision']==data['revision'],'stale_review')
                rule = json.loads(row['rule'])
                plan = rule.get('initiative')
                if rule.get('automatic') and (op=='watch.delete' or (op=='watch.feedback' and data['value']=='done')):
                    focus.suppress(self.db,key)
                if plan and op not in ('watch.pause','watch.delete'):
                    require(policy['mode']=='independent','watch_paused')
                    require(initiative.describe(self.db,key)['until']>now,'stale_review')
                if 'price' in rule:
                    require(op!='watch.feedback' or data['value']=='done','invalid_request')
                    if op=='watch.check':require(not initiative.describe(self.db,key)['pending'],'stale_review')
                if op=='watch.feedback':
                    require(plan,'invalid_request')
                    initiative.feedback(self.db,row,data['value'],now)
                    if rule.get('automatic') and data['value'] in ('more','less'):
                        focus.remember_feedback(self.db,key,data['value'])
                elif op=='watch.delete':
                    self.db.execute('DELETE FROM watches WHERE id=?',(key,))
                else:
                    if op=='watch.pause':
                        initiative.stop(self.db,key)
                        due = None
                    elif op=='watch.resume':
                        require(row['due'] is None,'stale_review')
                        if plan:
                            initiative.validate(plan,json.loads(row['rule'])['url'],policy)
                        due = daily_digest.next_poll(plan,now) if self.hourly_plan(rule) else now+rule['minutes']*60
                    else:
                        require(op=='watch.check' and row['due'] is not None and not row['running'],'stale_review')
                        due = now
                    self.db.execute('UPDATE watches SET revision=revision+1,due=?,running=0,error=NULL WHERE id=?',
                                    (due,key))
                result = True
            if on_change is not None:
                on_change()
        self.wake.set()
        return result

    def busy(self):
        return self.worker and not self.worker.done()

    def tick(self,now,idle,*,delivery_only=False):
        if self.busy():
            return 60
        db = self.db
        if self.worker and not self.worker.cancelled() and self.worker.exception() is not None:
            # A failed settlement may have followed a charge. Keep evidence, not the action.
            initiative.recover_claims(db)
            with db:db.execute("UPDATE watches SET running=0,error='interrupted' WHERE running=1")
            self.worker=None
            self.retry_at=now+60
        with db:
            if interests.drain(db):return .1
            prefs = focus.get(db)
            if prefs['history'] and not idle:
                return 1
            if prefs['history']:
                # Yield to owner requests between batches; no partial ranking can start a search.
                if interests.advance(db) or initiative_context.refresh(db,now):
                    return .1
                if prefs['endpoint']:
                    focus.reconcile(db,prefs,now)
            db.execute("""UPDATE watches SET revision=revision+1,due=NULL,running=0 WHERE due IS NOT NULL
                          AND id IN (SELECT id FROM initiatives WHERE until<=?)""",(now,))
            db.execute("""UPDATE initiatives SET pending='[]',deliver_at=NULL,investigation=NULL
                          WHERE until<=? AND (deliver_at IS NOT NULL OR investigation IS NOT NULL)""",(now,))
            if self.hourly and idle and self.autonomy.saved['mode']=='independent':
                daily_digest.align(db,prefs,now)
            daily_due=(self.daily and self.autonomy.saved['mode']=='independent' and idle
                       and daily_digest.tick(db,prefs,now))
        delay = daily_digest.delay(prefs,now) if self.daily else 60
        if self.autonomy.saved['mode']=='independent' and now>=self.retry_at:
            due = db.execute('SELECT min(deliver_at) FROM initiatives').fetchone()[0]
            if due is not None and due>now:
                delay = min(delay,due-now)
            if daily_due or (due is not None and due<=now) or (prefs['history'] and initiative_context.due(db,now,prefs)):
                if not idle:
                    return 1
                return self.start(self.deliver())
        if delivery_only:return delay
        row = db.execute("""SELECT w.*,i.investigation,i.until FROM watches w LEFT JOIN initiatives i USING(id)
                            WHERE due IS NOT NULL ORDER BY i.investigation IS NULL,due,w.rowid LIMIT 1""").fetchone()
        if not row:
            return delay
        if row['investigation'] and self.paused_until>now:
            return min(delay,self.paused_until-now)
        if not row['investigation'] and row['due'] > now:
            return min(delay,row['due']-now)
        if not idle:
            return 1
        rule = json.loads(row['rule'])
        # Reserve each slot before external work. Never reissue a claimed investigation on restart.
        with db:
            due = row['due'] if row['investigation'] else now+rule['minutes']*60
            if not row['investigation'] and self.hourly_plan(rule):
                due = daily_digest.next_poll(rule['initiative'],now)
            db.execute('UPDATE watches SET due=?,running=1,revision=revision+1 WHERE id=?',(due,row['id']))
        return self.start(self.check(row,rule))

    def start(self,work):
        self.started=time.monotonic()
        self.worker = asyncio.create_task(work)
        self.worker.add_done_callback(lambda _:self.wake.set())
        return 60

    async def deliver(self):
        try:
            require(not (await self.core('ctl.inbox',{}))['paused'],'watch_paused')
            if self.autonomy.saved['mode']=='independent':
                now = int(time.time())
                with self.db:
                    prefs = focus.get(self.db)
                    if interests.pending(self.db):return
                    if prefs['endpoint']:
                        focus.reconcile(self.db,prefs,now)
                    initiative.deliver(self.db,now)
                    if self.daily:daily_digest.finish(self.db,prefs,now)
                    if prefs['history'] and initiative_context.due(self.db,now,prefs):
                        initiative_context.tick(self.db,now,prefs)
        except (ValueError,OSError) as exc:
            self.retry_at = int(time.time())+60
            if str(exc)=='sessions_full':
                with self.db:
                    self.db.execute("""UPDATE watches SET error='sessions_full' WHERE id IN
                                     (SELECT id FROM initiatives WHERE deliver_at<=?)""",(now,))

    async def close(self):
        if self.worker:
            self.worker.cancel()
            await asyncio.gather(self.worker,return_exceptions=True)

    async def check(self,row,rule):
        key = (row['id'],row['revision']+1)
        plan = rule.get('initiative')
        automatic = rule.get('automatic',False)
        def current():
            now = int(time.time())
            if automatic and not focus.current(self.db,row['id'],rule['topic'],now):
                return False
            if plan and now>=row['until']:
                return False
            return self.db.execute('SELECT 1 FROM watches WHERE id=? AND revision=? AND running=1',key).fetchone()
        def record(result):
            latest = rule
            if automatic:
                latest = json.loads(self.db.execute('SELECT rule FROM watches WHERE id=?',(row['id'],)).fetchone()[0])
                result = focus.decide(self.db,row['id'],latest['topic'],result,split=self.hourly_plan(latest))
            now=int(time.time())
            if self.hourly_plan(latest) and result['level'] is None:
                # A critical line on a monitored page must not promote the entire batch.
                urgent,ordinary=[],[]
                for update in result['updates']:
                    (urgent if focus.URGENT.search(update['text'].split('\n',1)[0]) else ordinary).append(update)
                if urgent:
                    initiative.record(self.db,row['id'],latest,dict(level='urgent',updates=urgent),now,daily=True)
                result=dict(level='digest',updates=ordinary)
            initiative.record(self.db,row['id'],latest,result,now,daily=self.daily)

        admitted = False
        async def guarded(op,data):
            nonlocal admitted
            require(current(),'stale_review')
            if op in ('panel.charge','panel.batch'):
                require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
                if row['investigation'] and not admitted:
                    # No external effect is possible before this durable intent.
                    with self.db:
                        self.db.execute('UPDATE initiatives SET claimed=1 WHERE id=?',(row['id'],))
                    admitted = True
            value = await self.core(op,data)
            require(current(),'stale_review')
            return value
        try:
            require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
            if automatic or 'price' in rule or (plan and plan['analysis']):
                initiative.validate(plan,rule['url'],self.autonomy.saved)
                require(not self.autonomy.stale(await guarded('provider',{})),'provider_changed')
            if 'price' in rule:
                await price_watch.check(guarded,self.db,key,rule)
                return
            if row['investigation']:
                updates = json.loads(row['investigation'])
                try:
                    result = await investigate(guarded,dict(plan,select_one=automatic),updates,lines,
                                               lambda:initiative.admit(self.db))
                except ValueError as exc:
                    if str(exc)!='analysis_limit':
                        raise
                    result = dict(level=None,updates=updates,error='analysis_limit')
                require(current(),'stale_review')
                with self.db:
                    record(result)
                    self.db.execute('UPDATE watches SET running=0,error=? WHERE id=? AND revision=?',
                                    (result.get('error'),*key))
                return
            if rule['query']:
                hits = await research.search(guarded,{'endpoint':rule['url'],'query':rule['query'],'class':'public'},
                                             discover=automatic)
                if automatic:
                    hits = focus.discover(rule['topic'],hits)
                items = [(hit['title'],hit['url']) for hit in hits]
            else:
                await research.charge(guarded)
                url,mime,body = await document(rule['url'],768*1024)
                require(url==rule['url'],'invalid_source')
                items = [(line,url) for line in lines(body,mime) if line]
                require(items,'remote_failed')
            require(current(),'stale_review')
            old = json.loads(row['snapshot']) if row['snapshot'] is not None else None
            snapshot,updates = changes(rule,old,items)
            if automatic and row['sources'] is None:
                # Older releases only saw ten links. Do not announce the expanded baseline.
                updates = []
            now = int(time.time())
            with self.db:
                if automatic:
                    hosts = [focus.publisher(hit['url']) for hit in focus.diverse(hits,unique=True)[:10]]
                    self.db.execute('UPDATE watches SET sources=? WHERE id=?',(json.dumps(hosts),row['id']))
                    updates = focus.select(self.db,row['id'],rule['topic'],items,updates,plan['analysis'])
                if plan:
                    misses = self.db.execute('SELECT misses FROM initiatives WHERE id=?',(row['id'],)).fetchone()[0]
                    misses = 0 if updates or old is None else min(14,misses+1)
                    interval = min(1440,rule['minutes']*2**(misses//2))  # Back off every two quiet checks.
                    if self.daily and automatic and row['due'] is not None:
                        interval = rule['minutes']
                    due=daily_digest.next_poll(plan,now) if self.hourly_plan(rule) else now+interval*60
                    self.db.execute('UPDATE watches SET due=? WHERE id=?',(due,row['id']))
                    self.db.execute('UPDATE initiatives SET misses=?,investigation=? WHERE id=?',
                                    (misses,json.dumps(updates[:5]) if updates else None,row['id']))
                elif updates:
                    notice(self.db,rule['topic'],updates,now,watch_id=row['id'])
                self.db.execute('UPDATE watches SET snapshot=?,checked=?,running=0,error=NULL WHERE id=? AND revision=?',
                                (json.dumps(snapshot,ensure_ascii=False),now,*key))
        except (ValueError,OSError,AssertionError,RecursionError,KeyError) as exc:
            error = str(exc) if str(exc) in ('watch_paused','tool_budget','budget_exhausted','usage_pending','local_only','sessions_full','too_large','provider_changed','analysis_limit','verify_failed','analysis_failed') else 'remote_failed'
            with self.db:
                if row['investigation'] and current():
                    if error=='watch_paused' and not admitted:
                        self.paused_until = int(time.time())+60
                    elif error=='watch_paused':
                        # A read may already have run. Keep its original evidence, never repeat the call.
                        record(dict(level=None,updates=updates))
                    else:
                        self.db.execute('UPDATE initiatives SET claimed=0,investigation=NULL WHERE id=?',(row['id'],))
                elif error=='watch_paused' and not row['investigation']:
                    # Skip missed slots without shifting the schedule to the late wake-up.
                    period = 3600 if self.hourly_plan(rule) else rule['minutes']*60
                    skipped = (int(time.time())-row['due'])//period+1
                    self.db.execute('UPDATE watches SET due=? WHERE id=? AND revision=?',
                                    (row['due']+skipped*period,*key))
                self.db.execute('UPDATE watches SET running=0,error=?,checked=? WHERE id=? AND revision=?',
                                (error,int(time.time()),*key))
