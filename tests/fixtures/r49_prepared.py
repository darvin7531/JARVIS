"""Prepared history never rewrites the transcript or grants disclosure by itself."""
import asyncio
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from sessions import Sessions

DEST = dict(kind='openai',base_url='https://cloud.example/v1',model='lab')
CONFIG = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind=DEST['kind'],
              base_url=DEST['base_url'],models={'t2':'lab'},max_output=512)


class Preparation(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()
        self.key = dict(id=None,revision=0)
        self.calls = []

    def open(self):
        self.sessions = Sessions(self.state)
        self.addCleanup(self.sessions.db.close)

    def add(self,text,**extra):
        data = dict(text=text,destination=DEST,tier='t2')
        data.update(extra)
        data['class'] = 'public'
        commit = self.sessions.begin(data,dict(self.key,context=False))
        meta = commit('Ответ на '+text,17)
        self.key.update(id=meta['id'],revision=meta['revision'])

    async def test_local_prefix_survives_restart_and_keeps_fresh_tail(self):
        for i in range(24):
            self.add(f'Проверить src/view{i}.rs')
        data = dict(text='Продолжай',destination=dict(DEST,kind='local'))
        data['class'] = 'public'
        self.sessions.begin(data,dict(self.key,context=True))
        self.assertIn('Сводка',str(data['history']))
        self.assertEqual(data['history'][-1]['text'],'Проверить src/view23.rs')
        self.assertLessEqual(len(data['history']),16)
        self.sessions.db.close()
        self.open()
        state = self.sessions.prepared.describe(self.key,CONFIG)
        self.assertFalse(state['enabled'])
        self.assertEqual(state['status'],'local')
        self.assertGreater(state['through'],0)
        self.assertLess(state['through'],24)
        self.assertEqual(len(self.sessions.handle('session.open',{'id':self.key['id']})['turns']),24)


    def setting(self,enabled=True):
        p = self.sessions.prepared
        version = p.describe(self.key,CONFIG)['revision']
        return p.change(dict(self.key,version=version,enabled=enabled,target=DEST if enabled else None),CONFIG)

    def fill(self):
        self.add('old-private')
        self.setting()
        self.add('other-tier',tier='t1')
        for n in range(16):
            self.add(f'public-{n:02d}')

    async def core(self,op,data):
        if op=='provider':
            return CONFIG
        if op=='ctl.inbox':
            return dict(paused=False)
        if op=='panel.online':
            return True
        self.assertEqual(op,'panel.batch')
        call, = data['calls']
        self.assertEqual(call['destination'],DEST)
        self.assertNotIn('tools',call)
        self.calls.append(call['text'])
        return [dict(text='Согласовано: запуск в июне.',tokens=21,input_tokens=17)]

    async def test_append_during_generation_and_no_replay(self):
        self.fill()
        p = self.sessions.prepared
        arrived,release = asyncio.Event(),asyncio.Event()
        async def hold(op,data):
            if op=='panel.batch':
                arrived.set()
                await release.wait()
            return await self.core(op,data)
        worker = asyncio.create_task(p.run(hold))
        await asyncio.wait_for(arrived.wait(),3)
        self.add('new-tail')
        self.assertFalse(p.pending())
        release.set()
        await worker
        self.assertEqual(len(self.calls),1)
        self.assertIn('public-00',self.calls[0])
        for denied in ('old-private','other-tier','public-15','new-tail'):
            self.assertNotIn(denied,self.calls[0])
        state = p.describe(self.key,CONFIG)
        self.assertEqual((state['status'],state['tokens']),('ready',21))
        self.assertIn('июне',state['summary'])
        self.sessions.db.close()
        self.open()
        p = self.sessions.prepared
        self.assertEqual(state,p.describe(self.key,CONFIG))
        self.assertFalse(p.pending())
        self.assertEqual(self.sessions.handle('session.open',{'id':self.key['id']})['turns'][-1]['text'],'new-tail')

    async def test_revocation_tracks_grant_even_if_chat_advanced(self):
        self.fill()
        p = self.sessions.prepared
        old = dict(self.key,version=p.describe(self.key,CONFIG)['revision'],enabled=False,target=None)
        self.add('later')
        self.assertFalse(p.change(old,None)['enabled'])
        self.assertFalse(p.pending())
        self.setting()
        with self.assertRaisesRegex(ValueError,'stale_review'):
            p.change(old,None)

    async def test_input_pressure_must_come_from_newly_eligible_turns(self):
        self.add('start')
        def large():
            data = {'class':'public','text':'T2','destination':DEST,'tier':'t2'}
            meta = self.sessions.begin(data,dict(self.key,context=False))('answer',9001,input_tokens=9000)
            self.key['revision'] = meta['revision']
        large()
        self.setting()
        p = self.sessions.prepared
        for n in range(7):
            self.add(f'small-{n}')
        self.assertFalse(p.pending())
        large()
        self.assertTrue(p.pending())
        await p.run(self.core)
        self.add('next')
        self.assertFalse(p.pending())

    async def test_revocation_at_preflight_and_after_dispatch(self):
        for stage in ('provider','panel.batch'):
            self.key = dict(id=None,revision=0)
            self.fill()
            async def stop(op,data):
                if op==stage:
                    self.setting(False)
                return await self.core(op,data)
            await self.sessions.prepared.run(stop)
            state = self.sessions.prepared.describe(self.key,CONFIG)
            self.assertFalse(state['enabled'])
            self.assertNotIn('июне',state['summary'])
            self.assertEqual(len(self.calls),int(stage=='panel.batch'))

    async def test_ambiguous_dispatch_is_not_replayed(self):
        self.fill()
        async def interrupted(op,data):
            if op=='panel.batch':
                raise asyncio.CancelledError()
            return await self.core(op,data)
        with self.assertRaises(asyncio.CancelledError):
            await self.sessions.prepared.run(interrupted)
        self.assertEqual(self.sessions.prepared.describe(self.key,CONFIG)['status'],'failed')
        # A hard stop can leave the durable intent before the exception handler.
        with self.sessions.db as db:
            db.execute("UPDATE prepared_context SET status='running' WHERE chat=?",(self.key['id'],))
        self.sessions.db.close()
        self.open()
        p = self.sessions.prepared
        self.assertFalse(p.pending())
        self.assertEqual(p.describe(self.key,CONFIG)['status'],'failed')

    async def test_second_slice_reuses_first_without_resending_old_pairs(self):
        self.fill()
        p = self.sessions.prepared
        await p.run(self.core)
        for n in range(10):
            self.add(f'next-{n:02d}')
        await p.run(self.core)
        self.assertEqual(len(self.calls),2)
        self.assertIn('июне',self.calls[1])
        # The previous summary retains the original goal; no old pair is replayed as a new record.
        payload = json.loads(self.calls[1].split('\n',1)[1])
        self.assertIn('public-00',payload['previous'])
        self.assertNotIn('public-00',str(payload['pairs']))
        self.assertNotIn('public-04',self.calls[1])
        self.assertIn('public-15',self.calls[1])
        self.assertNotIn('next-09',self.calls[1])
        state = p.describe(self.key,CONFIG)
        self.assertEqual(state['tokens'],42)
        self.assertFalse(p.pending())

    async def test_one_large_tail_does_not_trigger_a_wave_per_message(self):
        self.add('old')
        self.setting()
        for n in range(6):
            self.add(f'first-{n}')
        self.add('я'*9000)
        p = self.sessions.prepared
        self.assertTrue(p.pending())
        await p.run(self.core,yield_to_owner=lambda:True)
        self.assertFalse(self.calls)
        self.assertTrue(p.pending())
        await p.run(self.core)
        self.add('one short turn')
        self.assertEqual(len(self.calls),1)
        self.assertFalse(p.pending())

    async def test_wrong_recipient_and_paused_workspace_never_dispatch(self):
        self.fill()
        p = self.sessions.prepared
        async def paused(op,data):
            if op=='ctl.inbox':
                return {'paused':True}
            return await self.core(op,data)
        await p.run(paused)
        self.assertTrue(p.pending())
        async def drift(op,data):
            if op=='provider':
                return dict(CONFIG,models={'t2':'different'})
            return await self.core(op,data)
        await p.run(drift)
        self.assertEqual(self.calls,[])
        self.assertFalse(p.pending())
        self.assertEqual(p.describe(self.key,CONFIG)['status'],'stale')

    async def test_mutated_source_invalidates_grant_and_result(self):
        self.fill()
        async def edit(op,data):
            if op=='panel.batch':
                with self.sessions.db as db:
                    db.execute("UPDATE turns SET reply='changed' WHERE chat=? AND seq=3",(self.key['id'],))
            return await self.core(op,data)
        await self.sessions.prepared.run(edit)
        state = self.sessions.prepared.describe(self.key,CONFIG)
        self.assertNotEqual(state['status'],'ready')
        self.assertFalse(self.sessions.prepared.pending())
        self.sessions.handle('session.delete',self.key)
        self.assertFalse(self.sessions.db.execute('SELECT 1 FROM prepared_context').fetchone())


if __name__=='__main__':
    unittest.main(verbosity=2)
