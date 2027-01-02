"""Presence-aware delivery using the real gateway stores, with no network."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).parent.resolve()))
import r46_gateway as fixture
from sessions import notice

A = 'a'*32
B = 'b'*32


class Routing(fixture.Gateway):
    def pulse(self,tab=A,active=True):
        return self.bot.panel.handle('panel.presence',dict(tab=tab,active=active))

    def ack(self,item,tab=A):
        return self.bot.panel.handle('panel.received',dict(tab=tab,ticket=item['ticket']))

    async def allow(self,**changes):
        opts = dict(enabled=True,notices=True,tasks=True,notice_text=True,task_text=True,replies=True,
                    current=self.status['current'])
        await self.api('save',**dict(opts,**changes))
        self.send.return_value = 551

    def add(self,text='Changed',topic='Сводка · Orion'):
        with self.db:
            notice(self.db,topic,[dict(text=text,url='https://news.example/orion')],1234)

    async def test_morning_digest_and_urgent_without_extra_inference(self):
        import focus
        import initiative
        import json
        await self.allow()
        plan = dict(focus.DEFAULT,digest=9,offset=180)
        rule = dict(topic='Orion',initiative=focus.plan(plan,'Orion'))
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('a',1,?,1)",(json.dumps(rule),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('a',?)",(30*initiative.DAY,))
            def record(level,slug):
                updates = [dict(text=slug+' — проверьте совместимость',url='https://news.example/'+slug)]
                initiative.record(self.db,'a',rule,dict(level=level,updates=updates),2*3600)
            record('skip','irrelevant')
            record('digest','release')
            record('urgent','important')
            initiative.deliver(self.db,3*3600)
        await self.bot.flush()
        self.send.assert_not_awaited()
        for hour,slug in [(4,'important'),(6,'release')]:
            with self.db:
                initiative.deliver(self.db,hour*3600)
            self.send.return_value += 1
            await self.bot.flush()
            body = self.send.await_args.args[2]
            self.assertIn('https://news.example/'+slug,body)
            self.assertIn('совместимость',body)
            self.assertEqual('Сводка' in body,slug=='release')
            self.assertNotIn('irrelevant',body)
        await self.bot.flush()
        self.assertEqual(self.send.await_count,2)
        self.assertIn('Сводка',body)
        self.assertFalse(self.jobs.rows())

    async def test_alert_attempts_are_not_read_receipts_or_retries(self):
        await self.allow()
        self.add('private headline')
        self.send.side_effect=ValueError('telegram_rejected')
        with self.assertRaisesRegex(ValueError,'telegram_rejected'):await self.bot.flush()
        self.db.close();self.open()
        await self.bot.flush();self.send.assert_awaited_once()
        self.send.side_effect=None
        self.jobs.enqueue([('finished',dict(goal='private goal'),0,[],None)])
        self.jobs.finish(self.jobs.get('finished'),'done',progress=dict(answer='private result',tokens=1))
        await self.bot.flush();await self.bot.flush()
        items=(await self.api('status'))['deliveries']
        self.assertNotIn('private',str(items))
        self.assertEqual([(i['kind'],i['status']) for i in items],[('task','accepted'),('notice','rejected')])
        self.assertEqual(items[0]['job'],'finished')
        chat=self.sessions.get(items[1]['chat'])
        self.assertEqual(self.sessions.listing('')[0]['unread'],1)
        self.assertEqual(self.jobs.get('finished')['unread'],1)
        self.assertEqual(self.send.await_count,2)
        self.assertEqual(items[1]['seq'],chat['count'])

    async def test_only_confirmed_panel_display_consumes_one_delivery(self):
        await self.allow()
        self.assertIsNone(self.pulse())
        self.add()
        await self.bot.flush()
        self.send.assert_not_awaited()
        offer = self.pulse()
        self.assertIn('Changed',offer['text'])
        self.assertIsNone(self.pulse(B))
        self.assertFalse(self.ack(offer,B))
        self.add('Other news')
        self.assertTrue(self.ack(offer))
        self.assertFalse(self.ack(offer))
        self.pulse(A,False)
        await self.bot.flush()
        self.send.assert_not_awaited()
        self.pulse(B,False)
        await self.bot.flush()
        self.send.assert_awaited_once()
        text = self.send.await_args.args[2]
        self.assertIn('Other news',text)
        self.assertNotIn('Changed',text)
        self.assertIn('https://news.example/orion',text)
        self.db.close()
        self.open()
        await self.bot.flush()
        self.send.assert_awaited_once()

    async def test_closed_tab_and_missing_receipt_fall_back(self):
        await self.allow()
        with patch.object(self.bot.panel,'clock',return_value=100) as clock:
            self.pulse()
            self.add()
            offer = self.pulse()
            await self.bot.flush()
            self.send.assert_not_awaited()
            clock.return_value=121
            await self.bot.flush()
            self.assertFalse(self.ack(offer))
            await self.bot.flush()
            self.send.assert_awaited_once()
            self.assertIsNone(self.pulse())

    async def test_heartbeat_cannot_reoffer_an_expired_unconfirmed_preview(self):
        await self.allow()
        with patch.object(self.bot.panel,'clock',return_value=100) as clock:
            self.add()
            offer = self.pulse()
            clock.return_value=119
            self.assertIsNone(self.pulse())
            self.assertFalse(self.ack(offer))
            await self.bot.flush()
            self.send.assert_awaited_once()
            self.assertIsNone(self.pulse())

    async def test_logout_clears_all_tabs_not_telegram(self):
        await self.allow()
        self.pulse()
        self.pulse(B)
        self.add()
        self.bot.panel.clear()
        await self.bot.flush()
        self.send.assert_awaited_once()

    async def test_recheck_presence_after_network_policy(self):
        await self.allow()
        self.add()
        async def open_panel(op,args):
            self.assertEqual(op,'panel.online')
            self.pulse()
            return True
        self.bot.core = open_panel
        await self.bot.flush()
        self.send.assert_not_awaited()

    async def test_explicit_telegram_request_wins_over_panel(self):
        await self.allow()
        self.pulse()
        await self.bot.receive(fixture.update(41,'question'))
        for job in self.jobs.rows():
            self.jobs.finish(self.jobs.get(job['id']),'done',progress=dict(answer='direct',tokens=7))
        await self.bot.flush()
        self.send.assert_awaited_once_with(fixture.TOKEN,fixture.USER,'direct')
        self.assertIsNone(self.pulse())

    async def test_context_is_explicit_scoped_and_not_learned_as_owner_text(self):
        await self.allow()
        self.add('Orion update')
        await self.bot.flush()
        sent = self.send.await_args.args[2]
        self.assertIn('Orion update',sent)
        self.db.close()
        self.open()
        event = fixture.update(41,'Why?')
        event['message']['reply_to_message'] = {'message_id':551,'text':sent,'date':1234,
            'chat':dict(id=fixture.USER,type='private'),'from':dict(id=fixture.BOT['id'],is_bot=True)}
        await self.bot.receive(event)
        row = self.db.execute('SELECT text,owner_length FROM turns JOIN interest_turns USING(chat,seq) '
                              'JOIN chat_work USING(chat,seq)').fetchone()
        self.assertIn('Orion update',row[0])
        self.assertEqual(row[0][:row[1]],'Why?')
        self.assertNotIn('reply_to_message',row[0])
        self.assertTrue(all('Orion update' in j['goal'] for j in self.jobs.rows()))
        await self.api('save',enabled=False,notices=False,tasks=False,current=None)
        await self.allow()
        count = len(self.jobs.rows())
        await self.bot.receive(dict(event,update_id=42))
        self.assertEqual(len(self.jobs.rows()),count)

    async def test_no_retroactive_disclosure(self):
        self.assertFalse(any(self.status[k] for k in ('notice_text','task_text','replies')))
        await self.allow(notice_text=False,task_text=False,replies=False)
        self.add('old note')
        await self.allow()
        await self.bot.flush()
        self.send.assert_not_awaited()
        self.add('do not forward')
        await self.allow(notice_text=False)
        await self.bot.flush()
        self.assertNotIn('do not forward',str(self.send.await_args))
        for flag,mode in [('notice_text','notices'),('task_text','tasks'),('replies','enabled')]:
            with self.assertRaises(ValueError):
                await self.allow(**{mode:False,flag:True})

    async def test_only_public_final_web_answer(self):
        await self.allow()
        import cloud_chat
        data = dict(text='A public request',tier='t2',selected=cloud_chat.PUBLIC_TOOLS,background=True,
                    destination=self.status['current'],revision=self.jobs.autonomy.saved['revision'],
                    session=dict(id=None,revision=0,context=False))
        data['class']='public'
        work = await cloud_chat.enqueue(self.jobs,self.sessions,self.core,data)
        key,=work['ids']
        await self.bot.flush()
        self.send.assert_not_awaited()
        self.jobs.finish(self.jobs.get(key),'done',progress=dict(stage='work',answer='Final answer',events=[],tokens=1))
        await self.bot.flush()
        self.send.assert_awaited_once()
        self.assertIn('Final answer',self.send.await_args.args[2])
        for hidden in (dict(owner_only=True),dict(events=[dict(result='private')])):
            work = await cloud_chat.enqueue(self.jobs,self.sessions,self.core,data.copy())
            key,=work['ids']
            progress=dict(stage='work',answer='private',tokens=1,events=[])
            self.jobs.finish(self.jobs.get(key),'done',progress={**progress,**hidden})
            await self.bot.flush()
            self.assertNotIn('private',self.send.await_args.args[2])
        self.assertEqual(self.send.await_count,3)


if __name__=='__main__':
    unittest.main(verbosity=2)
