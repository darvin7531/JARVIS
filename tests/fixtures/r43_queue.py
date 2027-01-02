"""Durable queue pressure from independent chat turns; no network or model."""
import asyncio
from pathlib import Path
import sys
import tempfile
import time
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import cloud_chat
import focus
import initiative_context
import interests
from extensions import Extensions
from jobs import Jobs, READ_ONLY
from sessions import Sessions


class Queue(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()

    def open(self):
        self.sessions = Sessions(self.state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.jobs = Jobs(self.db,Extensions(self.state,'http://127.0.0.1'),None,lambda:False)

    async def api(self,op,**data):
        return await self.jobs.handle('jobs.'+op,data,None)

    def entry(self,key,*after):
        return (key,dict(goal=key),int(time.time()),list(after),None)

    async def test_scheduler_recovers_after_claim_without_repeating_the_action(self):
        import sqlite3
        from unittest.mock import patch
        calls=[];restored=asyncio.Event();tick=self.jobs.watches.tick
        def fail_once(now,idle):
            if not calls:
                calls.append('locked')
                raise sqlite3.OperationalError('database is locked')
            restored.set()
            return tick(now,idle)
        async def run(row,decision):
            calls.append(row['id'])
            self.jobs.finish(row,'done',progress=dict(answer='ok',tokens=1))
        self.jobs.idle=lambda:True
        self.jobs.run=run;self.jobs.watches.tick=fail_once
        self.jobs.enqueue([self.entry('once')])
        await self.jobs.start(None)
        try:
            await asyncio.sleep(0)
            self.assertFalse(self.jobs.scheduler.done(),'a temporary lock killed the scheduler')
            self.assertFalse(self.jobs.health()['healthy'])
            await asyncio.wait_for(restored.wait(),4)
            self.assertEqual(calls,['locked','once'])
            state=await self.jobs.handle('watch.health',{},None)
            self.assertTrue(state['healthy']);self.assertGreater(state['last_pass'],0)
            self.assertEqual(self.jobs.get('once')['status'],'done')
            with patch('jobs.time.monotonic',return_value=time.monotonic()+180):
                self.assertFalse(self.jobs.health()['healthy'])
        finally:
            await self.jobs.close(None)
        self.assertFalse(self.jobs.health()['healthy'])

    async def test_overdue_digest_gets_a_turn_between_ready_jobs(self):
        import json
        import initiative
        order=[];finished=asyncio.Event();now=int(time.time())
        self.jobs.autonomy.saved=dict(self.jobs.autonomy.saved,mode='independent')
        self.jobs.idle=lambda:True
        async def core(op,args):
            self.assertEqual(op,'ctl.inbox');order.append('digest');return dict(paused=False)
        self.jobs.watches.core=core
        self.jobs.enqueue([self.entry('first'),self.entry('second')])
        async def run(row,decision):
            order.append(row['id'])
            if row['id']=='first':
                rule=dict(topic='Atlas',initiative=focus.plan(focus.DEFAULT,'Atlas'))
                with self.db:
                    self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('a',1,?,?)",(json.dumps(rule),now+3600))
                    self.db.execute("INSERT INTO initiatives(id,until) VALUES('a',?)",(now+86400,))
                    item=dict(text='One finding',url='https://news.example/one',due=now-1,urgent=False)
                    initiative.save_queue(self.db,'a',[item],0)
            else:finished.set()
            self.jobs.finish(row,'done',progress=dict(answer='ok',tokens=1))
        self.jobs.run=run
        await self.jobs.start(None)
        try:
            await asyncio.wait_for(finished.wait(),3)
            self.assertEqual(order,['first','digest','second'])
            self.assertEqual(self.db.execute('SELECT reply FROM turns').fetchall()[0][0],'One finding')
        finally:await self.jobs.close(None)

    async def test_failed_watch_settlement_keeps_evidence_not_a_second_claim(self):
        import sqlite3
        watches=self.jobs.watches;now=int(time.time())
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due,running) VALUES('a',1,'{}',?,1)",(now+3600,))
            self.db.execute("INSERT INTO initiatives(id,until,investigation,claimed) VALUES('a',?,?,1)",
                            (now+7200,'[{"text":"evidence"}]'))
        async def fail():raise sqlite3.OperationalError('cannot commit after charge')
        watches.start(fail());await asyncio.sleep(0)
        watches.tick(now,True)
        self.assertEqual(tuple(self.db.execute('SELECT claimed,investigation,notes FROM initiatives').fetchone()),
                         (0,None,'["evidence"]'))
        self.assertEqual(tuple(self.db.execute('SELECT running,error FROM watches').fetchone()),(0,'interrupted'))
        self.assertFalse(watches.busy())

    async def test_saved_turns(self):
        config = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                      base_url='https://cloud.example',models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=256)
        async def provider(op,data):
            self.assertEqual(op,'provider')
            return config
        policy = self.jobs.autonomy
        chat = None
        answers, ids = [], []
        event = dict(name='memory',status='sent',result='private audit',shared='excerpt')
        for reviewer in (True,False):
            saved = policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,
                reads=[],specialists=reviewer,replan=False,current=policy.describe(config)['current']),config,self.jobs)
            for _ in range(35):
                goal = 'message '+str(len(answers))
                session = dict(id=chat,revision=self.sessions.get(chat)['revision'] if chat else 0,context=False)
                data = dict(text=goal,session=session,selected=cloud_chat.PUBLIC_TOOLS,background=True,
                            revision=saved['revision'],tier='t2',destination=dict(kind='openai',model='lab',base_url=config['base_url']))
                data['class'] = 'public'
                queued = await cloud_chat.enqueue(self.jobs,self.sessions,provider,data)
                chat = queued['session']['id']
                chain = queued['ids']
                self.assertEqual(len(chain),3 if reviewer else 1)
                ids.extend(chain)
                answers.append('answer '+goal)
                for key in chain:
                    self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer=answers[-1],events=[event],tokens=7))
                live = await self.api('list')
                self.assertLessEqual(len(live),64)
                self.assertTrue(set(chain)<={j['id'] for j in live})
        self.db.close()
        self.open()
        turns = self.sessions.handle('session.open',dict(id=chat))['turns']
        self.assertEqual([turn['reply'] for turn in turns],answers)
        self.assertEqual([turn['tokens'] for turn in turns],[21]*35+[7]*35)
        self.assertNotIn('private audit',str(turns))
        self.assertIn('jobs.archive',READ_ONLY)
        archived = []
        page = await self.api('archive')
        while True:
            self.assertTrue(0<len(page['items'])<=24)
            self.assertNotIn('private audit',str(page))
            keys = {item['id'] for item in page['items']}
            for item in page['items']:
                self.assertTrue(set(item['after'])<=keys)
                archived.append(item['id'])
            if not page['older']:
                break
            page = await self.api('archive',page=page['older'])
        self.assertCountEqual(archived+[j['id'] for j in await self.api('list')],ids)
        self.assertIn(ids[0],archived)
        first = await self.api('open',id=ids[0])
        self.assertEqual(first['events'],[event])
        self.assertEqual(first['answer'],answers[0])
        self.assertEqual(first['specialist']['position'],1)
        final = await self.api('open',id=ids[2])
        summary = await self.api('evidence',id=ids[2],revision=final['revision'])
        self.assertIn('Рецензент',summary['summary'])
        self.assertEqual(await self.api('badge'),len(ids))
        await self.api('ack',id=first['id'],revision=first['revision'])
        self.assertEqual(await self.api('badge'),len(ids)-1)
        with self.assertRaisesRegex(ValueError,'job_referenced'):
            await self.api('delete',id=ids[0],revision=first['revision'])
        for invalid in (True,-1,2**63):
            with self.assertRaisesRegex(ValueError,'invalid_request'):
                await self.api('archive',page=invalid)

    async def test_saved_chat_usage_pending(self):
        config = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                      base_url='https://cloud.example',models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=256)
        pending = 1
        async def core(op,data):
            if op=='provider':
                return config
            if op=='ctl.system':
                return dict(pending=pending)
            self.assertEqual(op,'panel.batch')
            return [dict(error='usage_pending')]
        self.jobs.core = core
        policy = self.jobs.autonomy
        saved = policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,
            reads=[],specialists=False,replan=False,current=policy.describe(config)['current']),config,self.jobs)
        data = dict(text='prompt',session=dict(id=None,revision=0,context=False),selected=cloud_chat.PUBLIC_TOOLS,
                    background=True,revision=saved['revision'],tier='t2',
                    destination=dict(kind='openai',model='lab',base_url=config['base_url']))
        data['class'] = 'public'

        with self.subTest(stage='work'):
            queued = await cloud_chat.enqueue(self.jobs,self.sessions,core,data.copy())
            work, = queued['ids']
            self.jobs.claim(self.jobs.get(work))
            await self.jobs.worker
            self.assertEqual(self.jobs.get(work)['error'],'usage_pending')
            turn, = self.sessions.handle('session.open',dict(id=queued['session']['id']))['turns']
            self.assertNotIn('jobs',turn)
            self.assertIn('Система',turn['reply'])
            self.assertIn('Не повторяйте запрос',turn['reply'])
            self.assertNotIn('usage_pending',turn['reply'])

        with self.subTest(stage='join'):
            enabled=policy.save(dict(revision=saved['revision'],mode='independent',limit=2,
                reads=[],specialists=True,replan=False,current=policy.describe(config)['current']),config,self.jobs)
            data['revision']=enabled['revision']
            queued = await cloud_chat.enqueue(self.jobs,self.sessions,core,data.copy())
            work, review, join = queued['ids']
            for key in (work,review):
                self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer='part',tokens=3))
            self.jobs.claim_wave([self.jobs.get(join)])
            await self.jobs.worker
            paused = await self.api('open',id=join)
            self.assertEqual(paused['status'],'checkpoint')
            self.assertEqual(paused['checkpoint']['history'][-1]['reason'],'usage_pending')
            args = dict(id=join,revision=paused['revision'],background=True,note='',at=0)
            args['class'] = 'public'
            with self.assertRaisesRegex(ValueError,'usage_pending'):
                await self.jobs.handle('jobs.resume',args,core)
            self.assertEqual(await self.api('open',id=join),paused)
            pending = 0
            await self.jobs.handle('jobs.resume',args,core)
            self.assertEqual(self.jobs.get(join)['status'],'queued')

    async def test_unfinished_chat_stays_together(self):
        save = self.sessions.begin({'class':'public','text':'prompt','destination':{'model':'lab'}},
                                   dict(id=None,revision=0,context=False))
        meta = self.jobs.enqueue([self.entry('work'),self.entry('join','work')],
                                 chat=lambda:save('',1,['work','join']))
        self.jobs.finish(self.jobs.get('work'),'done',progress=dict(answer='part',tokens=3))
        self.jobs.enqueue([self.entry(str(i)) for i in range(62)])
        with self.assertRaisesRegex(ValueError,'queue_full'):
            self.jobs.enqueue([self.entry('extra')])
        self.jobs.finish(self.jobs.get('0'),'done',progress=dict(answer='other',tokens=1))
        self.jobs.enqueue([self.entry('extra')])
        self.assertEqual([j['id'] for j in (await self.api('archive'))['items']],['0'])
        self.jobs.finish(self.jobs.get('join'),'done',progress=dict(answer='final',tokens=5))
        turn, = self.sessions.handle('session.open',dict(id=meta['id']))['turns']
        self.assertEqual((turn['reply'],turn['tokens']),('final',9))

    async def test_pending_and_rollback(self):
        self.jobs.enqueue([self.entry(str(i)) for i in range(64)])
        with self.db:
            for i,status in enumerate(('review','share','checkpoint','running')):
                self.db.execute('UPDATE agent_jobs SET status=?,expires=?,phase=? WHERE id=?',
                                (status,int(time.time())+600,'tool' if i==3 else None,str(i)))
        with self.assertRaisesRegex(ValueError,'queue_full'):
            self.jobs.enqueue([self.entry('extra')])
        self.db.close()
        self.open()
        unknown = self.jobs.get('3')
        self.assertEqual((unknown['status'],unknown['error']),('failed','uncertain_result'))
        baseline = await self.api('list')
        with self.assertRaisesRegex(ValueError,'queue_full'):
            self.jobs.enqueue([self.entry('a'),self.entry('b')])
        self.assertEqual(await self.api('list'),baseline)
        def stale():
            raise ValueError('session_stale')
        with self.assertRaisesRegex(ValueError,'session_stale'):
            self.jobs.enqueue([self.entry('a')],chat=stale)
        self.assertEqual(await self.api('list'),baseline)
        self.jobs.enqueue([self.entry('child','3')])
        self.assertEqual(len(await self.api('list')),64)
        self.assertEqual([self.jobs.get(str(i))['status'] for i in range(3)],['review','share','checkpoint'])
        with self.assertRaisesRegex(ValueError,'stale_review'):
            self.jobs.claim(self.jobs.get('3'))
        await self.jobs.start(None)
        try:
            await asyncio.sleep(0)  # One scheduler pass; idle=False prevents dispatch.
            self.assertEqual(self.jobs.get('child')['status'],'blocked')
        finally:
            await self.jobs.close(None)
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.api('approve',id='3',revision=unknown['revision'])
        self.assertEqual(self.jobs.get('3')['error'],'uncertain_result')
        self.assertEqual(self.jobs.get('3')['revision'],unknown['revision'])

    async def test_future_repeats_block_across_unrelated_schedule_after_restart(self):
        at = int(time.time())+86400
        parent, = self.jobs.enqueue([self.entry('parent')])
        self.jobs.enqueue([(key,dict(goal=key),at+offset,['parent'],None)
                           for key,offset in [('early',0),('late',120)]])
        await self.api('cancel',id='parent',revision=parent['revision'])
        self.jobs.enqueue([(str(i),dict(goal=str(i)),at+60,[],None) for i in range(62)])
        self.db.close()
        self.open()
        self.assertTrue((await self.api('open',id='parent'))['archive'])
        await self.jobs.start(None)
        try:
            await asyncio.sleep(0)
            for key in ('early','late'):
                job = await self.api('open',id=key)
                self.assertEqual((job['status'],job['error']),('blocked','dependency_failed'),key)
        finally:
            await self.jobs.close(None)
        self.jobs.enqueue([self.entry('a'),self.entry('b')])
        self.assertEqual(len(await self.api('list')),64)

    def test_reopened_chat_matches_only_the_original_draft(self):
        policy = self.jobs.autonomy.saved
        focus.save(self.db,dict(focus.get(self.db),history=True,policy=policy['revision'],public=False),policy)
        session = dict(id=None,revision=0,context=False)

        def say(text,recall=None):
            data = {'class':'public','text':text,'destination':dict(model='lab')}
            length = cloud_chat.reviewed_length(self.db,data,recall)
            return self.sessions.begin(data,session,owner_length=length)('OK',1)['id']

        source = say('Не могу включить Vulkan в Godot')
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,int(time.time())))
        original = 'Продолжим работу с Godot'
        chosen, = initiative_context.context(self.db,original)
        message = original+'\n\n'+chosen['summary']
        chat = say(message,dict(text=original,notes=[chosen]))
        unrelated = say('Предпочитаю Vulkan')
        control = say('Предпочитаю Godot для прототипов')
        self.sessions.handle('session.delete',dict(id=source,revision=self.sessions.get(source)['revision']))
        self.db.close()
        self.open()
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,int(time.time())))
        self.assertEqual([n['chat'] for n in initiative_context.context(self.db,'Vulkan')],[unrelated])
        turn, = self.sessions.handle('session.open',dict(id=chat))['turns']
        self.jobs.watches.relate(turn,chat)
        self.assertEqual(turn['text'],message)
        self.assertEqual([n['chat'] for n in turn['related']],[control])

    async def test_only_reviewed_memory_enters_the_cloud_plan(self):
        config = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                      base_url='https://cloud.example',models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=256)
        async def provider(op,data):
            self.assertEqual(op,'provider')
            return config
        policy = self.jobs.autonomy
        saved = policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,
            reads=[],specialists=False,replan=False,current=policy.describe(config)['current']),config,self.jobs)
        focus.save(self.db,dict(focus.get(self.db),history=True,policy=saved['revision'],public=False),saved)
        session = dict(id=None,revision=0,context=False)
        for statement in ('Предпочитаю Godot для прототипов','Не могу настроить тени в Godot'):
            self.sessions.begin({'class':'public','text':statement,'destination':dict(model='local')},session)('OK',1)
        with self.db:
            self.assertFalse(interests.advance(self.db))
            self.assertFalse(initiative_context.refresh(self.db,int(time.time())))
        original = 'Продолжим работу с Godot'
        notes = initiative_context.context(self.db,original)
        self.assertEqual(len(notes),2)
        chosen, = [item for item in notes if 'настроить тени' in item['summary']]
        message = original+'\n\n'+chosen['summary']
        data = dict(text=message,session=session,selected=cloud_chat.PUBLIC_TOOLS,background=True,
                    revision=saved['revision'],tier='t2',destination=dict(kind='openai',model='lab',base_url=config['base_url']),
                    recall=dict(text=original,notes=[chosen]))
        data['class'] = 'public'
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await cloud_chat.enqueue(self.jobs,self.sessions,provider,dict(data,text=message+'!'))
        self.assertFalse(await self.api('list'))
        queued = await cloud_chat.enqueue(self.jobs,self.sessions,provider,data.copy())
        for key in queued['ids']:
            row = self.jobs.get(key)
            self.assertNotIn('прототипов',row['task'])
            self.assertNotIn(chosen['chat'],row['task'])
        self.assertEqual(self.jobs.get(queued['ids'][0])['goal'],message)
        with self.db:
            initiative_context.refresh(self.db,int(time.time()))
        self.sessions.handle('session.delete',dict(id=chosen['chat'],revision=self.sessions.get(chosen['chat'])['revision']))
        with self.db:
            initiative_context.refresh(self.db,int(time.time()))
        self.assertFalse(any('настроить тени' in item['summary'] for item in initiative_context.context(self.db,original)))
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await cloud_chat.enqueue(self.jobs,self.sessions,provider,data.copy())
        self.assertEqual(len(await self.api('list')),len(queued['ids']))

if __name__=='__main__':
    unittest.main(verbosity=2)
