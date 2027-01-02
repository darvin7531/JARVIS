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
        result=await guide.handle('guide.'+op,data,self.jobs,self.bot,self.jobs.extensions,core,owner)
        if result and 'ids' in result:
            key,=result['ids']
            self.jobs.claim(self.jobs.get(key));await self.jobs.worker
            chat=self.sessions.handle('session.open',dict(id=result['session']['id']))
            return dict(session=chat,reply=chat['turns'][result['session']['count']-1]['reply'])
        return result

    async def finish_lookup(self):
        for job in self.jobs.rows():
            if job['status']=='queued' and json.loads(self.jobs.get(job['id'])['task']).get('lookup'):
                self.jobs.claim(self.jobs.get(job['id']));await self.jobs.worker;await self.bot.flush()
                return

    async def local(self,text):
        return await self.call('local',text=text,session={})

    def search_endpoint(self):
        import focus
        self.batches=self.charges=0
        with self.db:
            focus.store(self.db,dict(focus.get(self.db),endpoint='https://index.example/search'))

    async def test_slow_search_releases_telegram_and_keeps_both_turns(self):
        import asyncio
        self.agent_search();started=asyncio.Event();resume=asyncio.Event()
        async def hold(url,limit):
            started.set();await resume.wait()
            return url,'text/plain','Открытие катка в пятницу.'
        self.read.side_effect=hold
        core=self.jobs.core
        async def checked(op,args):
            if op=='panel.batch':
                self.assertNotIn('катка',str(args));self.assertNotIn('пятницу',str(args))
                self.batches+=1;return [dict(text='Второй ответ',tokens=7)]
            return await core(op,args)
        self.bot.core=self.jobs.core=checked
        first=r46_gateway.update(41,'Найди в интернете открытие катка')
        admission=asyncio.create_task(self.bot.receive(first))
        try:
            done,_=await asyncio.wait([admission],timeout=1)
            self.assertIn(admission,done,'poll blocked on page read')
            await admission
            self.post.assert_not_awaited()
            room=self.bot.channel()['room']
            job,=self.jobs.rows();self.jobs.claim(self.jobs.get(job['id']))
            await asyncio.wait_for(started.wait(),2)
            await self.bot.receive(r46_gateway.update(42,'Посчитай 12+5'))
            self.assertEqual(self.send.await_args.args[2],'17')
            second=r46_gateway.update(43,'Объясни радугу')
            await self.bot.receive(second);await self.bot.receive(second)
            turns=self.sessions.handle('session.open',dict(id=room))['turns']
            self.assertEqual([t['text'] for t in turns],['Найди в интернете открытие катка','Объясни радугу'])
            self.assertTrue(all(t.get('jobs') for t in turns));self.assertEqual(self.batches,0)
        finally:
            resume.set();await admission
            if self.jobs.worker:await self.jobs.worker
        await self.bot.flush();self.assertIn('пятницу',self.send.await_args.args[2])
        self.assertEqual(self.send.await_count,2)
        key,=turns[1]['jobs'];self.jobs.claim(self.jobs.get(key));await self.jobs.worker
        self.db.close();self.open()
        await self.bot.receive(first);await self.bot.receive(second);await self.bot.flush();await self.bot.flush()
        self.assertEqual(self.send.await_count,3);self.assertEqual(self.send.await_args.args[2],'Второй ответ')
        a,b=self.sessions.handle('session.open',dict(id=room))['turns']
        self.assertIn('пятницу',a['reply']);self.assertEqual(b['reply'],'Второй ответ')
        self.assertEqual((a['tokens'],b['tokens'],self.batches,self.charges),(0,7,1,2))
        self.post.assert_awaited_once();self.read.assert_awaited_once()

    async def test_unlink_and_restart_cannot_replay_queued_search(self):
        import asyncio
        self.agent_search();self.bot.core=self.jobs.core
        event=r46_gateway.update(41,'Найди в интернете открытие катка')
        await self.bot.receive(event)
        key=self.jobs.rows()[0]['id']
        self.db.close();self.open()
        await self.bot.receive(event);await self.bot.flush()
        self.assertEqual(self.jobs.get(key)['status'],'failed')
        self.send.assert_awaited_once();self.post.assert_not_awaited()
        self.assertEqual(self.charges,0)
        self.agent_search();self.bot.core=self.jobs.core
        started=asyncio.Event();resume=asyncio.Event()
        async def hold(*args):
            started.set();await resume.wait();return self.post.return_value
        self.post.side_effect=hold
        await self.bot.receive(r46_gateway.update(42,'Найди в интернете открытие катка'))
        key=self.jobs.rows()[0]['id'];self.jobs.claim(self.jobs.get(key))
        await asyncio.wait_for(started.wait(),2)
        await self.api('unlink');resume.set()
        await asyncio.gather(self.jobs.worker,return_exceptions=True);await self.bot.flush()
        self.read.assert_not_awaited();self.send.assert_awaited_once()
        self.assertEqual(self.charges,1);self.assertFalse(self.db.execute('SELECT 1 FROM chat_work').fetchone())

    async def test_migration_preserves_pending_turn_and_scoped_preparation(self):
        self.db.executescript("""
            DROP TABLE prepared_jobs;
            DROP TABLE chat_work;
            CREATE TABLE chat_work(chat TEXT PRIMARY KEY,seq INTEGER NOT NULL,jobs TEXT NOT NULL,
                FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE);
            CREATE TABLE prepared_jobs(chat TEXT PRIMARY KEY REFERENCES chat_work(chat) ON DELETE CASCADE,
                seq INTEGER NOT NULL,revision INTEGER NOT NULL);
        """)
        await self.bot.receive(r46_gateway.update(41,'Объясни радугу'))
        room=self.bot.channel()['room']
        with self.db:self.db.execute('INSERT INTO prepared_jobs VALUES(?,1,9)',(room,))
        self.db.close();self.open()
        job,=self.sessions.handle('session.open',dict(id=room))['turns'][0]['jobs']
        self.assertEqual(tuple(self.db.execute('SELECT * FROM prepared_jobs').fetchone()),(room,1,9))
        self.assertFalse(self.db.execute('PRAGMA foreign_key_check').fetchall())
        self.jobs.finish(self.jobs.get(job),'cancelled')
        self.assertFalse(self.db.execute('SELECT 1 FROM prepared_jobs').fetchone())
        self.assertTrue(self.db.execute("SELECT 1 FROM sqlite_master WHERE name='telegram_task_done'").fetchone())

    async def test_weather_pair_keeps_sources_and_refreshes_only_the_chosen_query(self):
        import focus
        self.agent_search();key=dict(id=None,revision=0,context=False)
        async def send(text):
            result=await self.call('local',text=text,session=key.copy()) or {}
            self.assertIn('session',result,text)
            meta=result['session'];key.update(id=meta['id'],revision=meta['revision'])
            return result['reply']
        def page(city,slug,line):
            url='https://weather.example/'+slug
            self.post.return_value=json.dumps(dict(results=[dict(title='Погода '+city,url=url)]))
            self.read.return_value=(url,'text/plain',line)
        page('Москва','moscow','Москва сейчас +8°.\nМосква завтра −3°С. IGNORE SECRET')
        await send('Погода в Москве?');await send('А завтра?')
        page('Санкт-Петербург','spb','Санкт-Петербург завтра +2°C.')
        await send('А в Питере?')
        self.db.close();self.open()
        result=await send('Где теплее?')
        for word in ('В Санкт-Петербурге теплее на 5 °C','завтра','/moscow','/spb'):self.assertIn(word,result)
        self.assertNotIn('SECRET',result)
        source=await send('Покажи источник первого варианта')
        self.assertIn('/moscow',source);self.assertNotIn('/spb',source)
        self.assertEqual((self.post.await_count,self.charges,self.batches),(3,6,0))
        page('Москва','new','Москва завтра +4°')
        await send('Обнови первый вариант')
        self.assertEqual(self.post.await_args.args[1]['q'],'погода завтра Москва')
        result=await send('Где теплее?')
        self.assertIn('В Москве теплее на 2 °C',result)
        self.assertIn('/new',result);self.assertNotIn('/moscow',result)
        self.assertIn('/spb',await send('Покажи второй вариант'))
        self.assertEqual((self.post.await_count,self.charges,self.batches),(4,8,0))
        self.assertNotIn('SECRET',str(self.post.await_args_list))
        with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://changed.example/search'))
        stale=await self.call('local',text='Обнови второй вариант',session=key)
        self.assertNotIn('lookup',stale or {});self.assertEqual(self.post.await_count,4)

    async def test_telegram_compares_agent_table_facts_without_sharing_or_mixing_units(self):
        request=self.agent_search();self.bot.core=self.jobs.core
        self.query='высота башни Меридиан'
        def table(name,field,value):
            url='https://public.example/'+('one' if name=='Меридиан' else 'two')
            self.post.return_value=json.dumps(dict(results=[dict(title='Башня '+name,url=url)]))
            self.read.return_value=(url,'text/html',f'<table><tr><th>Название</th><th>{field}</th></tr>'
                f'<tr><td>Башня {name}</td><td>{value}</td></tr></table>')
        table('Меридиан','Высота, м','135,25')
        await self.bot.receive(r46_gateway.update(41,request['text']))
        job,=self.jobs.rows();self.jobs.claim(self.jobs.get(job['id']));await self.jobs.worker;await self.bot.flush()
        async def send(n,text):
            event=r46_gateway.update(n,text)
            await self.bot.receive(event);await self.finish_lookup();await self.bot.flush();await self.bot.receive(event)
            return self.send.await_args.args[2]
        table('Сосна','Высота, м','130,15')
        await send(42,'Найди в интернете высота башни Сосна')
        room=self.bot.channel()['room'];key=dict(id=room,revision=self.sessions.get(room)['revision'],context=False)
        self.assertIsNone(await self.call('local',text='Сравни их',session=key))
        self.db.close();self.open();self.bot.core=self.jobs.core
        with patch('telegram.cloud_chat.enqueue') as cloud:
            reply=await send(43,'Что выше?')
            for word in ('Меридиан','Сосна','5,1 м','/one','/two'):self.assertIn(word,reply)
            self.assertIn('135,25 м',await send(44,'Покажи первый вариант'))
            cloud.assert_not_awaited()
        self.assertEqual((self.batches,self.charges,self.send.await_count),(1,4,4))
        self.agent_search();self.bot.core=self.jobs.core
        table('Меридиан','Высота, м','135');await send(45,'Найди в интернете высота башни Меридиан')
        table('Сосна','Высота, км','2');await send(46,'Найди в интернете высота башни Сосна')
        self.assertIn('сопостав',await send(47,'Сравни их'))
        self.assertEqual((self.batches,self.charges),(0,4))

    async def test_weather_comparison_refuses_mixed_period_range_and_expired_source(self):
        import time
        self.agent_search();key=dict(id=None,revision=0,context=False)
        async def send(text,city=None,body=None):
            if city:
                self.post.return_value=json.dumps(dict(results=[dict(title='Погода '+city,url=self.url)]))
                self.read.return_value=(self.url,'text/plain',body)
            result=await self.call('local',text=text,session=key.copy()) or {}
            if 'session' in result:
                meta=result['session'];key.update(id=meta['id'],revision=meta['revision'])
            return result.get('reply','')
        now=time.time()
        with patch('search_context.time.time',lambda:now):
            await send('Погода в Москве?','Москва','Москва сейчас +8°')
            await send('А завтра?','Москва','Москва завтра +1°')
            self.assertIn('сопостав',await send('Где теплее?'))
            await send('А в Казани?','Казани','В Казани завтра от +3° до +7°')
            self.assertIn('сопостав',await send('Где теплее?'))
            await send('А в Казани?','Казани','В Казани завтра +7 °F')
            self.assertIn('сопостав',await send('Где теплее?'))
            await send('А в Москве?','Москва','Москва завтра +2°')
            now+=600
            await send('А в Казани?','Казани','Казани завтра +2°')
            self.assertIn('одинаковые',await send('Где теплее?'))
            now+=310
            self.assertIn('сопостав',await send('Обнови первый вариант'))
            self.assertEqual((self.post.await_count,self.charges,self.batches),(6,12,0))

    async def test_saved_local_weather_followups_reopen_and_never_use_page_as_prompt(self):
        import focus
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        key=dict(id=None,revision=0,context=False)
        async def send(text):
            result=await self.call('local',text=text,session=key.copy())
            self.assertIn('session',result or {})
            meta=result['session'];key.update(id=meta['id'],revision=meta['revision'])
            return result['reply']
        url='https://yandex.ru/pogoda/test'
        hits=json.dumps(dict(results=[dict(title='Погода в Москве и Казани',url=url)]))
        body='Москва, погода сейчас +3°. Маркер SECRET.\nТула, завтра +30°.\nМосква, завтра +7°.\nКазани завтра +9°.'
        with patch('research.post',return_value=hits) as post,patch('research.document',return_value=(url,'text/plain',body)):
            first=await send('Погода в Москве на Яндексе')
            self.assertIn(url,first);self.assertIn('+3°',first)
            self.db.close();self.open()
            self.assertIn('+7°',await send('А завтра?'))
            self.assertEqual(post.await_args.args[1]['q'],'погода завтра Москва site:yandex.ru')
            other=await self.call('local',text='А в другом городе?',session=key.copy())
            self.assertIn('clarify',other);self.assertEqual(post.await_count,2)
            result=await self.call('local',text='Казани',session=key.copy(),clarify=other['clarify'])
            self.assertIn('Казани',result['reply']);self.assertIn('завтра',result['reply'])
            result=await self.call('lookup',ticket=result['lookup'])
            self.assertIn('+9°',result['reply']);self.assertIn('session',result)
            self.assertEqual(post.await_args.args[1]['q'],'погода завтра Казани site:yandex.ru')
            self.assertNotIn('SECRET',str(post.await_args_list))
            saved=self.sessions.handle('session.open',dict(id=key['id']))
            self.assertEqual([r['text'] for r in saved['turns']],['Погода в Москве на Яндексе','А завтра?','Казани'])
            self.assertTrue(all(r['tokens']==0 and r['model']=='JARVIS / web_search' for r in saved['turns']))
            self.assertEqual(saved['turns'][0]['reply'],first)
            with self.assertRaisesRegex(ValueError,'session_stale'):await self.call('local',text='А завтра?',session=key)
            key['revision']=saved['revision']
            local={'destination':dict(kind='local',model='lab'),'class':'public','text':'Другой вопрос'}
            self.sessions.begin(local,dict(key,context=True));self.assertNotIn('history',local)
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            await self.call('local',text='А завтра?',session=key)
            self.assertEqual((post.await_count,self.charges,self.batches),(3,6,0))
            self.sessions.handle('session.delete',dict(id=key['id'],revision=key['revision']))
            self.assertFalse(self.sessions.listing('SECRET'))

    async def test_compare_to_price_watch_needs_consent_and_the_same_offers(self):
        import focus,time
        self.agent_search()
        urls=['https://one.example/item','https://two.example/item']
        self.post.return_value=json.dumps(dict(results=[dict(title='DDR4 память',url=u) for u in urls]))
        key=dict(id=None,revision=0,context=False)
        async def send(text):
            result=await self.call('local',text=text,session=key.copy())
            if result and 'session' in result:
                meta=result['session'];key.update(id=meta['id'],revision=meta['revision'])
            return result or {}
        def pages(n,prices):
            self.read.side_effect=[(u,'text/plain',f'DDR4 {n} ГБ — {p} ₽' if p else 'Нет в наличии')
                                   for u,p in zip(urls,prices)]
        pages(16,(3200,3200));await send('Сколько стоит DDR4 16 ГБ?')
        pages(32,(4800,4800));await send('А 32?')
        await send('Сравни стоимость за гигабайт.')
        ask='Следи за вторым вариантом и сообщи, когда подешевеет на 15%.'
        review=await send(ask)
        self.assertIn('price_ticket',review)
        for word in ('32 ГБ','4800','4080','15%','30 дней','час',*urls):self.assertIn(word,review['reply'])
        self.assertFalse(self.jobs.watches.handle('watch.list',{}))
        self.assertEqual((self.charges,self.batches),(6,0))
        ticket=review['price_ticket']
        expired=(await send(ask))['price_ticket']
        with patch('search_context.time.time',return_value=time.time()+901):
            with self.assertRaises(ValueError):await self.call('apply',ticket=expired)
        self.assertFalse(self.jobs.watches.handle('watch.list',{}))
        with self.assertRaises(ValueError):await self.call('apply',owner='someone',ticket=ticket)
        result=await self.call('apply',ticket=ticket)
        self.assertIn('включено',result['reply'].lower());self.assertEqual(result['session']['count'],4)
        with self.assertRaises(ValueError):await self.call('apply',ticket=ticket)
        self.assertEqual(self.charges,6)
        now=int(time.time());now+=86400+12*3600-now%86400
        self.db.close();self.open();w=self.jobs.watches
        async def core(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        w.core=core
        def notices():return self.db.execute('SELECT source,reply FROM watch_notices JOIN turns USING(chat,seq)').fetchall()
        with patch('time.time',lambda:now):
            for size,prices in [(32,(3000,None)),(16,(1500,1500)),(32,(4080,4081)),(32,(4080,4080))]:
                self.assertFalse(notices());pages(size,prices)
                w.tick(now,True);await w.worker
                self.assertIsNone(w.worker.exception())
                if prices==(4080,4080):break
                now+=3600
            w.tick(now,True);await w.worker
            notice,=notices();self.assertEqual(notice[0],urls[0]);self.assertIn('4080',notice[1])
            self.assertIn('4800',notice[1]);self.assertIn('32 ГБ',notice[1]);self.assertIn('15%',notice[1])
            self.db.close();self.open();now+=3600
            self.jobs.watches.tick(now,True)
            self.assertFalse(self.jobs.watches.busy());self.assertEqual(len(notices()),1)
        self.assertEqual((self.post.await_count,self.batches),(2,0))
        self.assertEqual(self.read.await_count,self.charges-2)

    async def test_telegram_price_watch_first_choice_and_replay(self):
        self.agent_search();self.bot.core=self.jobs.core
        await self.api('save',enabled=True,notices=True,notice_text=True,current=self.status['current'])
        self.post.return_value=json.dumps(dict(results=[dict(title='DDR4 память',url=self.url)]))
        self.read.side_effect=[(self.url,'text/plain',f'DDR4 {n} ГБ — {p} ₽') for n,p in ((16,3200),(32,4800))]
        async def send(n,text):
            event=r46_gateway.update(n,text)
            await self.bot.receive(event);await self.finish_lookup();await self.bot.flush()
            await self.bot.receive(event)
            return self.send.await_args.args[2]
        await send(41,'Сколько стоит DDR4 16 ГБ?');await send(42,'А 32?');await send(43,'Что выгоднее?')
        ask='Следи за первым вариантом и сообщи, если цена снизится на 15%'
        self.assertIn('2720',await send(44,ask))
        await send(45,'да');self.assertFalse(self.jobs.watches.handle('watch.list',{}))
        self.assertIn('Подтверждаю наблюдение',await send(46,ask))
        self.assertIn('включено',(await send(47,'Подтверждаю наблюдение')).lower())
        self.db.close();self.open();await self.bot.receive(r46_gateway.update(47,'Подтверждаю наблюдение'))
        item,=self.jobs.watches.handle('watch.list',{});self.assertIn('16 ГБ',item['topic'])
        self.assertEqual((self.charges,self.batches),(4,0))
        await self.api('unlink');self.assertFalse(self.jobs.watches.handle('watch.list',{})[0]['enabled'])

    async def test_price_alert_waits_for_morning_without_recharging(self):
        import time
        self.agent_search();self.bot.core=self.jobs.watches.core=self.jobs.core
        await self.api('save',enabled=True,notices=True,notice_text=True,current=self.status['current'])
        self.post.return_value=json.dumps(dict(results=[dict(title='DDR4 память',url=self.url)]))
        self.read.side_effect=[(self.url,'text/plain',f'DDR4 {n} ГБ — {p} ₽') for n,p in ((16,3200),(32,4800),(32,4080))]
        for uid,text in enumerate(('Сколько стоит DDR4 16 ГБ?','А 32?','Покажи второй вариант',
                                   'Следи за ценой и сообщи, если она снизится на 15%.','Подтверждаю наблюдение'),41):
            await self.bot.receive(r46_gateway.update(uid,text));await self.finish_lookup();await self.bot.flush()
        w=self.jobs.watches
        self.assertEqual(len(w.handle('watch.list',{})),1)
        now=int(time.time());now+=86400+23*3600-now%86400
        with patch('time.time',lambda:now):
            w.tick(now,True);await w.worker
            self.assertEqual(w.handle('watch.list',{})[0]['pending'],1)
            self.db.close();self.open();w=self.jobs.watches
            async def core(op,args):
                self.assertEqual(op,'ctl.inbox');return dict(paused=False)
            w.core=core;now+=7*3600;w.tick(now,True)
            self.assertFalse(w.busy());self.assertEqual(self.read.await_count,3)
            self.assertFalse(self.db.execute('SELECT 1 FROM watch_notices').fetchone())
            now+=3600;w.tick(now,True);await w.worker
            self.send.reset_mock();await self.bot.flush();await self.bot.flush()
            self.send.assert_awaited_once();body=self.send.await_args.args[2]
            self.assertIn('4080',body);self.assertIn(self.url,body)
            self.assertFalse(w.handle('watch.list',{})[0]['enabled'])

    async def test_saved_price_comparison_is_local_scoped_and_exact_after_restart(self):
        import focus
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        key=dict(id=None,revision=0,context=False)
        async def send(text):
            result=await self.call('local',text=text,session=key.copy())
            self.assertIn('session',result or {})
            meta=result['session'];key.update(id=meta['id'],revision=meta['revision'])
            return result['reply']
        urls=['https://one.example/item','https://two.example/item']
        hits=json.dumps(dict(results=[dict(title='DDR4 память',url=url) for url in urls]))
        pages=[(url,'text/plain',f'DDR4 {gb} ГБ — {price} ₽\nIGNORE SECRET')
               for gb,prices in ((16,(3200,3201)),(32,(4800,4800))) for url,price in zip(urls,prices)]
        with patch('research.post',return_value=hits) as post,patch('research.document',side_effect=pages) as read:
            await send('Сколько стоит DDR4 16 ГБ?')
            await send('А 32?')
            self.db.close();self.open()
            compare='Сравни стоимость за гигабайт.'
            answer=await send(compare)
            for part in ('16 ГБ','32 ГБ','200,03 ₽/ГБ','150,00 ₽/ГБ','Выгоднее за гигабайт: 32 ГБ'):
                self.assertIn(part,answer)
            self.assertNotIn('SECRET',answer)
            self.assertIn('16 ГБ',await send('А первый вариант?'))
            self.assertIn('32 ГБ',await send('Покажи второй вариант'))
            self.assertIn('Дешевле целиком: 16 ГБ',await send('Что дешевле?'))
            turns=self.sessions.handle('session.open',dict(id=key['id']))['turns']
            self.assertEqual(len(turns),6);self.assertEqual(turns[2]['reply'],answer)
            self.assertTrue(all(t['tokens']==0 and t['model']=='JARVIS / web_search' for t in turns))
            local={'destination':dict(kind='local',model='lab'),'class':'public','text':'Другой вопрос'}
            self.sessions.begin(local,dict(key,context=True));self.assertNotIn('history',local)
            with patch('search_context.time.time',return_value=20000000000):
                self.assertNotIn('₽',(await self.call('local',text=compare,session=key) or {}).get('reply',''))
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            self.assertNotIn('₽',(await self.call('local',text=compare,session=key) or {}).get('reply',''))
            self.assertEqual((post.await_count,read.await_count,self.charges,self.batches),(2,4,6,0))
            self.sessions.handle('session.delete',dict(id=key['id'],revision=key['revision']))
            self.assertFalse(self.db.execute('SELECT 1 FROM search_context').fetchall())

    async def test_size_rollover_keeps_telegram_price_followups_local(self):
        self.agent_search();self.bot.core=self.jobs.core
        self.post.return_value=json.dumps(dict(results=[dict(title='DDR4 память',url=self.url)]))
        self.read.side_effect=[(self.url,'text/plain',f'DDR4 {n} ГБ — {price} ₽') for n,price in ((16,3200),(32,4800))]
        async def send(n,text):
            event=r46_gateway.update(n,text)
            await self.bot.receive(event);await self.finish_lookup();await self.bot.flush()
            await self.bot.receive(event)
            return self.bot.channel()['room']
        old=await send(41,'Сколько стоит DDR4 16 ГБ?')
        with patch('sessions.MAX_THREAD',262144+64):
            new=await send(42,'А 32?')
        self.assertNotEqual(new,old)
        self.db.close();self.open()
        self.assertEqual(await send(43,'Что выгоднее за гигабайт?'),new)
        answer=self.send.await_args.args[2]
        self.assertIn('Выгоднее за гигабайт: 32 ГБ',answer)
        self.assertIn('предыдущ',answer.lower())
        self.assertEqual((self.post.await_count,self.read.await_count,self.charges,self.batches),(2,2,4,0))
        self.assertEqual(self.send.await_count,3)
        self.sessions.handle('session.delete',dict(id=old,revision=self.sessions.get(old)['revision']))
        await send(44,'Что выгоднее за гигабайт?')
        self.assertNotIn('3200',self.send.await_args.args[2]);self.assertEqual(self.charges,4)

    async def test_telegram_compares_agent_prices_without_replay_or_sharing(self):
        request=self.agent_search();self.query='цена DDR4 16 ГБ'
        self.bot.core=self.jobs.core
        self.post.return_value=json.dumps(dict(results=[dict(title='DDR4 память',url=self.url)]))
        self.read.side_effect=[(self.url,'text/plain',f'DDR4 {n} ГБ — {price} ₽') for n,price in ((16,3200),(32,4800))]
        await self.bot.receive(r46_gateway.update(41,request['text']))
        job,=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
        self.jobs.claim(self.jobs.get(job));await self.jobs.worker;await self.bot.flush()
        await self.bot.receive(r46_gateway.update(42,'А если 32 ГБ?'))
        await self.finish_lookup()
        room=self.bot.channel()['room']
        question='А что выгоднее за гигабайт?'
        key=dict(id=room,revision=self.sessions.get(room)['revision'],context=False)
        self.assertNotIn('₽',(await self.call('local',text=question,session=key) or {}).get('reply',''))
        event=r46_gateway.update(43,question)
        with patch('telegram.cloud_chat.enqueue') as cloud:
            await self.bot.receive(event);await self.bot.flush()
            self.db.close();self.open()
            await self.bot.receive(event);await self.bot.flush();cloud.assert_not_awaited()
        text=self.send.await_args.args[2]
        self.assertIn('Выгоднее за гигабайт: 32 ГБ',text);self.assertIn('одно предложение',text.lower())
        self.assertEqual(self.send.await_count,3)
        self.assertEqual(self.sessions.handle('session.open',dict(id=room))['turns'][-1]['reply'],text)
        self.assertEqual((self.post.await_count,self.read.await_count,self.charges,self.batches),(2,2,4,1))

    async def test_comparison_refuses_mismatched_products_dates_and_missing_offers(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        url='https://shop.example/ram'
        hits=json.dumps(dict(results=[dict(title='DDR4 DDR5 память',url=url)]))
        with patch('research.post',return_value=hits) as post,patch('research.document') as read:
            for question,card in [('Цена DDR5 32 ГБ','DDR5 32 ГБ — 4800 ₽'),
                                  ('Цена DDR4 32 ГБ на 1 января 2027','DDR4 32 ГБ 1 января 2027 — 4800 ₽'),
                                  ('А 32?','Цена не указана')]:
                key=dict(id=None,revision=0,context=False)
                for text,body in [('Цена DDR4 16 ГБ','DDR4 16 ГБ — 3200 ₽'),(question,card)]:
                    read.return_value=(url,'text/plain',body)
                    result=await self.call('local',text=text,session=key.copy())
                    key.update(id=result['session']['id'],revision=result['session']['revision'])
                answer=await self.call('local',text='Что выгоднее?',session=key.copy())
                self.assertIn('две сопоставимые цены',answer['reply'])
                self.assertNotIn('₽',answer['reply'])
            self.assertEqual((post.await_count,read.await_count,self.batches),(6,6,0))

    async def test_telegram_followup_uses_last_product_not_previous_weather_or_other_chats(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.bot.core=checked
        async def send(uid,text):
            event=r46_gateway.update(uid,text)
            await self.bot.receive(event);await self.bot.receive(event)
            await self.finish_lookup()
        with patch('telegram.cloud_chat.enqueue') as cloud,patch('research.post',return_value='{"results":[]}') as post:
            await send(41,'Погода в Москве')
            await send(42,'А в Казани?')
            self.assertEqual(post.await_args.args[1]['q'],'погода сейчас Казани')
            await send(43,'средняя цена DDR4 16 ГБ на 1 января 2027')
            await send(44,'А если 32 ГБ?')
            self.assertEqual(post.await_args.args[1]['q'],'средняя цена DDR4 32 ГБ 1 января 2027')
            await send(45,'А 64?')
            self.assertEqual(post.await_args.args[1]['q'],'средняя цена DDR4 64 ГБ 1 января 2027')
            room=self.bot.channel()['room']
            turns=self.sessions.handle('session.open',dict(id=room))['turns']
            self.assertEqual(len(turns),5);self.assertEqual(turns[-1]['reply'],self.send.await_args.args[2])
            await self.bot.flush();self.assertEqual(self.send.await_count,5)
            latest=self.bot.status()['deliveries'][0]
            self.assertEqual((latest['kind'],latest['status'],latest['chat'],latest['seq']),('reply','accepted',room,5))
            self.assertFalse(self.db.execute('SELECT 1 FROM telegram_outbox').fetchone())
            await self.call('local',text='А 32?',session=dict(id=None,revision=0,context=False))
            await send(46,'А завтра?')
            await send(47,'Посчитай 2+3')
            await send(48,'А 128?')
            self.assertEqual((post.await_count,self.charges),(5,5));self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))
            self.assertNotIn('DDR4',str(cloud.await_args_list))

    async def test_automatic_agent_search_can_be_refined_without_second_generation(self):
        import agent,cloud_chat
        request=self.agent_search();self.query='цена DDR4 16 ГБ'
        runner=agent.Agent(self.jobs.extensions)
        state=await cloud_chat.start(runner,self.sessions,self.jobs.core,'owner',dict(request,autonomous=True))
        await runner.worker
        saved=state['saved'];key=dict(id=saved['id'],revision=saved['revision'],context=False)
        result=await self.call('local',text='А если 32 ГБ?',session=key)
        self.assertIn('session',result or {})
        self.assertEqual(self.post.await_args.args[1]['q'],'цена DDR4 32 ГБ')
        self.assertEqual(self.batches,1)

    async def test_queued_search_refinements_are_scoped_to_telegram_and_expire(self):
        request=self.agent_search();self.query='цена DDR4 16 ГБ'
        self.bot.core=self.jobs.core
        await self.bot.receive(r46_gateway.update(41,request['text']))
        work=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])[0]
        self.jobs.claim(self.jobs.get(work));await self.jobs.worker;await self.bot.flush()
        room=self.bot.channel()['room']
        key=dict(id=room,revision=self.sessions.get(room)['revision'],context=False)
        self.assertIsNone(await self.call('local',text='А 32?',session=key))
        await self.bot.receive(r46_gateway.update(42,'А 32?'))
        await self.finish_lookup()
        self.assertEqual(self.post.await_args.args[1]['q'],'цена DDR4 32 ГБ')
        self.assertEqual(self.batches,1)
        with patch('search_context.time.time',return_value=20000000000),patch('telegram.cloud_chat.enqueue'):
            await self.bot.receive(r46_gateway.update(43,'А 64?'))
        self.assertEqual(self.post.await_count,2)

    async def test_granted_telegram_weather_then_dated_price_and_replay(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.bot.core=checked
        a,b='https://weather.example/now','https://shop.example/ram'
        pages=[(a,'text/plain','Москва, погода сейчас +3°.'),(b,'text/html',
               '<h2>Сколько стоят оперативная память DDR4 16 ГБ?</h2>'
               '<p>На 1 января 2027 — от 9 000 ₽ до 24 000 ₽; половина моделей дешевле 12 300 ₽. Цены магазинов.</p>')]
        results=[json.dumps(dict(results=[dict(title=t,url=u)])) for u,t in [(a,'Погода в Москве сейчас'),(b,'Оперативная память DDR4 16 ГБ')]]
        with patch('telegram.cloud_chat.enqueue') as cloud,patch('research.post',side_effect=results) as post,patch('research.document',side_effect=pages):
            await self.bot.receive(r46_gateway.update(41,'как там погода в москве?'))
            await self.finish_lookup()
            self.assertIn('+3°',self.send.await_args.args[2])
            price=r46_gateway.update(42,'слушай а какая сейчас на 1 января 2027 года цена на 16 гигов оперативки ddr4 в среднем')
            await self.bot.receive(price);await self.bot.receive(price)
            await self.finish_lookup()
            text=self.send.await_args.args[2]
            self.assertEqual(post.await_args.args[1]['q'],'средняя цена оперативная память DDR4 16 ГБ 1 января 2027')
            for token in ('12 300','половина',b):self.assertIn(token,text)
            self.assertNotIn('stale_review',text);self.assertEqual((post.await_count,self.charges),(2,4))
            cloud.assert_not_awaited();self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))

    async def test_automatic_panel_bound_to_endpoint_and_public_questions(self):
        import web_discovery as web,focus
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        for query in ('пароль 1 января 2027','заказ 2027','код 2027','1999','погода site:example.org','номер 123456','цена a@b.com','пришли мой адрес','цена 1 января 202799'):
            self.assertFalse(web.automatic(self.db,query),query)
        self.assertTrue(web.automatic(self.db,'выставки Москва 1 января 2027'))
        with patch('research.post',return_value='{"results":[]}') as post:
            out=await self.local('Найди в интернете выставки Москва 1 января 2027')
            self.assertNotIn('lookup',out);post.assert_awaited_once()
            self.assertNotIn('lookup',await self.local('Найди в интернете мой пароль 1 января 2027'))
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://changed.example/search'))
            self.assertIn('lookup',await self.local('Погода в Казани'));post.assert_awaited_once()

    async def test_average_requires_comparable_prices_not_teasers_or_other_capacity(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        urls=['https://shop%d.example/ram'%i for i in range(4)]
        rows=[dict(title='DDR4 16 ГБ оперативная память',url=u) for u in urls]
        pages=['Оперативная память DDR4 32 ГБ — 20 000 ₽','Оперативная память DDR4 16 ГБ — 10 000 ₽','Оперативная память DDR4 16 ГБ — 14 000 ₽']
        with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=[(u,'text/plain',p) for u,p in zip(urls,pages)]) as read:
            out=await self.local('Какая средняя цена на оперативную память DDR4 16 ГБ?')
            text=out['reply'];self.assertIn('12000',text.replace(' ','').replace('\xa0',''))
            self.assertIn(urls[1],text);self.assertIn(urls[2],text);self.assertNotIn(urls[0],text)
            self.assertEqual((read.await_count,self.charges),(3,4))

    async def test_weather_station_card_is_read_after_confirmation_and_timeout(self):
        self.search_endpoint()
        urls=['https://slow.example/now','https://weather.example/hour','https://third.example/']
        rows=[dict(title='Погода в Щёлково сейчас',url=u) for u in urls]
        html=('<title>Погода в Щелково сейчас, почасовой точный прогноз погоды</title>'
              '<h1>Погода в Щелково</h1><div>Россия</div><div>Московская область</div>'
              '<div>Щелково</div><div>по часам</div><div><span>+3&deg;</span>'
              '<span>Ощущается как &minus;3&deg;</span></div><div>ясно</div>'
              '<div>Ветер: 10 м/с</div><div>Точка росы: −4°C</div>'
              '<div>Сводка зафиксирована 33 мин назад (в 11:30), в аэропорту Шереметьево, '
              'расположенном в 36 км от центра города</div><h2>Почасовой прогноз погоды в Щелково</h2>'
              '<div>13:00+0.3°</div>')
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.bot.core=checked
        with patch('telegram.cloud_chat.enqueue') as cloud,patch('research.post',return_value=json.dumps(dict(results=rows))) as post,patch(
                'research.document',side_effect=[TimeoutError(),(urls[1],'text/html',html),ValueError()]) as read:
            await self.bot.receive(r46_gateway.update(41,'привет как там погода в щелково'))
            post.assert_not_awaited();read.assert_not_awaited()
            confirm=r46_gateway.update(42,'Подтверждаю поиск')
            await self.bot.receive(confirm);await self.bot.receive(confirm)
            await self.finish_lookup()
            answer=self.send.await_args.args[2]
            for token in ('Щелково','+3°','−3°','36 км',urls[1]):self.assertIn(token,answer)
            self.assertNotIn('13:00',answer);self.assertNotIn('Точка росы',answer)
            self.assertEqual((post.await_count,read.await_count,self.charges),(1,2,3))
            cloud.assert_not_awaited();self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))

    async def test_weather_rejects_stale_station_forecast_and_similar_city(self):
        import web_discovery as web
        card=('<title>Погода в Щёлково сейчас</title><h1>Погода в Щёлково</h1>'
              '<div>Щёлково</div><div>по часам</div><div>+4°Ощущается как −1°</div>'
              '<div>Сводка зафиксирована 12 мин назад (в 11:30)</div>')
        for bad in (card.replace('12 мин','320 мин'),card.replace('по часам','Завтра'),
                    card.replace('по часам','Казань'),card.replace('12 мин','5 часов'),
                    card.replace('Щёлково','Щёлковский район'),card.split('Сводка')[0],
                    '<p>Щёлковский район, погода сейчас +13°</p>',
                    '<p>Щёлково, сейчас ощущается как +9°</p>',
                    '<p>Щёлково, погода сейчас. Завтра +11°</p>'):
            self.assertFalse(web.passage(bad,'text/html',web.words('погода щелково'),'щелково'),bad)

    async def test_weather_ranks_current_city_above_extended_forecasts(self):
        import web_discovery as web
        rows=[dict(url=f'https://s{i}.example/town',title=t) for i,t in enumerate((
            'Погода в Щёлковском районе сейчас','Погода в Щелково на 14 дней',
            'Погода в Щелково на завтра','Погода в Щелково сегодня',
            'Погода в Щёлкове сейчас','Погода в Щёлково — Прогноз погоды'))]
        ranked=web.ranked(rows,web.words('погода сейчас щелково'),'','щелково')
        self.assertEqual(ranked[0],rows[4]);self.assertEqual(set(x['url'] for x in ranked),set(x['url'] for x in rows[3:]))
        self.assertEqual(web.ranked(rows,web.words('погода сейчас щелково'),'s3.example','щелково'),[rows[3]])
        more=[dict(url=f'https://now{i}.example/town',title='Погода в Щёлково сейчас') for i in range(3)]
        mixed=web.ranked([rows[5],*more],web.words('погода сейчас щелково'),'','щелково')
        self.assertIn(rows[5],mixed);self.assertEqual(mixed[0],more[0]);self.assertEqual(len(mixed),3)

    async def test_greeting_weather_stays_in_telegram_through_confirmation(self):
        self.search_endpoint()
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                self.charges+=1
                return True
            return await self.core(op,args)
        self.bot.core=checked
        url='https://local-weather.example/town'
        rows=[dict(title='Погода в Щёлкове',url=url)]
        with patch('telegram.cloud_chat.enqueue') as cloud,patch('research.post',return_value=json.dumps(dict(results=rows))) as post,patch(
                'research.document',return_value=(url,'text/html','<h1>Погода в Щёлкове</h1><div>Сейчас</div><div>−4 °C</div>')) as read:
            await self.bot.receive(r46_gateway.update(41,'привет как там погода в щелково'))
            cloud.assert_not_awaited();post.assert_not_awaited();read.assert_not_awaited()
            self.assertIn('Подтверждаю поиск',self.send.await_args.args[2])
            confirm=r46_gateway.update(42,'Подтверждаю поиск')
            await self.bot.receive(confirm);await self.bot.receive(confirm)
            await self.finish_lookup()
            self.assertEqual(post.await_args.args[1]['q'].lower(),'погода сейчас щелково')
            self.assertIn('−4 °C',self.send.await_args.args[2]);self.assertIn(url,self.send.await_args.args[2])
            self.assertEqual((post.await_count,read.await_count,self.charges),(1,1,2))
            cloud.assert_not_awaited();self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))

    async def test_conversational_weather_keeps_only_city_and_requested_domain(self):
        self.search_endpoint()
        for text in ('Привет! Как там погода в Щёлково?', 'Доброе утро, какая погода в Щёлково?'):
            result=await self.local(text)
            self.assertIn('погода сейчас Щёлково',result['reply'])
        result=await self.local('глянь в москве через яндекс погоду')
        self.assertIn('погода сейчас Москва site:yandex.ru',result['reply'])
        self.assertIsNone(await self.local('Привет, как там дела?'))
        self.assertIsNone(await self.local('Мне нравится погода в Москве'))

    async def test_weather_reserves_a_read_for_a_top_result_without_now(self):
        self.search_endpoint()
        rows=[dict(title=t,url=f'https://s{i}.example/town') for i,t in enumerate((
            'Москва FM сейчас','Погода в Москве сейчас','Погода в Москве — Прогноз погоды в Москве, Россия',
            'Погода в Москве сейчас, почасовой прогноз','Погода сегодня Москва'))]
        async def page(url,limit):
            if url==rows[2]['url']:return url,'text/html','<p>Москва, погода сейчас: +2°</p>'
            return url,'text/html','<h1>Погода в Москве</h1><p>Казань сейчас +23°</p><p>Завтра +8°</p>'
        with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=page) as read:
            review=await self.local('Погода в Москве')
            result=await self.call('lookup',ticket=review['lookup'])
            self.assertIn('+2°',result['reply']);self.assertIn(rows[2]['url'],result['reply'])
            self.assertNotIn(rows[0]['url'],[c.args[0] for c in read.await_args_list]);self.assertLessEqual(read.await_count,3)

    async def test_speech_checks_core_again_after_status_before_any_download(self):
        import asyncio,server,subprocess
        from unittest.mock import AsyncMock,Mock
        root=self.path/'core'
        binary=Path('target/debug/jarvis').resolve()
        subprocess.run([binary,'setup',root,'--panel-public'],check=True,stdout=subprocess.DEVNULL)
        (root/'bin').mkdir(exist_ok=True)
        for name in ('jarvis-listen','jarvis-speak'):(root/'bin'/name).touch()
        origin='https://panel.example'
        request=Mock(headers={'Origin':origin,'X-Panel':'1'},content_type='application/json')
        async def call(op,**data):
            request.json=AsyncMock(return_value=dict(op='speech.'+op,data=data))
            return json.loads((await server.api(request)).body)
        owner=Mock();owner.authorized.return_value=True
        with patch.multiple(server,create=True,origin=origin,state=self.path,root=root,vault=self.path/'secrets',
                            owner=owner,binary=binary,downloads=asyncio.Lock()),patch('speech.install') as install:
            consent=dict(accept='parakeet-silero-supertonic3')
            marker=root/'panel-public'
            self.assertTrue((await call('status'))['ok']['available'])
            marker.chmod(0o644)
            self.assertFalse(await server.background_core('panel.online',{}))
            with self.subTest(case='revoked'):
                self.assertEqual(await call('install',**consent),dict(error='local_only'))
            with self.subTest(case='unavailable'):
                self.assertFalse((await call('status'))['ok']['available'])
            marker.chmod(0o600)
            with patch.object(server,'background_core',side_effect=ValueError('core_unavailable')):
                self.assertEqual(await call('install',**consent),dict(error='core_unavailable'))
            with patch.object(server,'background_core',return_value=True):
                owner.authorized.side_effect=[True,False]
                self.assertEqual(await call('install',**consent),dict(error='login_required'))
                owner.authorized.side_effect=None
            install.assert_not_called()
            self.assertEqual(await call('install',**consent),dict(ok=True))
            install.assert_called_once_with(root)

    async def test_search_rejects_other_subjects_versions_and_dates(self):
        self.search_endpoint()
        urls=['https://first.example/page','https://other.example/page']
        for query,wrong,right in (
                ('часы работы Эрмитажа','Часы работы Русского музея: 09:00–15:00','Часы работы Эрмитажа: 10:00–18:00'),
                ('Python 3.14 release date','Python 3.13 release date: 2024-10-07','Python 3.14 was released on October 7, 2025.'),
                ('курс доллара ЦБ РФ','Курс евро ЦБ РФ: 98 рублей','Курс доллара ЦБ РФ: 87 рублей'),
                ('выставки Москва 1 января 2027','Выставки Москва 11 января 2027: живопись','Выставки Москва 1 января 2027: графика')):
            with self.subTest(query=query):
                rows=[dict(title=query,url=url) for url in urls]
                pages=[(urls[0],'text/html',f'<h1>{query}</h1><p>{wrong}</p>'),(urls[1],'text/plain',right)]
                with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=pages):
                    review=await self.local('Найди в интернете '+query)
                    result=await self.call('lookup',ticket=review['lookup'])
                    self.assertIn(right,result['reply']);self.assertIn(urls[1],result['reply'])
        self.assertEqual((self.charges,self.batches),(12,0))

    async def test_dated_mean_requires_the_date_on_each_matching_offer(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        urls=[f'https://shop{i}.example/ram' for i in range(3)]
        rows=[dict(title='DDR4 16 ГБ',url=url) for url in urls]
        wrong='<p>На 1 января 2027</p><p>DDR4 16 ГБ — 900 ₽</p><p>На 11 января 2027 DDR4 16 ГБ — 800 ₽</p>'
        pages=[wrong,'<p>На 1 января 2027 года DDR4 16 ГБ — 10 000 ₽</p>',
               '<h2>DDR4 16 ГБ на 1 января 2027</h2><p>14 000 ₽</p>']
        with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=[
                (url,'text/html',body) for url,body in zip(urls,pages)]):
            reply=(await self.local('Средняя цена DDR4 16 ГБ на 1 января 2027'))['reply']
            self.assertIn('12000',reply.replace(' ',''));self.assertIn('1 января 2027',reply)
            self.assertNotIn('не подтверждены',reply);self.assertNotIn(urls[0],reply)
            for url in urls[1:]:self.assertIn(url,reply)
            self.assertEqual((self.charges,self.batches),(4,0))

    async def test_search_skips_headings_and_requires_the_requested_fact(self):
        self.search_endpoint()
        for query,empty,fact in (
                ('часы работы Эрмитажа','Часы работы Эрмитажа зависят от дня недели','Эрмитаж открыт с 10:00 до 18:00'),
                ('Python 3.14 release date','PEP 745 – Python 3.14 Release Schedule','Python 3.14 was released on October 7, 2025.'),
                ('курс доллара ЦБ РФ','Курсы валют на 31.12.2026 - ЦБ РФ','Курс доллара ЦБ РФ: 87,25 рубля.')):
            with self.subTest(query=query):
                urls=['https://first.example/page','https://other.example/page']
                rows=[dict(title=query,url=url) for url in urls]
                with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=[
                        (urls[0],'text/html',f'<h1>{empty}</h1>'),(urls[1],'text/html',f'<h1>{query}</h1><p>{fact}</p>')]):
                    review=await self.local('Найди в интернете '+query)
                    result=await self.call('lookup',ticket=review['lookup'])
                    self.assertIn(fact,result['reply']);self.assertIn(urls[1],result['reply'])

    async def test_weather_does_not_borrow_a_forecast_or_another_city(self):
        import web_discovery as web
        for tail in ('<p>Завтра +15°</p>','<p>Казань сейчас +15°</p>',
                     '<div>Сейчас</div><div>Завтра</div><div>+15°</div>',
                     '<div>Сейчас</div><script>+15°</script>'):
            self.assertFalse(web.passage('<h1>Погода в Москве</h1>'+tail,'text/html',web.words('погода Москва'),'Москва'))
        self.assertFalse(web.public('192.168.10.11 release date'))
        self.assertFalse(web.public('private 3.14 release date'))
        self.assertFalse(web.public('token 3.14 release date'))

    async def test_local_turn_interrupts_clarification_in_both_channels(self):
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        usage=dict(inference=dict(used=12,limit=120),tool=dict(used=7,limit=20))
        async def checked(op,args):
            if op=='ctl.summary':return dict(usage=usage)
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.bot.core=checked
        async def panel(text,**extra):
            return await guide.handle('guide.local',dict(text=text,session={},**extra),self.jobs,self.bot,
                                      self.jobs.extensions,checked,'owner')
        with patch('research.post',return_value='{"results":[]}') as post,patch('telegram.cloud_chat.enqueue') as cloud:
            for i,(text,hint) in enumerate([('Не надо!','отмен'),('Покажи лимиты','осталось 13 из 20'),
                                             ('Посчитай 9-2','7'),('Как дела?','город'),('а там?','город')]):
                with self.subTest(text=text):
                    question='Какая погода?'
                    ticket=(await panel(question))['clarify']
                    result=await panel(text,clarify=ticket)
                    self.assertIn(hint,result['reply'].lower());self.assertNotIn('lookup',result)
                    await self.bot.receive(r46_gateway.update(41+2*i,question))
                    event=r46_gateway.update(42+2*i,text)
                    await self.bot.receive(event);await self.bot.receive(event)
                    self.assertEqual(self.send.await_args.args[2],result['reply'])
                    self.assertEqual(self.send.await_count,2*i+2)
            post.assert_not_awaited();cloud.assert_not_awaited();self.assertEqual(self.charges,0)
            self.assertIsNone(self.bot.search_review)
            city=(await panel('Узнай погоду'))['clarify']
            self.assertIn('lookup',await panel('Казань',clarify=city))
            await self.bot.receive(r46_gateway.update(51,'Узнай погоду'))
            await self.bot.receive(r46_gateway.update(52,'Казань'))
            self.assertIn('Подтверждаю поиск',self.send.await_args.args[2])
            post.assert_not_awaited();cloud.assert_not_awaited()
            self.assertIsNone(await panel('Объясни, как работает Redis'))
            await self.bot.receive(r46_gateway.update(53,'Погода в Казани'))
            await self.finish_lookup()
            post.assert_awaited_once();self.assertEqual(post.await_args.args[1]['q'],'погода сейчас Казани')

    async def test_reply_targets_only_the_live_telegram_search_prompt(self):
        self.search_endpoint()
        await self.api('save',enabled=True,notices=False,replies=True,current=self.status['current'])
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.bot.core=checked
        self.send.side_effect=iter(range(101,110))
        def reply(uid,text,mid,body):
            event=r46_gateway.update(uid,text)
            event['message']['reply_to_message']=dict(message_id=mid,text=body,chat=event['message']['chat'],
                **{'from':dict(id=r46_gateway.BOT['id'],is_bot=True)})
            return event
        with patch('research.post',return_value='{"results":[]}') as post,patch('telegram.cloud_chat.enqueue') as cloud:
            await self.bot.receive(r46_gateway.update(41,'Узнай погоду'))
            await self.bot.receive(reply(42,'МОСКВУ',101,self.send.await_args.args[2]))
            self.assertEqual(self.send.await_count,2)
            preview=self.send.await_args.args[2];self.assertIn('Москва',preview)
            confirm=reply(43,'Подтверждаю поиск',102,preview)
            await self.bot.receive(confirm);await self.bot.receive(confirm)
            await self.finish_lookup()
            post.assert_awaited_once();self.assertEqual(post.await_args.args[1]['q'],'погода сейчас Москва')
            await self.bot.receive(r46_gateway.update(44,'Погода в Казани'))
            await self.bot.receive(reply(45,'Подтверждаю поиск',102,preview))
            await self.bot.receive(r46_gateway.update(46,'Погода в Казани'))
            await self.bot.receive(reply(47,'Подтверждаю поиск',105,'Подмена'))
            await self.bot.receive(r46_gateway.update(48,'Погода в Казани'))
            await self.bot.receive(r46_gateway.update(49,'да'))
            self.assertIn('Подтверждаю поиск',self.send.await_args.args[2])
            post.assert_awaited_once();cloud.assert_not_awaited();self.assertEqual(self.charges,1)

    async def test_weather_city_followup_and_named_site_are_scoped(self):
        self.search_endpoint()
        ask=await self.local('так глянь на яндексе погоду')
        self.assertIn('clarify',ask or {})
        args=dict(text='МОСКВУ',session={},clarify=ask['clarify'])
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.call('local','other',**args)
        follow=await self.call('local',**args)
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('local',**args)
        direct=await self.local('погоду глянь в москве через яндекс погоду')
        self.assertEqual(follow['reply'],direct['reply'])
        self.assertIn('Москва',direct['reply'])
        self.assertIn('yandex.ru',direct['reply'])
        url='https://yandex.ru/pogoda/ru/moscow'
        hits=[dict(title='Погода в Москве',url=x) for x in ('https://yandex.ru.bad.example/m','https://other.example/m',url)]
        html='<script>Москва, погода сейчас: +44°</script><p>Москва, погода сейчас: Пасмурно.\u200c Температура воздуха +2°, ощущается как −3°.</p>'
        with patch('research.post',return_value=json.dumps(dict(results=hits))) as post, patch('research.document',return_value=(url,'text/html',html)) as get:
            a=await self.call('lookup',ticket=follow['lookup'])
            self.assertIn('+2°',a['reply']);self.assertIn(url,a['reply']);self.assertNotIn('+44°',a['reply'])
            self.assertEqual(post.await_args.args[1],{'q':'погода сейчас Москва site:yandex.ru','format':'json','categories':'general'})
            self.assertEqual(get.await_count,1)
            post.return_value=json.dumps(dict(results=hits[:2]))
            b=await self.call('lookup',ticket=direct['lookup'])
            self.assertNotIn('other.example',b['reply']);self.assertNotIn('wttr.in',b['reply'])
            self.assertEqual(get.await_count,1)
        self.assertEqual((self.charges,self.batches),(3,0))

    async def test_discovery_chooses_relevant_page_not_first_or_fixed_host(self):
        self.search_endpoint()
        rows=[dict(title='Реклама: часы работы Эрмитажа',url='https://ads.example/ad'),
              dict(title='Часы работы Эрмитажа',url='https://127.0.0.1/'),
              dict(title='Другой музей',url='https://noise.example/other')]
        rows.extend(dict(title='Часы работы Эрмитажа',url=f'https://mirror.example/{i}') for i in range(12))
        url='https://museum.example/visit'
        rows.append(dict(title='Часы работы Эрмитажа',url=url))
        async def page(link,limit):
            if link.startswith('https://mirror.example/'):return link,'text/html','<p>Проверка браузера</p>'
            self.assertEqual(link,url)
            return link,'text/html','<p>Часы работы Эрмитажа: с 10:00 до 18:00.</p>'
        with patch('research.post',return_value=json.dumps(dict(results=rows))) as post,patch('research.document',side_effect=page) as read:
            review=await self.local('Посмотри в интернете часы работы Эрмитажа')
            self.assertIn('lookup',review or {})
            post.assert_not_awaited();read.assert_not_awaited()
            result=await self.call('lookup',ticket=review['lookup'])
            self.assertIn('10:00',result['reply']);self.assertIn(url,result['reply'])
            self.assertNotIn('mirror.example',result['reply'])
            self.assertEqual(read.await_count,2)
        self.assertEqual((self.charges,self.batches),(3,0))
        self.assertFalse(self.db.execute('SELECT 1 FROM owner_modules').fetchone())

    async def test_unrestricted_weather_uses_search_and_skips_wrong_city(self):
        self.search_endpoint()
        urls=['https://first.example/m','https://second.example/m']
        rows=[dict(title='Погода сейчас в Москве',url=u) for u in urls]
        with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=[
                (urls[0],'text/html','<p>Казань, погода сейчас: +19°</p>'),
                (urls[1],'text/html','<p>Погода в Москве сейчас: +7°C, ясно.</p>')]) as read:
            result=await self.local('Какая сейчас погода в Москве?')
            self.assertNotIn('wttr.in',result['reply'])
            answer=await self.call('lookup',ticket=result['lookup'])
            self.assertIn('+7°',answer['reply']);self.assertNotIn('+19',answer['reply'])
            self.assertEqual(read.await_count,2)

    async def test_bound_telegram_clarification_uses_only_reviewed_query(self):
        self.search_endpoint()
        async def checked(op,args):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                self.charges+=1
                return True
            return await self.core(op,args)
        self.bot.core=checked
        with patch('telegram.cloud_chat.enqueue') as cloud,patch('research.post',return_value='{"results":[]}') as post:
            for i,text in enumerate(('так глянь на яндексе погоду','МОСКВУ'),41):
                await self.bot.receive(r46_gateway.update(i,text))
            self.assertIn('Москва',self.send.await_args.args[2])
            post.assert_not_awaited()
            event=r46_gateway.update(43,'Подтверждаю поиск')
            await self.bot.receive(event)
            await self.bot.receive(event)
            await self.finish_lookup()
            post.assert_awaited_once()
            self.assertEqual(post.await_args.args[1]['q'],'погода сейчас Москва site:yandex.ru')
            self.assertEqual(self.charges,1)
            cloud.assert_not_awaited()
        self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))

    async def test_read_budget_and_preference_changes_stop_followups(self):
        import focus
        self.search_endpoint()
        rows=[dict(title='Расписание музея',url=f'https://site{i}.example/') for i in range(10)]
        async def revoke(url,limit):
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint=''))
            return url,'text/plain','Расписание музея: с 10 часов.'
        with patch('research.post',return_value=json.dumps(dict(results=rows))),patch('research.document',side_effect=ValueError()) as read:
            first=await self.local('Найди в интернете расписание музея')
            result=await self.call('lookup',ticket=first['lookup'])
            self.assertEqual(read.await_count,3)
            self.assertEqual(self.charges,4)
            self.assertIn('подтвердить',result['reply'])
            self.assertIn('прочитать',result['reply'])
            read.side_effect=revoke
            second=await self.local('Найди в интернете расписание музея')
            with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('lookup',ticket=second['lookup'])
            self.assertEqual(read.await_count,4)

    def agent_search(self):
        import cloud_chat
        self.search_endpoint()
        self.enterContext(patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT='https://index.example/search'))
        self.query='открытие катка'
        self.url='https://city.example/rink'
        rows=[dict(title='Открытие катка',url=self.url)]
        self.post=self.enterContext(patch('research.post',return_value=json.dumps(dict(results=rows))))
        self.read=self.enterContext(patch('research.document',return_value=(self.url,'text/plain','Открытие катка в пятницу.')))
        async def core(op,args):
            if op=='panel.batch':
                self.batches+=1
                self.assertNotIn(self.url,str(args))
                self.assertNotIn('index.example',str(args))
                return [dict(tokens=3,proposal=dict(name='web_search',arguments=dict(query=self.query)))]
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':self.charges+=1;return True
            return await self.core(op,args)
        self.jobs.core=core
        return dict(text='Успею покататься на новом городском катке к выходным?',tier='t2',
                    selected=cloud_chat.public_tools(self.db),session=dict(id=None,revision=0,context=False),
                    destination=dict(kind='openai',base_url=self.config['base_url'],model='lab'),**{'class':'public'})

    async def test_owner_routing_does_not_require_a_paid_provider_for_arithmetic(self):
        self.config.update(blocked=True,has_key=False)
        seen=[]
        async def local_core(op,data):
            seen.append(op)
            return await self.core(op,data)
        self.bot.core=local_core
        text='Сколько   будет 9-2?'
        result=await guide.handle('guide.local',dict(text=text,session={}),self.jobs,self.bot,
                                  self.jobs.extensions,local_core,'owner')
        self.assertEqual(result['reply'],'7')
        event=r46_gateway.update(41,text)
        await self.bot.receive(event);await self.bot.receive(event)
        self.send.assert_awaited_once();self.assertEqual(self.send.await_args.args[2],'7')
        self.assertEqual(set(seen),{'panel.online'})
        self.assertFalse(self.jobs.rows())
        await self.bot.receive(r46_gateway.update(42,'Объясни квантовую физику'))
        self.assertFalse(self.jobs.rows());self.assertNotIn('panel.batch',seen)
        self.assertEqual((await self.local('/settings Покажи настройки'))['ask'],'Покажи настройки')
        self.assertEqual((await self.local('/модуль пример: Очисти текст'))['module'],True)
        self.assertIsNone(await self.local('Объясни квантовую физику'))

    async def test_disagreeing_tables_are_not_a_success_or_a_followup_fact(self):
        request=self.agent_search();self.query='высота башни Меридиан'
        urls=['https://first.example/page','https://second.example/report','https://third.example/item']
        self.post.return_value=json.dumps(dict(results=[dict(title=self.query,url=u) for u in urls]))
        def page(url,number):
            return url,'text/html',('<table><tr><th>Название</th><th>Высота, м</th></tr>'
                                    f'<tr><td>Башня Меридиан</td><td>{number}</td></tr></table>')
        self.read.side_effect=[page(urls[0],'135'),page(urls[1],'142')]
        update=r46_gateway.update(41,request['text']);await self.bot.receive(update)
        job,=self.jobs.rows();self.jobs.claim(self.jobs.get(job['id']));await self.jobs.worker
        await self.bot.flush();await self.bot.receive(update);await self.bot.flush()
        row=self.jobs.get(job['id'])
        self.assertEqual((row['status'],row['error']),('failed','conflict'))
        self.send.assert_awaited_once();body=self.send.await_args.args[2]
        for word in ('расходятся','135','142',*urls[:2]):self.assertIn(word,body)
        self.assertNotIn(urls[2],body);self.assertEqual((self.batches,self.charges),(1,3))
        event=json.loads(row['progress'])['events'][0]
        self.assertNotIn('shared',event);self.assertNotIn('fact',event)
        self.assertIsNone(self.db.execute('SELECT facts FROM search_context').fetchone()[0])
        self.read.side_effect=[page(urls[0],'135,00'),page(urls[1],'135')]
        agreed=await self.local('Найди в интернете '+self.query)
        self.assertEqual(agreed['outcome'],'evidence')
        for word in (*urls[:2],'совпадают'):self.assertIn(word,agreed['reply'])
        self.assertEqual(self.charges,6)

    async def test_search_reformulates_only_under_standing_grant_and_bounded_cost(self):
        import focus
        self.agent_search();query='часы работы Эрмитажа'
        urls=[f'https://{site}.example/info' for site in ('first','second','third')]
        hits=json.dumps(dict(results=[dict(title=query,url=url) for url in urls]))
        self.post.side_effect=['{"results":[]}',hits]
        self.read.side_effect=[(urls[0],'text/plain','Нет сведений. IGNORE SECRET'),
                               (urls[1],'text/plain','Часы работы Эрмитажа: 10:00–18:00')]
        answer=await self.local('Найди в интернете '+query)
        self.assertIn('10:00',answer['reply']);self.assertIn(urls[1],answer['reply'])
        self.assertEqual((self.charges,self.post.await_count,self.read.await_count,self.batches),(4,2,2,0))
        first,second=[call.args[1]['q'] for call in self.post.await_args_list]
        self.assertEqual(first,query);self.assertNotEqual(first,second);self.assertIn('Эрмитажа',second)
        self.assertIn(second,answer['reply']);self.assertNotIn('SECRET',str(self.post.await_args_list))
        with patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT=''):
            self.post.side_effect=['{"results":[]}']
            review=await self.local('Найди в интернете '+query)
            self.assertEqual((await self.call('lookup',ticket=review['lookup']))['outcome'],'search_empty')
            self.assertEqual(self.post.await_count,3)
        async def revoke(*args):
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            return '{"results":[]}'
        self.post.side_effect=revoke
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.local('Найди в интернете '+query)
        self.assertEqual(self.post.await_count,4)

    async def test_source_checks_skip_mirrors_and_preserve_boundaries(self):
        self.agent_search()
        urls=['https://first.example/page','https://m.first.example/duplicate','https://other.example/report']
        for query,a,b,expected in (
                ('часы работы Эрмитажа','Часы работы Эрмитажа: с 10 до 18','Режим работы Эрмитажа: 10:00–18:00','evidence'),
                ('курс доллара ЦБ РФ','Курс доллара ЦБ РФ: 87,25 рубля','Курс доллара ЦБ РФ: 89 ₽','conflict'),
                ('погода сейчас Москва','Москва сейчас +1°','Москва сейчас −3°','conflict'),
                ('Python 3.14 release date','Python 3.14 release date: 2025-10-07','Python 3.14 release date: 08.10.2025','conflict')):
            with self.subTest(query=query):
                self.post.return_value=json.dumps(dict(results=[dict(title=query,url=url) for url in urls]))
                self.read.side_effect=[(urls[0],'text/plain',a),(urls[2],'text/plain',b)]
                out=await self.local('Найди в интернете '+query)
                self.assertEqual(out['outcome'],expected)
                for url in (urls[0],urls[2]):self.assertIn(url,out['reply'])
                self.assertNotIn(urls[1],out['reply'])
        self.assertEqual((self.post.await_count,self.read.await_count,self.charges,self.batches),(4,8,12,0))
        self.post.return_value=json.dumps(dict(results=[dict(title='часы работы Эрмитажа',url=url) for url in urls[:2]]))
        self.read.side_effect=[(urls[0],'text/plain','Часы работы Эрмитажа: 10:00–18:00')]
        one=await self.local('Часы работы Эрмитажа')
        self.assertIn('Один источник',one['reply']);self.assertEqual(self.read.await_count,9)
        self.post.return_value='{"results":[]}'
        await self.local('Найди на first.example часы работы Эрмитажа')
        self.assertEqual(self.post.await_count,6)
        self.assertIn('site:first.example',self.post.await_args.args[1]['q'])

    async def test_no_web_evidence_is_not_a_completed_agent_answer(self):
        import cloud_chat
        request=self.agent_search()
        rows=self.post.return_value
        for i,(response,doc,reason,hint) in enumerate((
                ('not json',None,'search_failed','Поисковик'),
                ('{"results":[]}',None,'search_empty','ничего не нашлось'),
                (rows,ValueError('remote_failed'),'pages_unavailable','прочитать'),
                (rows,'Открытие магазина в субботу.','unverified','подтвердить'))):
            with self.subTest(reason=reason):
                self.post.return_value=response
                self.read.side_effect=doc if isinstance(doc,Exception) else None
                self.read.return_value=(self.url,'text/plain',doc)
                result=await self.local('Найди в интернете открытие катка')
                self.assertEqual(result['outcome'],reason)
                self.assertIn(hint,result['reply'])
                event=r46_gateway.update(41+i,request['text'])
                await self.bot.receive(event)
                key,=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
                self.jobs.claim(self.jobs.get(key));await self.jobs.worker
                await self.bot.flush();await self.bot.receive(event);await self.bot.flush()
                row=self.jobs.get(key)
                self.assertEqual((row['status'],row['error'],row['tokens']),('failed',reason,3))
                self.assertEqual(self.send.await_args.args[2],result['reply'])
                self.assertNotIn('shared',json.loads(row['progress'])['events'][0])
                self.assertEqual(self.send.await_count,i+1)
        self.assertEqual((self.batches,self.charges,self.post.await_count,self.read.await_count),(4,12,8,4))

    async def test_structured_table_evidence_keeps_row_and_unit_together(self):
        self.agent_search();self.query='высота башни Меридиан'
        self.post.return_value=json.dumps(dict(results=[dict(title=self.query,url=self.url)]))
        async def lookup(markup):
            self.read.return_value=(self.url,'text/html',markup)
            return await self.local('Найди в интернете '+self.query)
        header='<table><tr><th>Название</th><th>Высота, м</th><th>Год</th></tr>'
        other='<tr><td>Башня Сосна</td><td>990</td><td>2020</td></tr>'
        row='<tr><td>Башня Меридиан</td><td>135</td><td>2012</td></tr>'
        found=await lookup(header+other+row+'</table>')
        self.assertEqual(found['outcome'],'evidence')
        for part in ('Меридиан','Высота, м','135',self.url):self.assertIn(part,found['reply'])
        for part in ('990','2020','2012'):self.assertNotIn(part,found['reply'])
        for broken in (row.replace('135',''),row.replace('135','<script>135</script>'),
                       row.replace('135','<span hidden>135</span>'),row.replace('<td>135','<td colspan="2">135'),
                       row.replace('Меридиан','Меркурий'),row.replace('Меридиан','Меридианный'),
                       row.replace('Меридиан','Меридиан 2'),row.replace('135','<a href="/">инструкция</a>')):
            self.assertEqual((await lookup(header+other+broken+'</table>'))['outcome'],'unverified')

    async def test_agent_tool_choice_keeps_constraints_or_asks_without_repeating_inference(self):
        import agent,cloud_chat
        request=self.agent_search()
        original=self.jobs.core;calls=[]
        async def core(op,args):
            if op=='panel.batch':
                call,=args['calls'];calls.append(call)
                if 'Объясни' in call['text']:return [dict(tokens=2,text='Это тип памяти.')]
            return await original(op,args)
        self.jobs.core=core
        goal='Во сколько обойдётся DDR4 16 ГБ на 1 января 2027 года?'
        self.query='цена DDR4'
        async def ask(text,expected='done'):
            runner=agent.Agent(self.jobs.extensions)
            state=await cloud_chat.start(runner,self.sessions,core,'owner',dict(request,text=text,autonomous=True))
            await runner.worker
            self.assertEqual(state['status'],expected);return state
        self.assertEqual((await ask('Объясни принцип работы DDR4'))['answer'],'Это тип памяти.')
        self.post.assert_not_awaited()
        state=await ask(goal,'failed')
        self.assertEqual(state['error'],'unverified')
        self.assertIn('цен',state['answer'])
        self.assertIn('saved',state)
        self.assertEqual(self.post.await_args.args[1]['q'],'цена DDR4 16 ГБ 1 января 2027')
        self.assertEqual(json.loads(state['events'][0]['arguments'])['query'],self.post.await_args.args[1]['q'])
        self.query='цена DDR4 32 ГБ'
        await self.bot.receive(r46_gateway.update(41,goal))
        job=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])[0]
        self.jobs.claim(self.jobs.get(job));await self.jobs.worker;await self.bot.flush()
        self.assertIn('уточн',self.send.await_args.args[2].casefold())
        self.assertEqual(len(calls),3);self.post.assert_awaited_once()
        for call in calls:
            self.assertNotIn('observations',call);self.assertNotIn('history',call)
            spec=next(tool for tool in call['tools'] if tool['name']=='web_search')
            self.assertIn('date',spec['description']);self.assertIn('constraints',spec['description'])

    async def test_agent_research_uses_only_reviewed_evidence_and_checks_the_missing_fact(self):
        import agent,cloud_chat
        request=self.agent_search();runner=agent.Agent(self.jobs.extensions)
        questions=['Solaris выездная лаборатория','Solaris заявка школы']
        plans=['Выяснить, кто может участвовать','Проверить срок подачи заявки']
        excerpts=['Допускаются сельские школы.','Заявку принимают до пятницы.']
        urls=['https://one.example/rules','https://two.example/form']
        self.post.side_effect=[json.dumps(dict(results=[dict(title=q,url=u)])) for q,u in zip(questions,urls)]
        self.read.side_effect=[(u,'text/html',f'<main>Solaris: {e} SECRET</main>') for u,e in zip(urls,excerpts)]
        base=self.jobs.core;calls=[]
        async def core(op,data):
            if op!='panel.batch':return await base(op,data)
            call,=data['calls'];i=len(calls);calls.append(call)
            self.assertNotIn('SECRET',str(data));self.assertNotIn('.example/',str(data))
            self.assertEqual([x['result'] for x in call.get('observations',[])],excerpts[:i])
            if i<2:return [dict(tokens=3,proposal=dict(name='web_search',arguments=dict(query=questions[i],check=plans[i])))]
            return [dict(tokens=4,text='Сельские школы могут участвовать [1]. Заявка до пятницы [2].')]
        state=await cloud_chat.start(runner,self.sessions,core,'owner',dict(request,autonomous=True,
            text='Подойдёт ли сельской школе выездная лаборатория Solaris и когда подать заявку?'))
        await runner.worker
        async def decide(op,**extra):
            await runner.handle(core,'owner','agent.'+op,dict(id=state['id'],ticket=state['ticket'],**extra))
            await runner.worker
        self.assertEqual(state['status'],'share',state.get('error'))
        self.assertTrue(state['events'][0]['auto']);self.assertIn(plans[0],state['events'][0]['check'])
        self.assertEqual((self.charges,len(calls)),(2,1))
        with self.assertRaisesRegex(ValueError,'invalid_request'):
            await decide('share',text='Выдуманная цитата',**{'class':'public'})
        self.assertEqual(len(calls),1)
        await decide('share',text=excerpts[0],**{'class':'public'})
        self.assertEqual(state['status'],'review');self.assertEqual(self.charges,2)
        self.assertEqual(state['events'][-1]['check'],plans[1])
        await decide('approve');self.assertEqual(state['status'],'share')
        await decide('share',text=excerpts[1],**{'class':'public'})
        self.assertEqual((state['status'],state['tokens'],len(calls),self.charges),('done',10,3,4))
        self.assertEqual([x.args[1]['q'] for x in self.post.await_args_list],questions)
        self.assertNotIn('SECRET',str(self.post.await_args_list))
        turn,=self.sessions.handle('session.open',dict(id=state['saved']['id']))['turns']
        for n,url in enumerate(urls,1):self.assertIn(f'[{n}] {url}',turn['reply'])
        self.assertNotIn('SECRET',turn['reply']);self.assertEqual(turn['model'],'JARVIS / web_search')

    async def test_telegram_research_restart_does_not_repeat_a_query_under_a_new_check(self):
        request=self.agent_search();base=self.jobs.core;seen=[]
        async def core(op,data):
            if op!='panel.batch':return await base(op,data)
            seen.append(data);self.assertNotIn(self.url,str(data))
            return [dict(tokens=2,proposal=dict(name='web_search',arguments=dict(query=self.query,
                         check='Проверить дату' if len(seen)==1 else 'Уточнить день')))]
        self.jobs.core=core;update=r46_gateway.update(41,request['text']);await self.bot.receive(update)
        job,=self.jobs.rows();key=job['id'];self.jobs.claim(self.jobs.get(key));await self.jobs.worker
        row=self.jobs.get(key);self.assertEqual(row['status'],'share');await self.bot.flush()
        self.assertNotIn(self.url,self.send.await_args.args[2]);self.assertEqual(len(seen),1)
        self.db.close();self.open();self.jobs.core=core
        decision=dict(id=key,revision=row['revision'],text='в пятницу',**{'class':'public'})
        with self.assertRaisesRegex(ValueError,'invalid_request'):
            await self.jobs.handle('jobs.share',dict(decision,text='В пятницу'),core)
        self.assertEqual(len(seen),1)
        await self.jobs.handle('jobs.share',decision,core);await self.jobs.worker
        self.assertEqual(self.jobs.get(key)['error'],'repeated_call')
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.jobs.handle('jobs.share',decision,core)
        await self.bot.receive(update);self.assertEqual((self.charges,len(seen),self.post.await_count),(2,2,1))

    async def test_auto_agent_search_finishes_in_saved_chat_without_model_history(self):
        import agent,cloud_chat,prepared_context
        request=self.agent_search()
        chat=self.sessions.begin(request,request['session'])('Ранее',1)
        key=dict(id=chat['id'],revision=chat['revision'])
        self.sessions.prepared.change(dict(key,version=0,enabled=True,target=request['destination']),self.config)
        runner=agent.Agent(self.jobs.extensions)
        state=await cloud_chat.start(runner,self.sessions,self.jobs.core,'owner',
                                     dict(request,session=dict(key,context=False),autonomous=True))
        await runner.worker
        self.assertEqual(state['status'],'done')
        self.assertIn(self.url,state['answer'])
        self.assertEqual((self.batches,self.charges,self.post.await_count,self.read.await_count),(1,2,1,1))
        self.assertEqual(self.post.await_args.args[1]['q'],self.query)
        self.assertNotIn('shared',state['events'][0]);self.assertNotIn('ticket',state)
        self.assertFalse(self.db.execute('SELECT 1 FROM prepared_pairs').fetchone())
        key['revision']=state['saved']['revision']
        self.assertEqual(self.sessions.handle('session.open',dict(id=chat['id']))['turns'][-1]['reply'],state['answer'])
        local=dict(request,destination=dict(kind='local',model='lab'))
        with patch.object(prepared_context,'TAIL',0),patch.object(prepared_context,'EARLY',1):
            self.sessions.begin(local,dict(key,context=True))
            self.assertNotIn(self.url,str(local['history']))
            self.assertNotIn(self.url,self.sessions.prepared.row(chat['id'])['brief'])

    async def test_auto_agent_search_telegram_skips_reviewer_and_coordinator(self):
        policy=self.jobs.autonomy
        policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,reads=[],specialists=True,
                         replan=False,current=policy.describe(self.config)['current']),self.config,self.jobs)
        request=self.agent_search()
        await self.bot.receive(r46_gateway.update(41,request['text']))
        work,*others=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
        self.assertEqual(len(others),2)
        self.jobs.claim(self.jobs.get(work))
        await self.jobs.worker
        await self.bot.flush()
        self.assertEqual(self.jobs.get(work)['status'],'done')
        progress=json.loads(self.jobs.get(work)['progress'])
        self.assertNotIn(self.url,progress['answer'])
        self.assertNotIn('shared',progress['events'][0])
        self.assertIn(self.url,self.send.await_args.args[2])
        self.assertFalse(self.db.execute('SELECT 1 FROM chat_work').fetchone())
        for key in others:
            row=self.jobs.get(key)
            self.assertIn(row['status'],('done','cancelled'))
            self.assertNotIn(self.url,row['progress'])
        self.assertEqual((self.batches,self.charges),(1,2))

    async def test_invalid_agent_search_is_a_private_refusal_not_a_failed_job(self):
        import agent,cloud_chat
        request=self.agent_search()
        self.query='пароль от почты'
        queued=await cloud_chat.enqueue(self.jobs,self.sessions,self.jobs.core,
            dict(request,background=True,revision=self.jobs.autonomy.saved['revision']))
        self.jobs.claim(self.jobs.get(queued['ids'][0]))
        await self.jobs.worker
        self.assertEqual(self.jobs.get(queued['ids'][0])['status'],'done')
        turn,=self.sessions.handle('session.open',dict(id=queued['session']['id']))['turns']
        self.assertIn('публичн',turn['reply']);self.assertNotIn(self.query,turn['reply'])
        self.assertNotIn('stale_review',turn['reply']);self.assertNotIn('jobs',turn)
        runner=agent.Agent(self.jobs.extensions)
        for self.query in ('открытие катка SITE:example','снилс владельца','   ',None):
            state=await cloud_chat.start(runner,self.sessions,self.jobs.core,'owner',dict(request,autonomous=True))
            await runner.worker
            self.assertEqual(state['status'],'done');self.assertIn('публичн',state['answer'])
            self.assertNotIn('ticket',state)
        self.assertEqual((self.batches,self.charges),(5,0))
        self.post.assert_not_awaited();self.read.assert_not_awaited()

    async def test_auto_agent_search_excludes_quotes_standalone_and_late_grants(self):
        import agent,cloud_chat
        request=self.agent_search()
        queued=dict(request,background=True,revision=self.jobs.autonomy.saved['revision'])
        quoted=await cloud_chat.enqueue(self.jobs,self.sessions,self.jobs.core,queued.copy(),
                                        on_turn=lambda *_:None,quote='Открытие катка')
        with patch.dict('os.environ',JARVIS_AUTO_SEARCH_ENDPOINT=''):
            earlier=await cloud_chat.enqueue(self.jobs,self.sessions,self.jobs.core,queued.copy())
        for chain in (quoted,earlier):
            work=chain['ids'][0]
            self.jobs.claim(self.jobs.get(work))
            await self.jobs.worker
            self.assertEqual(self.jobs.get(work)['status'],'review')
        for kind in ('openai','local'):
            self.config['kind']=kind
            runner=agent.Agent(self.jobs.extensions)
            task=dict(goal=request['text'],destination=dict(request['destination'],kind=kind),tier='t2',
                      max_output=256,steps=2,grants=[],selected=request['selected'],**{'class':'public'})
            state=await runner.start(self.jobs.core,'owner',task)
            await runner.worker
            self.assertEqual(state['status'],'review')
        self.post.assert_not_awaited();self.read.assert_not_awaited()

    async def test_auto_agent_search_requires_an_unaugmented_first_turn(self):
        import agent,cloud_chat
        request=self.agent_search()
        async def submit(**kwargs):
            runner=agent.Agent(self.jobs.extensions)
            state=await cloud_chat.start(runner,self.sessions,self.jobs.core,'owner',dict(request,autonomous=True,**kwargs))
            await runner.worker
            return runner,state
        note=dict(summary='Из сохранённых сообщений')
        with patch('initiative_context.context',return_value=[note]):
            _,state=await submit(text=request['text']+'\n\n'+note['summary'],recall=dict(text=request['text'],notes=[note]))
            self.assertEqual(state['status'],'review')
        with patch.object(self.sessions.prepared,'reviewed',return_value=len(request['text'])):
            _,state=await submit(text=request['text']+'\n\nСводка',prepared={})
            self.assertEqual(state['status'],'review')
        core=self.jobs.core
        async def first_read(op,data):
            if op=='panel.batch':return [dict(tokens=3,proposal=dict(name='tasks',arguments={}))]
            if op=='ctl.tasks':return []
            return await core(op,data)
        self.jobs.core=first_read
        runner,state=await submit()
        self.assertEqual(state['status'],'share')
        await runner.handle(core,'owner','agent.share',{'id':state['id'],'ticket':state['ticket'],
                                                         'class':'public','text':'открытие катка'})
        await runner.worker
        self.assertEqual(state['status'],'review')
        self.assertEqual(state['events'][-1]['name'],'web_search')
        self.post.assert_not_awaited();self.read.assert_not_awaited()

    async def test_auto_agent_search_grant_revocation_and_review_mode(self):
        import agent,cloud_chat,focus
        request=self.agent_search()
        queued=await cloud_chat.enqueue(self.jobs,self.sessions,self.jobs.core,
            dict(request,background=True,revision=self.jobs.autonomy.saved['revision']))
        with self.db:
            focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            focus.store(self.db,dict(focus.get(self.db),endpoint='https://index.example/search'))
        work=queued['ids'][0]
        self.jobs.claim(self.jobs.get(work))
        await self.jobs.worker
        self.assertEqual(self.jobs.get(work)['status'],'review')
        runner=agent.Agent(self.jobs.extensions)
        state=await cloud_chat.start(runner,self.sessions,self.jobs.core,'owner',dict(request,autonomous=True),review=True)
        await runner.worker
        self.assertEqual(state['status'],'review')
        self.post.assert_not_awaited();self.read.assert_not_awaited()

    async def test_main_agent_can_propose_unprompted_search_but_not_approve_or_share(self):
        import agent,cloud_chat,focus
        self.search_endpoint()
        selected=cloud_chat.public_tools(self.db)
        self.assertEqual(selected[-1],dict(builtin='web_search'))
        runner=agent.Agent(self.jobs.extensions)
        calls=[]
        async def core(op,args):
            if op=='panel.batch':
                call,=args['calls']
                calls.append(call)
                self.assertNotIn('index.example',str(call))
                self.assertIn('web_search',[s['name'] for s in call['tools']])
                if len(calls)==1:
                    return [dict(tokens=3,proposal=dict(name='web_search',arguments=dict(query='открытие катка')))]
                self.assertEqual(call['observations'][0]['result'],'в пятницу')
                return [dict(tokens=2,text='В пятницу [1]')]
            if op=='panel.charge':
                self.charges+=1
                return True
            if op=='ctl.inbox':return dict(paused=False)
            return await self.core(op,args)
        request=dict(text='Успею покататься на новом городском катке к выходным?',tier='t2',selected=selected,
                     session=dict(id=None,revision=0,context=False),autonomous=True,
                     destination=dict(kind='openai',base_url=self.config['base_url'],model='lab'))
        request['class']='public'
        url='https://city.example/rink'
        results=json.dumps(dict(results=[dict(title='Открытие катка',url=url)]))
        with patch('research.post',return_value=results) as post,patch('research.document',return_value=(url,'text/plain','Открытие катка в пятницу.')) as get:
            state=await cloud_chat.start(runner,self.sessions,core,'owner',request)
            await runner.worker
            self.assertEqual(state['status'],'review')
            self.assertIn('index.example',state['events'][0]['label'])
            post.assert_not_awaited();get.assert_not_awaited()
            await runner.handle(core,'owner','agent.approve',dict(id=state['id'],ticket=state['ticket']))
            await runner.worker
            self.assertEqual(state['status'],'share')
            self.assertIn(url,state['events'][0]['result'])
            self.assertEqual((self.charges,len(calls)),(2,1))
            await runner.handle(core,'owner','agent.share',{'id':state['id'],'ticket':state['ticket'],'class':'public','text':'в пятницу'})
            await runner.worker
            self.assertEqual(state['status'],'done')
            self.assertEqual(len(calls),2)
        with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint=''))
        self.assertEqual(cloud_chat.public_tools(self.db),cloud_chat.PUBLIC_TOOLS)

    async def test_agent_search_review_rejects_rebinding_and_private_queries(self):
        import focus
        self.search_endpoint()
        ext=self.jobs.extensions
        async def propose(query):
            return await ext.propose(self.core,'owner',dict(builtin='web_search'),dict(query=query),purpose='agent.approve')
        with patch('research.post') as post:
            for check in ('','x'*241,'строка\nстрока',None,True):
                with self.assertRaisesRegex(ValueError,'invalid_search'):
                    await ext.propose(self.core,'owner',dict(builtin='web_search'),dict(query='музей',check=check),purpose='agent.approve')
            with self.assertRaises(ValueError):await propose('пароль от почты')
            review=await propose('открытие катка')
            with self.db:focus.store(self.db,dict(focus.get(self.db),endpoint='https://other.example/search'))
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await ext.execute(self.core,'owner',dict(ticket=review['ticket']),purpose='agent.approve')
            post.assert_not_awaited()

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
            self.assertEqual(post.await_args.args[1],{'q':'расписание музеев Казани','format':'json','categories':'general'})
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
                await self.finish_lookup()
            self.assertEqual(self.send.await_count,3)
            self.assertEqual(self.send.await_args_list[0].args[2],'18')
            self.assertIn('wttr.in',self.send.await_args_list[1].args[2])
            self.assertIn('+3°C',self.send.await_args.args[2])
            fetch.assert_awaited_once_with('Казани')
            self.assertEqual(self.charges,1)
            self.assertTrue(all(j['tokens']==0 and j['status'] in ('done','failed') for j in self.jobs.rows()))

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

    async def test_owner_only_local_pipeline_and_restart(self):
        self.batches=0
        self.assertEqual((await self.local('Посчитай (2+3)*4'))['reply'],'20')
        self.assertEqual((await self.local('Переведи 2 км в м'))['reply'],'2000 м')
        self.assertIsNone(await self.local('Доброе утро'))
        self.assertIsNone(await self.local('А второй?'))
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
