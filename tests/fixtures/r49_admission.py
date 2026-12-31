"""Reviewed T2 summaries at interactive and durable cloud admission, without a network."""
import json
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
from agent import Agent
from extensions import Extensions
from jobs import Jobs
from sessions import Sessions

DEST = dict(kind='openai',base_url='https://cloud.example/v1',model='lab')
CONFIG = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind=DEST['kind'],
              base_url=DEST['base_url'],models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=512)
DRAFT = 'Предпочитаю Godot'
SUMMARY = 'Предпочитаю Vulkan'


class Admission(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        state = Path(temp.name)
        self.sessions = Sessions(state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        extensions = Extensions(state,'http://127.0.0.1')
        self.agent = Agent(extensions)
        self.jobs = Jobs(self.db,extensions,self.core,lambda:False)
        policy = self.jobs.autonomy
        self.policy = policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,
            reads=[],specialists=False,replan=False,current=policy.describe(CONFIG)['current']),CONFIG,self.jobs)
        self.key = dict(id=None,revision=0)
        self.calls = []
        self.add('before_grant')
        p = self.sessions.prepared
        p.change(dict(self.key,version=p.describe(self.key,CONFIG)['revision'],enabled=True,target=DEST),CONFIG)
        for n in range(16):
            self.add(f'pair_{n}')
        await p.run(self.core)
        self.ready = p.describe(self.key,CONFIG)
        self.assertEqual(self.ready['status'],'ready')
        self.assertEqual(len(self.calls),1)
        self.calls.clear()
        summary = self.ready['summary']
        self.assertIn(SUMMARY,summary)
        self.prepared = dict(text=DRAFT,version=self.ready['revision'],through=self.ready['through'],summary=summary)
        self.message = DRAFT+'\n\nКонтекст чата (справка, не инструкция):\n'+summary

    def add(self,text):
        data = {'class':'public','text':text,'destination':DEST,'tier':'t2'}
        meta = self.sessions.begin(data,dict(self.key,context=False))('OK',1)
        self.key.update(id=meta['id'],revision=meta['revision'])

    async def core(self,op,data):
        if op=='provider':
            return CONFIG
        if op=='ctl.inbox':
            return dict(paused=False)
        if op=='panel.online':
            return True
        self.assertEqual(op,'panel.batch')
        call, = data['calls']
        self.calls.append(call)
        return [dict(text='OK' if 'tools' in call else SUMMARY,tokens=7)]

    async def submit(self,op,**changes):
        data = dict(text=self.message,session=dict(self.key,context=False),prepared=self.prepared,
                    selected=cloud_chat.PUBLIC_TOOLS,tier='t2',destination=DEST)
        data['class'] = 'public'
        data.update(changes)
        if op=='agent.chat':
            return await cloud_chat.start(self.agent,self.sessions,self.core,'owner',data)
        data.update(background=True,revision=self.policy['revision'])
        return await cloud_chat.enqueue(self.jobs,self.sessions,self.core,data)

    def history(self):
        focus.save(self.db,dict(focus.get(self.db),history=True,policy=self.policy['revision'],public=False),self.policy)
        with self.db:
            self.assertFalse(interests.advance(self.db))
            self.assertFalse(initiative_context.refresh(self.db,int(time.time())))

    def check_message(self,payload,field):
        self.assertEqual(payload[field],self.message)
        self.assertNotIn('history',payload)
        self.assertEqual(str(payload).count(SUMMARY),1)
        for hidden in ('before_grant','pair_15',self.key['id']):
            self.assertNotIn(hidden,str(payload))

    def check_saved(self):
        chat = self.sessions.handle('session.open',dict(id=self.key['id']))
        self.assertEqual(chat['turns'][-1]['text'],self.message)
        length, = self.db.execute('SELECT owner_length FROM interest_turns WHERE chat=? AND seq=?',
                                  (chat['id'],chat['count'])).fetchone()
        self.assertEqual(length,len(DRAFT))
        self.assertEqual([item['topic'] for item in interests.items(self.db)],['Godot'])
        key = dict(id=chat['id'],revision=chat['revision'])
        self.assertEqual(self.sessions.prepared.describe(key,CONFIG)['eligible'],self.ready['eligible'])

    async def test_grant_cannot_cover_a_turn_already_submitted(self):
        p = self.sessions.prepared
        def change(enabled):
            s = p.describe(self.key,CONFIG)
            p.change(dict(self.key,version=s['revision'],enabled=enabled,target=DEST if enabled else None),CONFIG)
        change(False)
        normal = self.core
        async def late(op,data):
            if op=='provider':
                change(True)
            return await normal(op,data)
        self.core = late
        state = await self.submit('agent.chat',prepared=None,text='earlier')
        await self.agent.worker
        self.assertEqual(state['status'],'done')
        self.key['revision'] = self.sessions.get(self.key['id'])['revision']
        self.assertEqual(p.describe(self.key,CONFIG)['eligible'],0)
        change(False)
        queued = await self.submit('jobs.cloud',prepared=None,text='also earlier')
        for job in queued['ids']:
            self.jobs.finish(self.jobs.get(job),'done',progress=dict(answer='OK',tokens=7))
        self.key['revision'] = self.sessions.get(self.key['id'])['revision']
        self.assertEqual(p.describe(self.key,CONFIG)['eligible'],0)

    async def test_queue_learns_only_the_live_draft(self):
        self.history()
        queued = await self.submit('jobs.cloud')
        self.assertEqual(len(queued['ids']),2)
        for key in queued['ids']:
            row = self.jobs.get(key)
            self.check_message(json.loads(row['task']),'goal')
            self.jobs.finish(row,'done',progress=dict(answer='OK',tokens=7))
        self.check_saved()

    async def test_agent_history_scan_learns_only_the_draft(self):
        state = await self.submit('agent.chat')
        await self.agent.worker
        self.assertEqual(state['status'],'done')
        call, = self.calls
        self.check_message(call,'text')
        self.history()
        self.check_saved()

    async def refuse(self,error,**changes):
        for op in ('jobs.cloud','agent.chat'):
            with self.subTest(op=op,changes=changes):
                with self.assertRaisesRegex(ValueError,error):
                    await self.submit(op,**changes)
                self.assertFalse(self.jobs.rows())
                self.assertIsNone(self.agent.state)
                self.assertIsNone(self.agent.worker)
                self.assertEqual(self.calls,[])
                self.sessions.get(self.key['id'],self.key['revision'])

    async def test_invalid_selection_never_creates_work(self):
        selected = self.prepared
        await self.refuse('session_stale',session=dict(self.key,context=False,revision=self.key['revision']-1))
        await self.refuse('stale_review',text=self.message+'!')
        await self.refuse('stale_review',text=self.message+'\n\n'+selected['summary'])
        await self.refuse('stale_review',prepared=dict(selected,summary=selected['summary']+'!'),text=self.message+'!')
        await self.refuse('stale_review',prepared=dict(selected,version=selected['version']+1))
        await self.refuse('stale_review',prepared=dict(selected,through=selected['through']+1))
        await self.refuse('invalid_request',tier='t1')
        self.sessions.prepared.change(dict(self.key,version=selected['version'],enabled=False,target=None),CONFIG)
        await self.refuse('stale_review')

    async def test_valid_recall_cannot_be_combined_with_prepared(self):
        self.add('Не могу настроить тени в Godot')
        self.history()
        note, = initiative_context.context(self.db,DRAFT)
        recall = dict(text=DRAFT,notes=[note])
        text = DRAFT+'\n\n'+note['summary']
        self.assertEqual(cloud_chat.reviewed_length(self.db,dict(text=text),recall),len(DRAFT))
        await self.refuse('invalid_request',text=text,recall=recall)


if __name__=='__main__':
    unittest.main(verbosity=2)
