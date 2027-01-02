"""Durable owner opt-in for the local R19 loop. One panel lock, one active slice."""
import asyncio
import copy
import json
import re
import secrets
import sqlite3
import time

import job_results
import research
from watch import Watches
from agent import Agent, encoded, identity_for
from autonomy import Autonomy
from checkpoints import pause, recover, resume
from extensions import require
from team import add_usage, code
from sessions import deliver
from plans import CITATION, Plans, advance, join_checked, prepare_turn
from job_archive import TERMINAL, archive, reserve
from plan_tools import tool_stage, verify_terminal
from experience import evidence, reflect, suggest
from specialists import REFERENCE, Specialists, current

READ_ONLY = ('watch.health','watch.focus','watch.interests','watch.list','watch.badge',
             'jobs.badge', 'jobs.list', 'jobs.archive', 'jobs.open', 'jobs.result', 'jobs.profiles', 'jobs.evidence')
SUMMARY = 'id,revision,goal,status,at,parents,unread,tokens,error,updated'


def summary(row):
    value = dict(row)
    if value.pop('is_research',False):
        value['research'] = True
    value['after'] = json.loads(value.pop('parents'))
    value['unread'] = bool(value['unread'])
    return value


class Jobs:
    def __init__(self, db, extensions, core, idle):
        self.db = db
        self.core = core
        self.idle = idle
        extensions.search_db = db
        # A detached review never borrows or evicts the interactive owner's tickets.
        self.extensions = copy.copy(extensions)
        self.extensions.pending = {}
        self.wake = asyncio.Event()
        self.lanes = []
        self.last_lane = object()
        self.prepared = self.preparing = None
        self.prepare_after = 0
        self.owner_waiting = False
        self.delivery_turn = False
        self.last_pass = self.heartbeat = self.failures = 0
        self.current = self.worker = self.scheduler = self.runner = None
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS owner_modules(name TEXT PRIMARY KEY, steps TEXT NOT NULL UNIQUE);
            CREATE TABLE IF NOT EXISTS agent_jobs(
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, goal TEXT NOT NULL,
                status TEXT NOT NULL, at INTEGER NOT NULL, parents TEXT NOT NULL,
                unread INTEGER NOT NULL, tokens INTEGER NOT NULL, error TEXT, updated INTEGER NOT NULL,
                task TEXT NOT NULL, progress TEXT NOT NULL, expires INTEGER, phase TEXT);
        """)
        if 'archive' not in {r[1] for r in db.execute('PRAGMA table_info(agent_jobs)')}:
            db.execute('ALTER TABLE agent_jobs ADD COLUMN archive INTEGER NOT NULL DEFAULT 0')
        db.execute('CREATE INDEX IF NOT EXISTS job_pages ON agent_jobs(archive)')
        db.execute('CREATE INDEX IF NOT EXISTS job_unread ON agent_jobs(unread)')
        db.execute('CREATE INDEX IF NOT EXISTS job_status ON agent_jobs(status)')
        self.specialists = Specialists(db)
        self.plans = Plans(self.specialists,self.extensions)
        self.autonomy = Autonomy(db,self.extensions.project)
        self.watches = Watches(db,self.wake,core,self.autonomy)
        self.wave = set()
        self.lookups = {}
        for row in db.execute("SELECT * FROM agent_jobs WHERE status='queued' AND json_extract(task,'$.lookup')=1").fetchall():
            self.finish(row,'failed','stale_review')
        # An interrupted tool turn stays terminal, even between two model calls.
        for row in db.execute("SELECT * FROM agent_jobs WHERE archive=0 AND status='running'").fetchall():
            if row['phase']=='stopping':
                self.finish(row,'cancelled')
            else:
                reason = 'uncertain_result' if row['phase']=='tool' else 'agent_interrupted'
                self.finish(row,'failed',reason)

    async def start(self, app):
        self.scheduler = asyncio.create_task(self.schedule())

    async def close(self, app):
        self.scheduler.cancel()
        await self.watches.close()
        await asyncio.gather(self.scheduler, return_exceptions=True)
        if self.worker:
            self.worker.cancel()
            await asyncio.gather(self.worker, return_exceptions=True)

    def active(self):
        return self.current is not None

    def rows(self, page=0):
        rows = []
        for row in self.db.execute(f"""SELECT {SUMMARY},json_extract(task,'$.research') AS is_research,metadata
                FROM agent_jobs j LEFT JOIN assignments ON job=id WHERE archive=? ORDER BY j.rowid DESC""",(page,)):
            value = summary(row)
            meta = value.pop('metadata')
            value['specialist'] = json.loads(meta) if meta else None
            rows.append(value)
        return rows

    def has_dependents(self, identity):
        return self.db.execute('SELECT 1 FROM agent_jobs,json_each(parents) WHERE value=?',
                               (identity,)).fetchone() is not None

    def get(self, identity):
        require(type(identity) is str, 'invalid_request')
        row = self.db.execute('SELECT * FROM agent_jobs WHERE id=?', (identity,)).fetchone()
        require(row, 'stale_review')
        return row

    async def add(self, data, owner_core):
        require(set(data)=={'task','background','at','after','count','interval'}
                and data['background'] is True, 'invalid_background')
        task, after = data['task'], data['after']
        require(type(task) is dict and type(task.get('destination')) is dict
                and task['destination'].get('kind')=='local' and type(task.get('selected')) is list,
                'invalid_background')
        require(len(encoded(task)) <= 65536, 'too_large')
        for item in task['selected']:
            require(type(item) is dict and ('project' in item or
                    (item.get('builtin')=='memory' and type(item.get('host')) is str
                     and re.fullmatch(r'[a-zA-Z0-9._-]{1,128}', item['host']))), 'invalid_background')
        at, count, interval = data['at'], data['count'], data['interval']
        now = int(time.time())
        require(type(at) is int and (at == 0 or at >= now-60) and type(count) is int and 1<=count<=12
                and type(interval) is int and (interval==0 if count==1 else 60<=interval<=2592000)
                and (at or now)+(count-1)*interval <= now+90*86400, 'invalid_schedule')
        require(type(after) is list and len(after)<=8 and all(type(i) is str for i in after)
                and len(set(after))==len(after), 'invalid_dependency')
        await Agent(self.extensions).prepare(owner_core, None, task)
        return self.enqueue([(secrets.token_urlsafe(18),task,(at or now)+i*interval,after,None)
                             for i in range(count)])

    def enqueue(self, entries, chat=None):
        with self.db:
            reserve(self.db,len(entries))
            now = int(time.time())
            for identity, task, at, after, assignment in entries:
                for parent in after:
                    require(self.db.execute('SELECT 1 FROM agent_jobs WHERE id=?',(parent,)).fetchone(),
                            'invalid_dependency')
                initial = {'stage':assignment[1]['stage'],'tokens':0} if assignment and assignment[0].get('plan') else {}
                if task.get('research'):
                    initial = dict(stage='read',sources=[],tokens=0)
                if assignment and assignment[0].get('checkpoints'):
                    initial['checkpoint'] = assignment[1].pop('checkpoint')
                self.db.execute("""INSERT INTO agent_jobs
                    (id,revision,goal,status,at,parents,unread,tokens,updated,task,progress)
                    VALUES (?,1,?,'queued',?,?,0,0,?,?,?)""",
                    (identity,task['goal'],at,json.dumps(after),now,encoded(task).decode(),json.dumps(initial)))
                if assignment:
                    self.specialists.attach(identity,*assignment)
            if chat:
                # Commit the chat turn last: creation and queue insertion share one transaction.
                meta = chat()
        self.wake.set()
        if chat:
            return meta
        rows = {row['id']:row for row in self.rows()}
        return [rows[entry[0]] for entry in entries]

    def finish(self, row, status, error=None, progress=None, at=None, *, lookup=None):
        if status=='failed' and row['phase']=='model':
            saved = progress or json.loads(row['progress'])
            if error!='stale_review' and recover(row,saved,error):
                status, error, progress = 'checkpoint', None, saved
        with self.db:
            changed = self.db.execute("""UPDATE agent_jobs SET status=?,error=?,at=?,revision=revision+1,
                updated=?,unread=?,progress=?,tokens=?,phase=NULL WHERE id=? AND revision=?""",
                (status,error,at if at is not None else row['at'],int(time.time()),status!='queued' and lookup is None,
                 encoded(progress).decode() if progress else row['progress'],
                 progress['tokens'] if progress else row['tokens'],row['id'],row['revision']))
            require(changed.rowcount==1,'stale_review')
            if status in ('done','failed') and progress and progress.get('owner_only'):
                # Settle the linked chat atomically, before a reviewer or coordinator can claim the result.
                self.db.execute("""UPDATE agent_jobs SET status='cancelled',revision=revision+1,updated=?
                    WHERE status='queued' AND id IN (
                        SELECT value FROM chat_work w,json_each(w.jobs)
                        WHERE json_extract(w.jobs,'$[0]')=? AND key>0)""",
                    (int(time.time()),row['id']))
            if status in TERMINAL:
                deliver(self.db,row['id'],lookup)
                self.lookups.pop(row['id'],None)
        self.wake.set()

    def claim(self, row, decision=None, progress=None):
        require(not self.active(), 'busy')
        now = int(time.time())
        with self.db:
            changed = self.db.execute("""UPDATE agent_jobs SET status='running',revision=revision+1,
                updated=?,unread=0,expires=coalesce(expires,?),phase='prepare',progress=?
                WHERE id=? AND revision=? AND status IN ('queued','review','share') AND (expires IS NULL OR expires>?)""",
                (now,now+900,encoded(progress).decode() if progress else row['progress'],row['id'],row['revision'],now))
            require(changed.rowcount==1, 'stale_review')
        self.current = row['id']
        self.runner = Agent(self.extensions)
        self.worker = asyncio.create_task(self.run(self.get(row['id']), decision))
        self.runner.worker = self.worker
        self.worker.add_done_callback(self.release)  # Also runs if cancelled before its first await.

    def release(self, worker):
        self.delivery_turn = True
        self.wave.clear()
        self.worker = self.current = self.runner = None
        self.wake.set()

    async def prepare_context(self):
        try:
            await self.prepared.run(self.core,yield_to_owner=lambda:self.owner_waiting)
        finally:
            self.preparing = None

    def health(self):
        now=time.monotonic()
        alive=self.scheduler is not None and not self.scheduler.done()
        # Idle passes sleep at most 60s. A worker can take longer than one pass.
        stalled=self.watches.busy() and now-self.watches.started>900
        healthy=bool(alive and self.last_pass and not self.failures and not stalled and now-self.heartbeat<120)
        return dict(healthy=healthy,last_pass=self.last_pass,retrying=bool(self.failures and alive))

    async def schedule(self):
        while True:
            try:
                await self.schedule_loop()
            except sqlite3.Error:
                # Retry the scheduling decision, never the claimed job or paid request.
                self.failures+=1
                await asyncio.sleep(min(60,2**min(self.failures-1,6)))

    async def schedule_loop(self):
        while True:
            self.wake.clear()
            now = int(time.time())
            delay = 60  # Recheck wall-clock changes, including while idle.
            for row in self.db.execute("SELECT id,expires FROM agent_jobs WHERE archive=0 AND status IN ('review','share')").fetchall():
                if row['expires'] <= now:
                    self.finish(self.get(row['id']),'failed','agent_expired')
                else:
                    delay = min(delay,row['expires']-now)
            if not self.active() and not self.watches.busy():
                # FIFO within each ready lane, round robin between specialists and ordinary work.
                ready = {}
                queued = self.db.execute("""SELECT j.*,a.specialist,a.metadata FROM agent_jobs j
                    LEFT JOIN assignments a ON a.job=j.id WHERE archive=0 AND status='queued' ORDER BY at,j.rowid""")
                for row in queued.fetchall():
                    parents = [self.db.execute('SELECT status FROM agent_jobs WHERE id=?',(key,)).fetchone()[0]
                               for key in json.loads(row['parents'])]
                    if any(s in ('failed','cancelled','blocked') for s in parents):
                        self.finish(row,'blocked','dependency_failed')
                        continue
                    if row['at'] > now:
                        delay = min(delay,row['at']-now)
                        continue
                    if all(s=='done' for s in parents):
                        if row['metadata'] and json.loads(row['metadata']).get('checkpoints'):
                            progress = json.loads(row['progress'])
                            if pause(progress,'planned'):
                                self.finish(row,'checkpoint',progress=progress)
                                continue
                        ready.setdefault(row['specialist'],row)
                if ready and self.idle() and self.delivery_turn:
                    self.watches.tick(now,True,delivery_only=True)
                    self.delivery_turn=False
                if ready and self.idle() and not self.watches.busy():
                    self.lanes = [key for key in self.lanes if key in ready]
                    for key in ready:
                        if key not in self.lanes and key != self.last_lane:
                            self.lanes.append(key)
                    if self.last_lane in ready:
                        self.lanes.append(self.last_lane)
                    self.last_lane = self.lanes.pop(0)
                    first = ready[self.last_lane]
                    meta = json.loads(first['metadata'] or '{}')
                    if json.loads(first['task']).get('research'):
                        self.claim_wave([first],investigation=True)
                    elif meta.get('plan') and not tool_stage(first):
                        peers = [r for key,r in ready.items() if key!=self.last_lane and r['metadata']
                                 and json.loads(r['metadata'])['chain']==meta['chain'] and not tool_stage(r)]
                        self.claim_wave([first]+peers[:3])
                    else:
                        self.claim(first)
                elif ready:
                    delay = 1
            idle = not self.active() and self.idle()
            delay = min(delay,self.watches.tick(now,idle))
            if self.prepared and not self.watches.busy() and self.prepared.pending():
                if idle and now>=self.prepare_after:
                    # Share the existing background slot; a paused workspace must not spin.
                    self.prepare_after = now+60
                    self.owner_waiting = False
                    self.watches.start(self.prepare_context())
                    self.preparing = self.watches.worker
                else:
                    delay = min(delay,max(1,self.prepare_after-now))
            self.heartbeat=time.monotonic()
            self.last_pass=int(time.time())
            self.failures=0
            try:
                await asyncio.wait_for(self.wake.wait(), delay)
            except TimeoutError:
                pass

    def claim_wave(self, rows, investigation=False):
        # Commit before the next page request or metered model batch.
        phase = 'page' if investigation and json.loads(rows[0]['progress'])['stage']=='read' else 'model'
        with self.db:
            for row in rows:
                changed = self.db.execute("""UPDATE agent_jobs SET status='running',phase=?,
                    revision=revision+1,updated=?,unread=0 WHERE id=? AND revision=? AND status='queued'""",
                    (phase,int(time.time()),row['id'],row['revision']))
                require(changed.rowcount==1,'stale_review')
        self.current = rows[0]['id']
        self.wave = {row['id'] for row in rows}
        claimed = [self.get(row['id']) for row in rows]
        self.worker = asyncio.create_task(self.investigate(claimed[0]) if investigation else self.run_wave(claimed))
        self.worker.add_done_callback(self.release)

    async def investigate(self, row):
        def stopping():
            return self.get(row['id'])['phase']=='stopping'
        task, progress = json.loads(row['task']), json.loads(row['progress'])
        if stopping():
            return self.finish(row,'cancelled')
        error = None
        try:
            if row['phase']=='page':
                status = await research.read(self.core,task,progress,stopping)
            else:
                status = await research.compare(self.core,task,progress)
        except (ValueError,OSError) as exc:
            status = 'failed'
            error = str(exc) if str(exc) in ('insufficient_sources','invalid_evidence') else code(exc)
        if stopping():
            progress.pop('answer',None)
            progress.pop('findings',None)
            status,error = 'cancelled',None
        self.finish(row,status,error,progress)

    async def run_wave(self, rows):
        calls, pending = [], []
        config = None
        for row in rows:
            if self.get(row['id'])['phase']=='stopping':
                self.finish(row,'cancelled')
                continue
            try:
                details = self.specialists.details(row,self.get)
                if 'autonomy' in details['specialist']:
                    if config is None:
                        config = await self.core('provider',{})
                    self.autonomy.check(details['specialist'],config)
                    if self.get(row['id'])['phase']=='stopping':
                        self.finish(row,'cancelled')
                        continue
                calls.append(prepare_turn(row,details,self.get))
                pending.append(row)
            except (ValueError,OSError) as exc:
                if self.get(row['id'])['phase']=='stopping':
                    self.finish(row,'cancelled')
                else:
                    self.finish(row,'failed',code(exc))
        if not calls:
            return
        try:
            replies = await self.core('panel.batch',dict(calls=calls))
        except (ValueError,OSError) as exc:
            replies = [{'error':code(exc)} for row in pending]
        for row, reply in zip(pending,replies,strict=True):
            progress = json.loads(row['progress'])
            add_usage(progress, reply)
            if self.get(row['id'])['phase']=='stopping':
                self.finish(row,'cancelled',progress=progress)
                continue
            try:
                if progress['stage']=='join':
                    status = join_checked(progress,reply,row,self.get)
                else:
                    status = advance(progress,reply)
            except ValueError as exc:
                reason = str(exc) if str(exc) in ('revision_failed','missing_evidence') else code(exc)
                self.finish(row,'failed',reason,progress)
            else:
                self.finish(row,status,progress=progress)

    def cancel_pending(self, ids):
        for key in ids:
            if key in self.wave or key==self.current:
                self.db.execute("UPDATE agent_jobs SET phase='stopping' WHERE id=? AND status='running'",(key,))
            else:
                self.db.execute("""UPDATE agent_jobs SET status='cancelled',revision=revision+1,
                    unread=1,updated=? WHERE id=? AND status IN ('queued','review','share','checkpoint')""",(int(time.time()),key))
            deliver(self.db,key)
            self.lookups.pop(key,None)

    async def stop_plan(self, ids):
        with self.db:
            self.cancel_pending(ids)
        if self.current in ids and self.runner:
            await self.stop_runner(self.get(self.current))
        self.wake.set()

    async def stop_runner(self, row):
        require(row['id']==self.current,'stale_review')
        if self.runner.state:
            # R19 settles an outstanding inference but blocks subsequent steps.
            self.runner.stop()
        else:
            self.worker.cancel()
            await asyncio.gather(self.worker,return_exceptions=True)
            if self.get(row['id'])['status']=='running':
                self.finish(row,'cancelled')

    async def run(self, row, decision):
        agent = self.runner
        task = json.loads(row['task'])
        progress = json.loads(row['progress'])
        async def core(op, data):
            if op in ('panel.batch','panel.charge'):
                # Commit intent before either metered boundary. No ticket is durable.
                agent.check_time()
                with self.db:
                    self.db.execute('UPDATE agent_jobs SET phase=?,tokens=? WHERE id=?',
                                    ('tool' if op=='panel.charge' else 'model',agent.state['tokens'],row['id']))
            return await self.core(op, data)

        try:
            if task.get('lookup'):
                execute=self.lookups.pop(row['id'],None)
                if not execute:return self.finish(row,'failed','stale_review')
                try:
                    result=await execute()
                except (ValueError,OSError) as exc:
                    error=str(exc) if str(exc) in ('tool_budget','local_only','watch_paused','stale_review','agent_expired') else 'search_failed'
                    return self.finish(row,'failed',error)
                outcome=result[0].get('outcome','evidence')
                error=None if outcome=='evidence' else outcome
                return self.finish(row,'failed' if error else 'done',error,lookup=result)
            details = self.specialists.details(row,self.get)
            planned = tool_stage(row)
            if planned:
                # Bind R19 to the same task and checked parents as a text-only worker.
                task.pop('role')
                work = prepare_turn(row,details,self.get)
                task['goal'] = work['text']
                config = await core('provider',{})
                if self.get(row['id'])['phase']=='stopping':
                    return self.finish(row,'cancelled')
                if 'autonomy' in details['specialist']:
                    scope = self.autonomy.check(details['specialist'],config)
                    if details['specialist'].get('cloud'):
                        agent.cloud_work = True
                    elif 'auto_reads' in details['brief']:
                        agent.read_policy = scope
                await agent.prepare(core,row['id'],task,config=config)
            else:
                await agent.prepare(core,row['id'],task,**details)
            agent.state.update(progress, id=row['id'], status='running')
            if agent.cloud_work:
                agent.state['search_grant'] = details['brief'].get('search_grant')
                agent.owner_goal = row['goal']
            agent.deadline = time.monotonic() + min(900, row['expires']-time.time())
            agent.check_time()
            catalog = self.extensions.catalog(agent.selected) if agent.selected else {}
            for event in agent.state['events']:
                item = catalog[event['name']][1]
                args = json.loads(event['arguments'])
                agent.seen.add(identity_for(item,args))
                if 'shared' in event:
                    agent.observations.append(dict(name=event['name'],arguments=args,result=event['shared']))
            if decision == 'approve':
                event = agent.state['events'][-1]
                review = await self.extensions.propose(core, row['id'], catalog[event['name']][1],
                                                       json.loads(event['arguments']), purpose='agent.approve')
                ticket = review.pop('ticket')
                require(all(event[k]==v for k,v in review.items()), 'stale_review')
                agent.state['ticket'] = ticket
            await agent.run(core,decision=='approve')
            agent.invalidate()
            state = agent.state
            if state['status']=='cancelled' and state.get('notice')=='uncertain_result':
                state.update(status='failed',error='uncertain_result')
            if planned:
                verify_terminal(state)
            progress.update({k:state[k] for k in ('events','answer','tokens')})
            if state.get('estimated'):
                progress['estimated'] = True
            status = state['status']
            if agent.cloud_work and state.get('owner_only') and (status=='done' or state.get('search_miss')):
                progress['owner_only'] = True
                if details['brief'].get('search_channel'):progress['search_channel']=1
            elif planned and status=='done':
                # Only a self-contained answer from a single cloud worker is already final.
                if agent.cloud_work and details['specialist']['total']==1 and not progress['events']:
                    if CITATION.search(progress['answer']):
                        progress.pop('answer')
                        return self.finish(row,'failed','missing_evidence',progress)
                else:
                    status = advance(progress,dict(text=progress.pop('answer')))
            self.finish(row,status,state.get('error'),progress)
        except asyncio.CancelledError:
            self.finish(row,'cancelled')
            raise
        except (ValueError, KeyError, TypeError, OSError) as exc:
            reason = str(exc) if str(exc) in ('agent_expired','project_offline') else code(exc)
            self.finish(row,'failed',reason if reason!='team_failed' else 'agent_failed',progress if 'tokens' in progress else None)
        finally:
            self.extensions.pending.clear()

    async def handle(self, op, data, owner_core, session=None):
        if op=='watch.health':
            require(not data,'invalid_request')
            return self.health()
        if op=='watch.badge':
            require(not data or (set(data)=={'chat'} and type(data['chat']) is str and len(data['chat'])<=64),
                    'invalid_request')
            pending = [dict(row) for row in self.db.execute(
                'SELECT chat,max(seq) AS seq FROM watch_notices WHERE unread=1 GROUP BY chat')]
            if not data:
                return pending
            active = self.db.execute('SELECT revision FROM chats WHERE id=?',(data['chat'],)).fetchone()
            return dict(pending=pending,revision=active[0] if active else None)
        if op.startswith('watch.'):
            if (op=='watch.add' and 'initiative' in data) or (op=='watch.focus.save' and data.get('endpoint')):
                require(not self.autonomy.stale(await owner_core('provider',{})),'stale_review')
            return self.watches.handle(op,data)
        if op=='jobs.search':
            return await research.search(owner_core,data)
        if op=='jobs.research':
            task = await research.prepare(owner_core,data)
            return self.enqueue([(secrets.token_urlsafe(18),task,int(time.time()),[],None)])
        if op=='jobs.suggest':
            return await suggest(owner_core,data)
        if op=='jobs.plan':
            return await self.plans.propose(data,owner_core,session)
        if op=='jobs.launch':
            return self.enqueue(await self.plans.launch(data,owner_core,session))
        if op=='jobs.profiles':
            require(not data,'invalid_request')
            return self.specialists.profiles()
        if op in ('jobs.profile.save','jobs.profile.delete'):
            return self.specialists.edit(data,op=='jobs.profile.delete')
        if op=='jobs.assign':
            config = await owner_core('provider',{})
            return self.enqueue(self.specialists.prepare(data,config,self.get))
        if op=='jobs.add':
            return await self.add(data, owner_core)
        if op=='jobs.archive':
            return archive(self.db,self.rows,data)
        if op in ('jobs.list','jobs.badge'):
            require(not data,'invalid_request')
            if op=='jobs.badge':
                return self.db.execute('SELECT count(*) FROM agent_jobs WHERE unread=1').fetchone()[0]
            return self.rows()
        row = self.get(data.get('id'))
        status = row['status']
        if op in ('jobs.evidence','jobs.reflect'):
            require(status in TERMINAL and 'revision' in data,'stale_review')
            current(row,data)
            if op=='jobs.evidence':
                require(set(data)==REFERENCE,'invalid_request')
                return evidence(row,self.specialists.details(row,self.get),lambda:self.rows(row['archive']))
            return await reflect(owner_core,data,status)
        if op=='jobs.result':
            return job_results.result(row,data)
        if op=='jobs.open':
            require(set(data)=={'id'},'invalid_request')
            meta = {k:row[k] for k in SUMMARY.split(',')}
            progress = json.loads(row['progress'])
            progress.pop('draft',None)
            if status in TERMINAL:
                job_results.preview(progress)
            return {'events':[],'answer':'',**json.loads(row['task']),**progress,
                    **summary(meta),**self.specialists.details(row,self.get),'archive':row['archive'],
                    'referenced':bool(row['archive']) and self.has_dependents(row['id'])}
        if op=='jobs.resume':
            progress, at = resume(row,data)
            if progress['checkpoint']['history'][-1]['reason']=='usage_pending':
                health = await owner_core('ctl.system',{})
                current(self.get(row['id']),data)
                require(health['pending']==0,'usage_pending')
            self.finish(row,'queued',progress=progress,at=at)
            return True
        keys = {'id','revision','text','class'} if op=='jobs.share' else {'id','revision'}
        require(set(data)==keys and type(data['revision']) is int and data['revision']==row['revision'], 'stale_review')
        if op=='jobs.stop_plan':
            meta = self.specialists.details(row,self.get)['specialist']
            require(meta and meta.get('plan'),'invalid_plan')
            await self.stop_plan([r['id'] for r in self.rows() if r['specialist']
                            and r['specialist']['chain']==meta['chain']])
        elif op=='jobs.ack':
            with self.db:
                self.db.execute('UPDATE agent_jobs SET unread=0 WHERE id=?',(row['id'],))
        elif op=='jobs.delete':
            require(status in TERMINAL,'stale_review')
            require(not self.db.execute('SELECT 1 FROM chat_work,json_each(jobs) WHERE value=?',(row['id'],)).fetchone(),
                    'job_referenced')
            require(not self.has_dependents(row['id']),'job_referenced')
            with self.db:
                self.db.execute('DELETE FROM agent_jobs WHERE id=?',(row['id'],))
        elif op in ('jobs.cancel','jobs.reject'):
            require(status not in TERMINAL and (op=='jobs.cancel' or status=='review'),'stale_review')
            if row['id'] in self.wave:
                await self.stop_plan([row['id']])
            elif status=='running':
                await self.stop_runner(row)
            else:
                self.finish(row,'cancelled')
        elif op in ('jobs.approve','jobs.share'):
            require(status==('review' if op=='jobs.approve' else 'share'),'stale_review')
            progress = None
            if op=='jobs.share':
                require(data['class']=='public','public_required')
                meta = self.specialists.details(row,self.get)['specialist']
                if meta and meta.get('cloud'):
                    self.autonomy.check(meta,await owner_core('provider',{}))
                progress = json.loads(row['progress'])
                agent = Agent(self.extensions)
                agent.state = progress
                agent.observations = [dict(name=e['name'],arguments=json.loads(e['arguments']),result=e['shared'])
                                      for e in progress['events'] if 'shared' in e]
                agent.observation(data['text'])
            self.claim(row,'approve' if op=='jobs.approve' else 'share',progress)
        else:
            raise ValueError('invalid_request')
        return True
