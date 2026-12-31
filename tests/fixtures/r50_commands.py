"""No inference or internet outside the fixture; exercise the real owner gateway."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parent))
import r46_gateway
import guide


class Commands(unittest.IsolatedAsyncioTestCase):
    open = r46_gateway.Gateway.open
    core = r46_gateway.Gateway.core
    api = r46_gateway.Gateway.api
    asyncSetUp = r46_gateway.Gateway.asyncSetUp

    async def call(self,op,owner='owner',**data):
        async def core(name,args):
            if name=='panel.batch':
                self.assertEqual(len(args['calls']),1)
                self.assertNotIn('private-input',str(args))
                self.batches+=1
                return [dict(text=json.dumps(self.plan),tokens=7)]
            if name=='ctl.inbox':return dict(paused=False)
            if name=='panel.charge':
                self.charges+=1
                return True
            return await self.core(name,args)
        return await guide.handle('guide.'+op,data,self.jobs,self.bot,self.jobs.extensions,core,owner)

    async def local(self,text):
        return await self.call('local',text=text,session={})

    async def test_weather_failure_is_not_module_permission(self):
        self.batches=self.charges=0
        self.assertIn('город',(await self.local('Узнай погоду'))['reply'])
        result=await self.local('Какая сейчас погода в Москве?')
        self.assertIn('wttr.in',result['reply'])
        self.assertEqual(self.charges,0)
        with patch('owner_commands.forecast',side_effect=ValueError('bad')):
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.call('lookup','other',ticket=result['lookup'])
            failed=await self.call('lookup',ticket=result['lookup'])
            self.assertNotIn('ticket',failed)
            self.assertIn('Не удалось',failed['reply'])
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.call('lookup',ticket=result['lookup'])
        self.assertEqual((self.charges,self.batches),(1,0))
        self.assertEqual(self.db.execute('SELECT count(*) FROM owner_modules').fetchone()[0],0)

    async def test_one_off_web_search_is_reviewed_and_never_becomes_a_module(self):
        import focus
        self.charges=self.batches=0
        with self.db:
            focus.store(self.db,dict(focus.get(self.db),endpoint='https://news.example/search'))
        with patch('research.post',return_value='{"results":[]}') as post:
            preview=await self.local('Найди в интернете расписание музеев Казани')
            self.assertIn('news.example',preview['reply'])
            post.assert_not_awaited()
            result=await self.call('lookup',ticket=preview['lookup'])
            self.assertIn('не нашлось',result['reply'])
            self.assertEqual(post.await_args.args[1],{'q':'расписание музеев Казани','format':'json'})
            again=await self.local('Найди в интернете расписание музеев Казани')
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('lookup',ticket=again['lookup'])
            self.assertNotIn('lookup',await self.local('Найди в интернете пароль от почты'))
            self.assertEqual(post.await_count,1)
        self.assertEqual((self.charges,self.batches),(1,0))
        self.assertEqual(self.db.execute('SELECT count(*) FROM owner_modules').fetchone()[0],0)

    async def test_bound_telegram_weather_and_local_math_no_cloud(self):
        self.charges=0
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                self.charges+=1
                return True
            return await self.core(op,args)
        self.bot.core=checked
        with patch('owner_commands.forecast',return_value='Казань: +3°C') as fetch:
            for i,text in enumerate(('Посчитай 23-5','Погода в Казани','Погода в Казани через wttr.in'),41):
                event=r46_gateway.update(i,text)
                await self.bot.receive(event)
                await self.bot.receive(event)
            self.assertEqual(self.send.await_count,3)
            self.assertEqual(self.send.await_args_list[0].args[2],'18')
            self.assertIn('wttr.in',self.send.await_args_list[1].args[2])
            self.assertIn('+3°C',self.send.await_args.args[2])
            fetch.assert_awaited_once_with('Казани')
            self.assertEqual(self.charges,1)
            self.assertFalse(self.jobs.rows())

    async def test_weather_site_returns_only_short_plain_measurement(self):
        from contextlib import asynccontextmanager
        import owner_commands
        import mcp_remote
        from unittest.mock import MagicMock
        @asynccontextmanager
        async def session(url,headers):
            self.assertEqual(url,'https://wttr.in/New+York')
            self.assertEqual(headers,{'Accept':'text/plain'})
            yield client,url
        client=MagicMock()
        with patch.object(mcp_remote,'_session',session),patch.object(mcp_remote,'_check'),patch.object(mcp_remote,'_read') as read:
            read.return_value='New York: ☀ +19°C 8km/h\n'.encode()
            self.assertIn('+19°C',await owner_commands.forecast('New York'))
            self.assertFalse(client.get.call_args.kwargs['allow_redirects'])
            read.return_value=b'<html>Access denied</html>'
            with self.assertRaises(ValueError):await owner_commands.forecast('New York')

    async def test_one_off_steps_keep_input_local_and_in_order(self):
        self.batches=self.charges=0
        for command,expected in (
            ('Убери дубли и отсортируй строки: Я\nА\nЯ','А\nЯ'),
            ('Отсортируй строки, затем удали повторы: Я\nА\nЯ','А\nЯ'),
            ('Удали дубликаты и посчитай строки: Я\nА\nЯ','2'),
            ('Убери дубли и отсортируй строки:\nЯ\n/модуль private-input: а\nЯ','/модуль private-input: а\nЯ'),
        ):
            self.assertEqual(await self.local(command),dict(reply=expected))
        for malformed in ('Убери дубли и разошли: private-input','Убери дубли и отсортируй строки:'):
            self.assertIn('Не удалось',(await self.local(malformed) or {}).get('reply',''))
        self.assertIsNone(await self.local('Объясни, как убрать дубликаты'))
        self.assertEqual((self.charges,self.batches),(0,0))
        self.assertFalse(self.db.execute('SELECT 1 FROM owner_modules').fetchone())
        self.assertFalse(self.jobs.rows())

    async def test_known_steps_review_locally_and_reuse_without_drafting(self):
        self.batches=0
        self.plan=dict(steps=['dedupe','sort'])
        text='/модуль список: убери дубли и отсортируй строки'
        self.assertIn('Уже умею',(await self.local('/модуль порядок: отсортируй строки') or {}).get('reply',''))
        first=await self.local(text)
        self.assertIn('ticket',first or {})
        self.assertFalse(self.db.execute('SELECT 1 FROM owner_modules').fetchone())
        self.assertNotIn('ticket',await self.call('module',text=text,public=True,destination=self.status['current']))
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.call('remove',ticket=first['ticket'])
        second=await self.local(text)
        await self.call('apply',ticket=second['ticket'])
        duplicate=await self.local(text.replace('список','копия'))
        self.assertNotIn('ticket',duplicate)
        self.assertIn('/запусти список',duplicate['reply'])
        self.assertEqual(self.batches,0)

    async def test_telegram_reuses_but_never_manages_local_steps(self):
        with self.db:
            self.db.execute('INSERT INTO owner_modules VALUES(?,?)',('список',json.dumps(['dedupe','sort'])))
        with patch('telegram.cloud_chat.enqueue') as cloud:
            for i,text in enumerate(('/модули','/запусти список: Я\nА\nЯ','Убери дубли и отсортируй строки: Б\nА\nБ',
                                     '/запусти нет: private-input','/модуль новый: создай','/удали модуль список'),41):
                event=r46_gateway.update(i,text)
                await self.bot.receive(event)
                await self.bot.receive(event)
            before=self.send.await_count
            await self.bot.receive(r46_gateway.update(50,'/модули',who=r46_gateway.USER+1))
            await self.bot.receive(r46_gateway.update(51,'/start'))
            self.assertEqual(self.send.await_count,before)
            cloud.assert_not_awaited()
        replies=[call.args[2] for call in self.send.await_args_list]
        self.assertGreaterEqual(len(replies),4)
        self.assertIn('список:',replies[0])
        self.assertEqual(replies[1:3],['А\nЯ','А\nБ'])
        self.assertIn('не найден',replies[3])
        self.assertNotIn('private-input',str(replies))
        self.assertEqual([r[0] for r in self.db.execute('SELECT name FROM owner_modules')],['список'])
        self.assertFalse(self.jobs.rows())

    async def test_owner_only_local_pipeline_and_restart(self):
        self.batches=0
        self.assertEqual((await self.local('Посчитай (2+3)*4'))['reply'],'20')
        self.assertEqual((await self.local('Переведи 2 км в м'))['reply'],'2000 м')
        self.assertIsNone(await self.local('Доброе утро'))
        spec=dict(text='Упорядочи уникальные строки',destination=self.status['current'],public=True)
        with self.assertRaises(ValueError):await self.call('ask',**spec,module=True)
        spec['text']='/модуль список: Упорядочи уникальные строки'
        self.plan=dict(steps=['dedupe','sort'])
        for bad in ('/модуль прогноз: узнай погоду','/модуль поиск: найди в интернете адрес'):
            result=await self.call('module',**dict(spec,text=bad))
            self.assertNotIn('ticket',result)
        self.assertEqual(self.batches,0)
        with self.assertRaises(ValueError):await self.call('ask',**spec)
        preview=await self.call('module',**spec)
        self.assertNotIn('список:',(await self.local('/модули'))['reply'])
        ticket=preview['ticket']
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('apply','other',ticket=ticket)
        await self.call('apply',ticket=ticket)
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('apply',ticket=ticket)
        self.db.close()
        self.open()
        self.assertEqual((await self.local('/запусти список: В\nА\nВ'))['reply'],'А\nВ')
        self.assertIn('список',(await self.call('module',**spec))['reply'])
        self.assertEqual(self.batches,1)
        self.plan=dict(steps=['sort','terminal_run'])
        with self.assertRaisesRegex(ValueError,'invalid_plan'):
            await self.call('module',**dict(spec,text='/модуль другой: Составь перечень'))
        self.assertNotIn('ticket',await self.local('Статистика текста: private-input'))
        self.plan=dict(steps=['dedupe','sort'])
        self.assertNotIn('ticket',await self.call('module',**dict(spec,text='/модуль второй: Список по алфавиту')))
        self.plan=dict(steps=['stats'])
        self.assertNotIn('ticket',await self.call('module',**dict(spec,text='/модуль длина: Сосчитать символы')))
        removal=await self.local('/удали модуль список')
        await self.call('remove',ticket=removal['ticket'])
        self.assertNotIn('список:',(await self.local('/модули'))['reply'])


if __name__=='__main__':
    unittest.main(verbosity=2)
