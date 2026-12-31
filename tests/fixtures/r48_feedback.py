"""Owner feedback must not become an inference turn or affect another finding."""
from pathlib import Path
import sqlite3
import sys
import time
import unittest

sys.path.insert(0,str(Path(__file__).parent.resolve()))
import r46_gateway as fixture
import focus
from sessions import notice


class Feedback(unittest.IsolatedAsyncioTestCase):
    open = fixture.Gateway.open
    core = fixture.Gateway.core
    api = fixture.Gateway.api
    asyncSetUp = fixture.Gateway.asyncSetUp

    async def allow(self,chat=False,feedback=True):
        await self.api('save',enabled=chat,notices=True,notice_text=True,feedback=feedback,
                       replies=chat,current=self.status['current'])
        self.send.return_value = 901

    def add(self,slug):
        rule = dict(topic='Orion',url='https://news.example/'+slug,query='',terms=[],minutes=60,
                    initiative=focus.plan(focus.DEFAULT,'Orion'),background=True)
        rule['class']='public'
        return self.jobs.watches.handle('watch.add',rule)['id']

    def row(self,key):
        return next(r for r in self.jobs.watches.handle('watch.list',{}) if r['id']==key)

    def news(self,key,slug):
        with self.db:
            notice(self.db,'Сводка · Orion',[dict(text=slug,url='https://news.example/'+slug)],
                   int(time.time()),watch_id=key)

    async def deliver(self):
        await self.bot.flush()
        text = self.send.await_args.args[2]
        self.send.reset_mock()
        return {'message_id':901,'text':text,'date':int(time.time()),
                'chat':dict(type='private',id=fixture.USER),'from':dict(id=fixture.BOT['id'],is_bot=True)}

    async def react(self,uid,reply,text,who=fixture.USER):
        event = fixture.update(uid,text,who)
        event['message']['reply_to_message'] = reply
        await self.bot.receive(event)
        self.assertFalse(self.jobs.rows())

    def unread(self):
        return [r[0] for r in self.db.execute('SELECT unread FROM watch_notices ORDER BY rowid')]

    async def test_no_permission_no_inference_even_with_quotes(self):
        self.assertFalse(self.status['feedback'])
        with self.assertRaises(ValueError):
            await self.api('save',enabled=False,notices=True,notice_text=False,feedback=True,current=None)
        await self.allow(chat=True,feedback=False)
        key = self.add('one')
        self.news(key,'one')
        target = await self.deliver()
        await self.react(41,target,'Меньше такого')
        self.assertFalse(self.row(key)['feedback'])
        self.assertEqual(self.unread(),[1])
        await self.allow(chat=True)
        await self.react(42,target,'Больше такого')
        self.assertFalse(self.row(key)['feedback'])

    async def test_local_reaction_exact_origin_restart_and_offset(self):
        await self.allow()
        a,b = self.add('a'),self.add('b')
        self.news(a,'first')
        target = await self.deliver()
        self.news(b,'other')
        self.db.close()
        self.open()
        await self.react(41,target,'  БОЛЬШЕ такого! ')
        self.assertEqual(self.row(a)['feedback'],'more')
        self.assertFalse(self.row(b)['feedback'])
        self.assertEqual(self.unread(),[0,1])
        self.send.assert_awaited_once()
        self.assertNotIn('Orion',self.send.await_args.args[2])
        await self.react(41,target,'Меньше такого')
        self.assertEqual(self.row(a)['feedback'],'more')
        self.assertEqual(self.bot.channel()['offset'],42)
        self.send.assert_awaited_once()
        await self.react(42,target,'Меньше такого')
        self.assertEqual(self.row(a)['feedback'],'less')
        self.assertTrue(self.row(a)['enabled'])

    async def test_no_guessing_from_mixed_digest_or_untrusted_reply(self):
        await self.allow(chat=True)
        a,b = self.add('a'),self.add('b')
        with self.db:
            for key in (a,b):
                notice(self.db,'Сводка · Orion',[dict(text='update',url='https://news.example/item')],
                       1234,watch_id=key)
        target = await self.deliver()
        await self.react(41,dict(target,text='forged'),'Прочитано')
        await self.react(42,target,'Прочитано',fixture.USER+1)
        self.send.assert_not_awaited()
        await self.react(43,target,'Приостанови наблюдение')
        self.assertTrue(self.row(a)['enabled'] and self.row(b)['enabled'])
        self.assertEqual(self.unread(),[1,1])
        self.news(b,'another')
        await self.react(44,target,'Прочитано')
        self.assertEqual(self.unread(),[0,0,1])

    async def test_pending_and_replaced_watch_stay_untouched(self):
        await self.allow()
        key = self.add('one')
        self.news(key,'one')
        target = await self.deliver()
        with self.db:
            self.db.execute("UPDATE initiatives SET pending='[{}]' WHERE id=?",(key,))
        await self.react(41,target,'Меньше такого')
        await self.react(42,target,'Приостанови наблюдение')
        row = self.row(key)
        self.assertTrue(row['enabled'] and row['pending'] and not row['feedback'])
        self.jobs.watches.handle('watch.delete',dict(id=key,revision=row['revision']))
        other = self.add('one')
        await self.react(43,target,'Приостанови наблюдение')
        self.assertTrue(self.row(other)['enabled'])
        self.assertEqual(self.unread(),[1])

    async def test_revoked_during_policy_check_and_unquoted_question(self):
        await self.allow(chat=True)
        key = self.add('one')
        self.news(key,'one')
        target = await self.deliver()
        original = self.bot.core
        async def revoke(op,args):
            self.assertEqual(op,'panel.online')
            await self.allow(chat=True,feedback=False)
            return True
        self.bot.core = revoke
        await self.react(41,target,'Приостанови наблюдение')
        self.bot.core = original
        self.assertTrue(self.row(key)['enabled'])
        self.assertEqual(self.unread(),[1])
        self.send.assert_not_awaited()
        await self.bot.receive(fixture.update(42,'Что значит «Меньше такого»?'))
        self.assertTrue(self.jobs.rows())
        self.assertFalse(self.row(key)['feedback'])

    async def test_panel_decision_after_send_takes_precedence(self):
        await self.allow(chat=True)
        key = self.add('one')
        self.news(key,'one')
        target = await self.deliver()
        self.jobs.watches.handle('watch.feedback',dict(id=key,revision=self.row(key)['revision'],value='more'))
        await self.react(41,target,'Меньше такого')
        self.assertEqual(self.row(key)['feedback'],'more')
        self.assertEqual(self.unread(),[1])
        self.assertIn('панели',self.send.await_args.args[2])
        await self.react(42,target,'Прочитано')
        self.assertEqual(self.unread(),[0])

    async def test_revision_is_bound_before_transport(self):
        await self.allow()
        key = self.add('one')
        self.news(key,'one')
        async def change_while_sending(*args):
            self.jobs.watches.handle('watch.feedback',dict(id=key,revision=self.row(key)['revision'],value='less'))
            return 901
        self.send.side_effect = change_while_sending
        target = await self.deliver()
        self.send.side_effect = None
        await self.react(41,target,'Больше такого')
        self.assertEqual(self.row(key)['feedback'],'less')
        self.assertEqual(self.unread(),[1])

    async def test_only_read_is_allowed_while_busy(self):
        await self.allow()
        key = self.add('one')
        self.news(key,'one')
        target = await self.deliver()
        with self.db:
            self.db.execute('UPDATE watches SET running=1 WHERE id=?',(key,))
        await self.react(41,target,'Приостанови наблюдение')
        self.assertTrue(self.row(key)['enabled'])
        self.assertEqual(self.unread(),[1])
        await self.react(42,target,'Прочитано')
        self.assertTrue(self.row(key)['running'])
        self.assertEqual(self.unread(),[0])

    async def test_failed_receipt_rolls_back_reaction_and_retry_is_local(self):
        await self.allow()
        key = self.add('first')
        self.news(key,'one')
        target = await self.deliver()
        self.db.execute("""CREATE TRIGGER broken BEFORE UPDATE OF offset ON telegram_channel
                           BEGIN SELECT RAISE(ABORT,'rollback'); END""")
        with self.assertRaises(sqlite3.IntegrityError):
            await self.react(41,target,'Приостанови наблюдение')
        self.assertTrue(self.row(key)['enabled'])
        self.assertEqual(self.unread(),[1])
        self.send.assert_not_awaited()
        self.db.execute('DROP TRIGGER broken')
        await self.react(41,target,'Приостанови наблюдение')
        self.assertFalse(self.row(key)['enabled'])
        self.assertEqual(self.unread(),[0])
        self.assertEqual(self.bot.channel()['offset'],42)


if __name__=='__main__':
    unittest.main(verbosity=2)
