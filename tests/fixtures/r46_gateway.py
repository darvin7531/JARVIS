"""One bot, one owner, one durable turn. No external traffic or inference."""
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import telegram
from extensions import Extensions
from jobs import Jobs
from sessions import Sessions

TOKEN = '123456789:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghi'
BOT = dict(id=123456789,username='JarvisFixtureBot')
USER = 12345678


def update(n,text,who=USER):
    message = dict(message_id=n,date=int(time.time()),chat=dict(type='private',id=who),text=text)
    message['from'] = dict(id=who,is_bot=False,first_name='Test')
    return dict(update_id=n,message=message)


class Gateway(unittest.IsolatedAsyncioTestCase):
    def open(self):
        self.sessions = Sessions(self.path)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.jobs = Jobs(self.db,Extensions(self.path,'http://127.0.0.1'),self.core,lambda:False)
        self.bot = telegram.Telegram(self.path,self.sessions,self.jobs,self.core)

    async def core(self,op,data):
        if op=='provider':
            return self.config
        self.assertEqual(op,'panel.online')
        return self.online

    async def api(self,op,**args):
        if op!='status':
            args.setdefault('revision',self.status['revision'])
        self.status = await self.bot.handle('telegram.'+op,args,self.core)
        self.assertNotIn(TOKEN,str(self.status))
        return self.status

    async def asyncSetUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name)
        self.config = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                           base_url='https://cloud.example',models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=256)
        self.online = True
        self.open()
        policy = self.jobs.autonomy
        policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=False,replan=False,
                         current=policy.describe(self.config)['current']),self.config,self.jobs)
        self.identify = self.enterContext(patch.object(telegram.api,'identify',return_value=BOT))
        self.send = self.enterContext(patch.object(telegram.api,'send'))
        await self.api('status')
        await self.api('connect',token=TOKEN)
        link = (await self.api('begin'))['link']
        await self.bot.receive(update(40,'/start '+link.split('start=')[1]))
        candidate = (await self.api('status'))['candidate']
        self.assertEqual(candidate['id'],USER)
        await self.api('confirm',request=candidate['request'])
        self.assertFalse(self.status['enabled'])
        await self.api('save',enabled=True,notices=False,current=self.status['current'])

    async def test_digest_review_is_single_use_and_bound_to_all_rules(self):
        import guide, focus, initiative
        self.allow_search()
        settings=focus.get(self.db)
        plan=focus.plan(settings,'Godot')
        item=self.jobs.watches.handle('watch.add',dict(topic='Godot',url='https://news.example/',query='',
            minutes=360,terms=[],background=True,initiative=plan,**{'class':'public'}))
        state=self.jobs.extensions
        request=dict(text='Сводки на 17 часов',destination=self.status['current'],public=True)
        async def core(op,data):
            if op=='panel.batch':
                call,=data['calls']
                self.assertNotIn('Godot',call['text'])
                self.assertNotIn('news.example',call['text'])
                return [dict(text='{"action":"digest","value":17}',tokens=8)]
            return await self.core(op,data)
        async def ask():
            out=await guide.handle('guide.ask',request,self.jobs,self.bot,state,core,'owner')
            self.assertEqual(focus.get(self.db)['digest'],9)
            return dict(ticket=out['ticket'])
        async def apply(data,session='owner'):
            return await guide.handle('guide.apply',data,self.jobs,self.bot,state,core,session)
        stale=await ask()
        self.jobs.watches.handle('watch.pause',dict(id=item['id'],revision=item['revision']))
        with self.assertRaisesRegex(ValueError,'stale_review'):await apply(stale)
        fresh=await ask()
        with self.assertRaisesRegex(ValueError,'stale_review'):await apply(fresh,'other')
        await apply(fresh)
        with self.assertRaisesRegex(ValueError,'stale_review'):await apply(fresh)
        self.assertEqual(focus.get(self.db)['digest'],17)
        watch,=self.jobs.watches.handle('watch.list',{})
        self.assertEqual(watch['initiative'],dict(plan,digest=17))
        self.assertFalse(watch['enabled'])
        self.assertEqual(self.jobs.autonomy.saved['revision'],1)

    async def test_capability_is_not_consent_and_no_topics_from_quotes(self):
        import chat_news
        self.allow_search()
        for query in ('Что ты умеешь?', 'Ты теперь можешь отслеживать новости про ИИ?',
                      'Ты можешь отслеживать новости?'):
            self.assertEqual(chat_news.intent(query),('help',''))
        for query in ('НовосТИ про ИИ, токен: abc','Новости про мой проект', 'Новости про ИИ и Godot'):
            self.assertEqual(chat_news.intent(query),('news',None))
        await self.bot.receive(update(41,'Ты теперь можешь отслеживать новости про ИИ?'))
        await self.bot.flush()
        self.assertIn('фоне',self.send.await_args.args[2])
        self.assertFalse(self.jobs.rows())
        self.assertEqual(self.db.execute('SELECT count(*) FROM interest_signals').fetchone()[0],0)

    async def test_mute_only_reviewed_channel_and_never_grant(self):
        import guide
        await self.api('save',enabled=True,notices=True,notice_text=True,tasks=True,task_text=True,
                       feedback=True,replies=True,current=self.status['current'])
        request=dict(text='Выключи уведомления о находках',destination=self.status['current'],public=True)
        plan=dict(action='mute',value='notices')
        async def core(op,data):
            if op=='panel.batch':return [dict(text=json.dumps(plan),tokens=9)]
            return await self.core(op,data)
        async def call(op,data):
            return await guide.handle('guide.'+op,data,self.jobs,self.bot,self.jobs.extensions,core,'session')
        preview=await call('ask',request)
        self.assertTrue(self.bot.settings['notices'])
        await call('apply',dict(ticket=preview['ticket']))
        self.assertFalse(any(self.bot.settings[k] for k in ('notices','notice_text','feedback')))
        self.assertTrue(all(self.bot.settings[k] for k in ('tasks','task_text','replies','destination')))
        for action,value in [('enable','notices'),('digest',True),('digest',24),('open','https://invalid')]:
            plan.update(action=action,value=value)
            with self.assertRaisesRegex(ValueError,'invalid_plan'):await call('ask',request)
        self.assertFalse(self.bot.settings['notices'])

    def allow_search(self):
        import focus
        policy=self.jobs.autonomy.saved
        focus.save(self.db,dict(focus.DEFAULT,history=True,public=True,endpoint='https://news.example/search',
                                policy=policy['revision']),policy)
        self.db.execute('DELETE FROM interest_scan')
        self.db.commit()

    async def test_addressed_tracking_is_local_and_durable(self):
        self.allow_search()
        req=update(41,'Можешь отслеживать теперь новости про ИИ, про ИИ технологии?')
        await self.bot.receive(req)
        await self.bot.receive(req)
        await self.bot.flush()
        self.assertFalse(self.jobs.rows(), 'direct tracking was sent to the model')
        self.send.assert_awaited_once()
        self.assertIn('искусственный интеллект',self.send.await_args.args[2].lower())
        self.assertIn('Запрос записан',self.send.await_args.args[2])
        self.db.close()
        self.open()
        await self.bot.receive(req)
        await self.bot.flush()
        self.send.assert_awaited_once()
        import focus
        with self.db:
            focus.reconcile(self.db,focus.get(self.db),int(time.time()))
        watch,=self.jobs.watches.handle('watch.list',{})
        self.assertTrue(watch['automatic'] and watch['enabled'])
        self.assertEqual(watch['query'].lower(),'искусственный интеллект')
        self.assertEqual(self.db.execute('SELECT count(*) FROM turns').fetchone()[0],1)

    async def test_source_discovery_beyond_top_ten_uses_only_the_public_topic(self):
        self.allow_search()
        calls=[]
        async def core(op,data):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                calls.append(op)
                return True
            return await self.core(op,data)
        self.bot.core=core
        hits=[dict(title=f'AI release {i}',url=f'https://wire.example/{i}') for i in range(12)]
        hits += [dict(title='AI release 2',url='https://mirror.example/2'),
                 dict(title='AI sponsored',url='https://ads.example/ad'),
                 dict(title='Godot patch',url='https://other.example/else'),
                 dict(title='AI research',url='https://lab.example/paper'),
                 dict(title='ИИ: новая модель',url='https://press.example/ai'),
                 dict(title='AI project',url='https://www.wire.example/reprint'),
                 dict(title='AI release',url='https://127.0.0.1/private')]
        with patch('research.post',return_value=json.dumps(dict(results=hits))) as post:
            for i,text in enumerate(('Последние новости про ИИ','Подбери источники по ИИ'),41):
                event=update(i,text)
                await self.bot.receive(event)
                await self.bot.receive(event)
                await self.bot.flush()
                answer=self.send.await_args.args[2]
                self.assertIn('https://lab.example/paper',answer)
                self.assertIn('https://press.example/ai',answer)
                self.assertNotIn('mirror.example',answer)
                self.assertNotIn('ads.example',answer)
                self.assertNotIn('other.example',answer)
                self.assertNotIn('127.0.0.1',answer)
                if i==41:
                    self.assertLess(answer.index('lab.example'),answer.rindex('wire.example/'))
            self.assertEqual(answer.count('wire.example'),1)
            self.assertEqual([a.args[1] for a in post.await_args_list],
                [dict(q='искусственный интеллект',format='json',time_range='week'),
                 dict(q='искусственный интеллект',format='json')])
        self.assertEqual(calls,['panel.charge']*2)
        self.assertEqual(self.send.await_count,2)
        self.assertFalse(self.jobs.rows())
        self.assertFalse(self.jobs.watches.handle('watch.list',{}))

    def test_collection_intents_require_one_public_topic(self):
        import chat_news
        for kind,text in [('saved','Покажи источники по ИИ'),('saved','Какие источники ты отслеживаешь по ИИ?'),
                          ('refresh','Обнови список источников по ИИ'),('filtered','Новости по ИИ из моих источников'),
                          ('filtered','Найди новости по ИИ по ранее подобранным источникам'),
                          ('sources','Подбери источники по ИИ')]:
            self.assertEqual(chat_news.intent(text),(kind,'искусственный интеллект'))
            self.assertEqual(chat_news.intent(text.replace('ИИ','ИИ и Godot')),(kind,None))
        self.assertIsNone(chat_news.intent('Как работают источники?'))

    async def collection(self):
        import focus
        self.allow_search()
        await self.bot.receive(update(41,'Отслеживай новости про ИИ'))
        await self.bot.flush()
        self.send.reset_mock()
        with self.db:
            focus.reconcile(self.db,focus.get(self.db),int(time.time()))
            self.db.execute("UPDATE watches SET snapshot='[\"before\"]',sources='[\"old.example\"]'")
            self.db.execute("UPDATE focus_topics SET seen='[\"headline\"]'")
        self.charges=[]
        async def core(op,data):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                self.charges.append(op)
                return True
            return await self.core(op,data)
        self.bot.core=core
        watch,=self.jobs.watches.handle('watch.list',{})
        return watch

    async def test_saved_refresh_and_strict_weekly_search(self):
        await self.collection()
        def baseline():
            return tuple(self.db.execute('SELECT snapshot,seen,due,checked FROM watches JOIN focus_topics ON watch=id').fetchone())
        before=baseline()
        async def ask(uid,text):
            event=update(uid,text)
            await self.bot.receive(event)
            await self.bot.receive(event)
            await self.bot.flush()
            self.assertEqual(self.send.await_count,uid-41)
            return self.send.await_args.args[2]
        with patch('research.post') as post:
            self.assertIn('old.example',await ask(42,'Какие источники ты отслеживаешь по ИИ?'))
            self.assertIn('Наблюдение',await ask(43,'Новости по Godot из моих источников'))
            post.assert_not_awaited()
            self.assertFalse(self.charges)
            post.return_value=json.dumps(dict(results=[dict(title='AI release',url='https://www.lab.example/a'),
                                                      dict(title='AI sponsored',url='https://ads.example/ad')]))
            self.assertIn('lab.example',await ask(44,'Обнови список источников по ИИ'))
            self.assertEqual(self.jobs.watches.handle('watch.list',{})[0]['sources'],['lab.example'])
            self.assertIn('lab.example',await ask(45,'Покажи источники по ИИ'))
            other=[dict(title='AI patch',url='https://lab.example.evil.example/a'),
                   dict(title='AI update',url='https://other.lab.example/a')]
            post.return_value=json.dumps(dict(results=other+[dict(title='AI patch',url='https://lab.example/b')]))
            answer=await ask(46,'Новости по ИИ из моих источников')
            self.assertIn('https://lab.example/b',answer)
            self.assertNotRegex(answer,'evil|other')
            post.return_value=json.dumps(dict(results=other))
            answer=await ask(47,'Найди новости по ИИ по ранее подобранным источникам')
            self.assertIn('не нашлось',answer)
            self.assertNotIn('https://',answer)
            fields=dict(q='искусственный интеллект',format='json')
            self.assertEqual([a.args[1] for a in post.await_args_list],[fields]+[dict(fields,time_range='week')]*2)
        self.assertEqual(len(self.charges),3)
        self.assertEqual(baseline(),before)
        self.assertEqual(self.db.execute('SELECT count(*) FROM turns').fetchone()[0],1)
        self.assertFalse(self.jobs.rows())

    async def test_collection_requires_live_consent_and_budget_before_post(self):
        import chat_news, focus
        await self.collection()
        request=chat_news.intent('Новости по ИИ из моих источников')
        async def deny(op,data):
            if op=='panel.charge':return False
            return await self.bot.core(op,data)
        async def revoke(op,data):
            if op=='ctl.inbox':
                with self.db:
                    focus.revoke(self.db)
            return await self.bot.core(op,data)
        with patch('research.post') as post:
            self.assertIn('Лимит',await chat_news.respond(request,self.jobs,deny,self.config))
            with self.db:
                self.db.execute("UPDATE watches SET sources='[]'")
            reply=await chat_news.respond(request,self.jobs,self.bot.core,self.config)
            self.assertIn('нет сохранённых',reply)
            request=chat_news.intent('Обнови список источников по ИИ')
            reply=await chat_news.respond(request,self.jobs,revoke,self.config)
            self.assertIn('изменились',reply)
            self.assertFalse(self.jobs.watches.handle('watch.list',{}))
            self.assertFalse(self.charges)
            post.assert_not_awaited()

    async def test_refresh_never_overwrites_on_failure_or_late_pause(self):
        import guide
        watch=await self.collection()
        async def pause(*args):
            self.jobs.watches.handle('watch.pause',dict(id=watch['id'],revision=watch['revision']))
            return json.dumps(dict(results=[dict(title='AI release',url='https://late.example/post')]))
        for effect in ('{"results":[]}',OSError(),pause):
            with patch('research.post',side_effect=effect if callable(effect) else [effect]) as post:
                result=await guide.handle('guide.local',dict(text='Обнови список источников по ИИ',session={}),
                                          self.jobs,self.bot,self.jobs.extensions,self.bot.core,'owner')
                post.assert_awaited_once()
                self.assertNotIn('late.example',result['reply'])
                self.assertEqual(self.jobs.watches.handle('watch.list',{})[0]['sources'],['old.example'])
        self.assertEqual(len(self.charges),3)

    async def test_news_search_only_topic_and_no_generation(self):
        self.allow_search()
        calls=[]
        async def core(op,data):
            if op=='ctl.inbox':return dict(paused=False)
            if op=='panel.charge':
                calls.append(op)
                return True
            return await self.core(op,data)
        self.bot.core=core
        event=update(41,'ну давай последние новости по поводу ИИ можешь мне собрать?')
        hits=json.dumps(dict(results=[dict(title='AI Research',url='https://news.example/recent'),
                                      dict(title='private',url='http://127.0.0.1/')])).encode()
        with patch('research.post',return_value=hits) as post:
            await self.bot.receive(event)
            await self.bot.receive(event)
            await self.bot.flush()
            self.assertEqual(calls,['panel.charge'])
            post.assert_awaited_once()
            self.assertEqual(post.await_args.args[:2],('https://news.example/search',
                dict(q='искусственный интеллект',format='json',time_range='week')))
        self.assertFalse(self.jobs.rows())
        self.send.assert_awaited_once()
        answer=self.send.await_args.args[2]
        self.assertIn('https://news.example/recent',answer)
        self.assertNotIn('private',answer)

    async def test_tracking_does_not_grant_search(self):
        await self.bot.receive(update(41,'Отслеживай новости про ИИ'))
        await self.bot.flush()
        self.assertFalse(self.jobs.rows())
        self.assertIn('Наблюдение',self.send.await_args.args[2])
        self.assertFalse(self.jobs.watches.handle('watch.focus',{})['history'])

    async def test_plain_cloud_turn_finishes_once_in_web_and_telegram(self):
        import cloud_chat
        calls=[]
        async def core(op,data):
            if op!='panel.batch':return await self.core(op,data)
            call,=data['calls'];calls.append(call)
            return [dict(text='Ответ '+str(len(calls)),tokens=17,estimated=True)]
        for n,prompt in enumerate(('Привет','Explain why the sky is blue'),1):
            with self.subTest(channel=n):
                if n==1:
                    data={'class':'public','text':prompt,'tier':'t2','selected':cloud_chat.PUBLIC_TOOLS,
                          'destination':self.status['current'],'session':dict(id=None,revision=0,context=False),
                          'background':True,'revision':self.jobs.autonomy.saved['revision']}
                    await cloud_chat.enqueue(self.jobs,self.sessions,core,data)
                else:
                    event=update(41,prompt)
                    await self.bot.receive(event)
                work=self.db.execute('SELECT chat,jobs FROM chat_work ORDER BY rowid DESC LIMIT 1').fetchone()
                ids=json.loads(work['jobs'])
                self.db.close();self.open();self.jobs.core=core
                self.jobs.claim(self.jobs.get(ids[0]));await self.jobs.worker
                self.assertEqual(len(calls),n)
                self.assertNotIn('history',calls[-1]);self.assertNotIn('observations',calls[-1])
                self.assertIn(prompt,calls[-1]['text']);self.assertIn('tools',calls[-1])
                self.assertEqual(self.jobs.get(ids[0])['status'],'done')
                self.assertEqual(len(ids),1)
                self.db.close();self.open()
                if n==2:await self.bot.receive(event)
                await self.bot.flush();await self.bot.flush()
                turn,=self.sessions.handle('session.open',dict(id=work['chat']))['turns']
                self.assertEqual((turn['reply'],turn['tokens'],turn['estimated']),('Ответ '+str(n),17,True))
                self.assertNotIn('jobs',turn)
                self.assertEqual(self.send.await_count,n-1)
        self.send.assert_awaited_once_with(TOKEN,USER,'Ответ 2')

    async def test_plain_answer_cannot_invent_a_tool_citation(self):
        async def core(op,data):
            if op!='panel.batch':return await self.core(op,data)
            return [dict(text='Unverified claim [1]',tokens=11)]
        await self.bot.receive(update(41,'Describe a lighthouse'))
        job,=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
        self.jobs.core=core
        self.jobs.claim(self.jobs.get(job));await self.jobs.worker
        self.assertEqual(self.jobs.get(job)['error'],'missing_evidence')
        await self.bot.flush();self.send.assert_awaited_once()
        self.assertNotIn('Unverified',self.send.await_args.args[2])
        self.assertEqual(self.jobs.get(job)['tokens'],11)

    async def test_mixed_usage_survives_queue_and_restart_in_both_history_views(self):
        import history_pages
        policy=self.jobs.autonomy
        policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,reads=[],specialists=True,
                         replan=False,current=policy.describe(self.config)['current']),self.config,self.jobs)
        check='{"accept":true,"feedback":""}'
        for uid,estimated in enumerate((0,1,2,3,4,None),41):
            with self.subTest(estimated=estimated):
                calls=[]
                async def core(op,data):
                    if op!='panel.batch':return await self.core(op,data)
                    call,=data['calls'];i=len(calls);calls.append(call)
                    reply=dict(text=('draft',check,'review',check,'final')[i],tokens=10+i)
                    if i==estimated:reply['estimated']=True
                    return [reply]
                event=update(uid,'Describe a lighthouse')
                await self.bot.receive(event)
                work,review,join=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
                for i,key in enumerate((work,work,review,review,join)):
                    self.jobs.core=core
                    row=self.jobs.get(key)
                    if i==0:self.jobs.claim(row)
                    else:self.jobs.claim_wave([row])
                    await self.jobs.worker
                    self.db.close();self.open()
                await self.bot.receive(event);await self.bot.flush();await self.bot.flush()
                self.assertEqual(len(calls),5);self.assertEqual(self.send.await_count,uid-40)
                self.assertEqual(self.send.await_args.args[2],'final')
                request=dict(id=self.bot.channel()['room'])
                for chat in (self.sessions.handle('session.open',request),history_pages.page(self.sessions,request)):
                    turn=chat['turns'][-1]
                    self.assertEqual((turn['reply'],turn['tokens']),('final',60))
                    self.assertIs(turn.get('estimated',False),estimated is not None)
                for key,expected in ((work,estimated in (0,1)),(review,estimated in (2,3)),(join,estimated==4)):
                    job=await self.jobs.handle('jobs.open',dict(id=key),core)
                    self.assertIs(job.get('estimated',False),expected)

    async def test_settled_failure_is_not_an_invitation_to_retry(self):
        event=update(41,'Describe a lighthouse')
        await self.bot.receive(event)
        work,=json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0])
        calls=[]
        async def core(op,data):
            if op!='panel.batch':return await self.core(op,data)
            calls.append(op);return [dict(error='usage_estimated',tokens=81,estimated=True)]
        self.jobs.core=core
        self.jobs.claim(self.jobs.get(work));await self.jobs.worker
        self.db.close();self.open()
        await self.bot.receive(event);await self.bot.flush();await self.bot.flush()
        self.assertEqual(calls,['panel.batch']);self.send.assert_awaited_once()
        reply=self.send.await_args.args[2]
        self.assertNotIn('usage_estimated',reply);self.assertIn('по оценке',reply)
        self.assertIn('не повторялся',reply)
        turn,=self.sessions.handle('session.open',dict(id=self.bot.channel()['room']))['turns']
        self.assertEqual((turn['reply'],turn['tokens'],turn['estimated']),(reply,81,True))
        print('Estimated usage: one model call, one Telegram reply, estimate retained after restart')

    async def test_budget_message_does_not_expose_a_raw_code_or_replay(self):
        event=update(41,'What changed?')
        await self.bot.receive(event)
        work,=self.db.execute('SELECT jobs FROM chat_work').fetchall()
        for job in json.loads(work['jobs']):
            self.jobs.finish(self.jobs.get(job),'failed',error='budget_exhausted')
        await self.bot.receive(event)
        await self.bot.flush()
        self.send.assert_awaited_once()
        answer=self.send.await_args.args[2]
        self.assertIn('остаток токенов',answer)
        self.assertIn('лимит ответа',answer)
        self.assertNotIn('budget_exhausted',answer)

    async def test_full_telegram_room_continues_once_after_last_work_settles(self):
        import history_pages
        await self.bot.receive(update(41,'original private sentinel'))
        old=self.bot.channel()['room']
        first=self.jobs.rows()[0]['id']
        self.jobs.finish(self.jobs.get(first),'done',progress=dict(answer='original answer',tokens=7))
        await self.bot.flush()
        with self.db:
            self.db.executemany('INSERT INTO turns VALUES(?,?,?,?,?,?)',
                [(old,n,'lab',0,'x','y') for n in range(2,512)])
            self.db.execute('UPDATE chats SET count=511,bytes=bytes+1020 WHERE id=?',(old,))
        await self.bot.receive(update(42,'last question'))
        last=self.jobs.rows()[0]['id']
        self.assertEqual(self.sessions.get(old)['count'],512)
        event=update(43,'new question')
        self.assertIs(await self.bot.receive(event),False)
        self.assertEqual(self.bot.channel()['offset'],43)
        self.assertEqual(self.bot.channel()['room'],old)
        self.jobs.finish(self.jobs.get(last),'done',progress=dict(answer='old end',tokens=5))
        await self.bot.receive(event)
        new=self.bot.channel()['room'];self.assertNotEqual(new,old)
        self.assertEqual(self.bot.channel()['offset'],44)
        self.db.close();self.open();await self.bot.receive(event)
        job,=[j for j in self.jobs.rows() if j['status']=='queued']
        calls=[]
        async def core(op,args):
            if op!='panel.batch':return await self.core(op,args)
            calls.append(args);return [dict(text='new answer',tokens=3)]
        self.jobs.core=core;self.jobs.claim(self.jobs.get(job['id']));await self.jobs.worker
        self.assertEqual(len(calls),1);self.assertNotIn('private sentinel',str(calls));self.assertNotIn('old end',str(calls))
        await self.bot.flush();await self.bot.flush();await self.bot.flush()
        self.assertEqual([x.args[2] for x in self.send.await_args_list],['original answer','old end','new answer'])
        a=history_pages.page(self.sessions,dict(id=old));b=self.sessions.handle('session.open',dict(id=new))
        self.assertEqual((a['next'],b['previous'],a['count'],b['count']),(new,old,512,1))
        self.assertEqual((a['turns'][-1]['reply'],b['turns'][0]['reply']),('old end','new answer'))
        self.assertEqual([(i['chat'],i['seq']) for i in (await self.api('status'))['deliveries']],[(new,1),(old,512),(old,1)])
        self.sessions.handle('session.delete',dict(id=old,revision=a['revision']))
        self.assertNotIn('previous',self.sessions.get(new));self.assertEqual(self.bot.channel()['room'],new)
        self.assertFalse(self.db.execute('PRAGMA foreign_key_check').fetchall())

    async def test_telegram_total_limit_never_rotates_or_discards_history(self):
        await self.bot.receive(update(41,'keep this question'))
        job,=self.jobs.rows();self.jobs.finish(self.jobs.get(job['id']),'done',progress=dict(answer='keep',tokens=1))
        await self.bot.flush();room=self.bot.channel()['room']
        with patch('sessions.MAX_TOTAL',262144),patch('sessions.MAX_THREAD',262144):
            await self.bot.receive(update(42,'no space'))
        self.assertIn('хранилище',self.send.await_args.args[2].lower())
        self.assertEqual(len(self.jobs.rows()),1);self.assertEqual(self.bot.channel()['room'],room)
        self.assertEqual(self.sessions.handle('session.open',dict(id=room))['turns'][0]['reply'],'keep')
        self.assertEqual(len(self.sessions.listing('')),1)

    async def test_only_linked_chat_and_no_replay_after_restart(self):
        await self.bot.receive(update(41,'not ours',who=12345679))
        group = update(42,'group')
        group['message']['chat']['type'] = 'group'
        await self.bot.receive(group)
        self.assertFalse(self.jobs.rows())
        event = update(43,'What changed?')
        await self.bot.receive(event)
        work, = self.db.execute('SELECT * FROM chat_work').fetchall()
        chat = self.sessions.get(work['chat'])
        self.assertEqual(chat['title'],'Telegram')
        mapped = self.db.execute('SELECT job FROM telegram_jobs WHERE bot=? AND update_id=?',
                                 (BOT['id'],43)).fetchall()
        self.assertCountEqual([row[0] for row in mapped],json.loads(work['jobs']))
        self.db.close()
        self.open()
        await self.bot.receive(event)
        self.assertEqual(len(self.jobs.rows()),len(json.loads(work['jobs'])))
        for job in json.loads(work['jobs']):
            self.jobs.finish(self.jobs.get(job),'done',progress=dict(answer='Only once',tokens=7))
        await self.bot.flush()
        await self.bot.flush()
        self.send.assert_awaited_once_with(TOKEN,USER,'Only once')
        self.assertEqual(self.sessions.get(chat['id'])['count'],1)
        self.assertNotIn(TOKEN,self.path.joinpath('sessions.sqlite3').read_bytes().decode('latin1'))

    async def test_revoke_cancels_pending_and_discards_late_reply(self):
        await self.bot.receive(update(41,'stop this'))
        revision = self.status['revision']
        self.online = False
        await self.api('unlink')
        self.assertIsNone(self.status['linked'])
        self.assertTrue(self.jobs.rows())
        self.assertTrue(all(row['status']=='cancelled' for row in self.jobs.rows()))
        self.online = True
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.api('save',revision=revision,enabled=True,notices=True,current=self.status['current'])
        await self.bot.receive(update(42,'ignore'))
        await self.bot.flush()
        self.send.assert_not_awaited()
        await self.api('disconnect')
        self.assertFalse(self.status['bot'])
        self.assertFalse((self.path/'telegram-token.json').exists())

    async def test_revoke_while_checking_provider(self):
        original = self.bot.core
        async def revoke(op,data):
            if op=='provider':
                await self.api('unlink')
            return await original(op,data)
        self.bot.core = revoke
        await self.bot.receive(update(41,'do not queue'))
        self.assertFalse(self.jobs.rows())
        self.send.assert_not_awaited()

    async def test_notices_are_separate_and_never_include_contents(self):
        from sessions import notice
        def add():
            with self.db:
                notice(self.db,'private topic',[dict(text='sensitive',url='https://news.example/')],42)
        add()
        await self.api('save',enabled=False,notices=True,current=None)
        await self.bot.flush()
        self.send.assert_not_awaited()
        await self.bot.receive(update(42,'not for cloud'))
        self.assertFalse(self.jobs.rows())
        add()
        await self.bot.flush()
        await self.bot.flush()
        self.send.assert_awaited_once()
        token,chat,text = self.send.await_args.args
        self.assertEqual((token,chat),(TOKEN,USER))
        self.assertNotRegex(text,'private|sensitive|news.example')

    async def test_reply_receipts_survive_failures_and_are_bound_to_the_saved_turn(self):
        for uid,error,outcome in ((41,'telegram_rejected','rejected'),(42,'telegram_unavailable','unknown'),(43,None,'accepted')):
            event=update(uid,'private request')
            await self.bot.receive(event)
            for job in json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0]):
                self.jobs.finish(self.jobs.get(job),'done',progress=dict(answer='private result',tokens=7))
            async def transport(*args):
                self.assertFalse(self.db.in_transaction)
                self.assertEqual(self.bot.status()['deliveries'][0]['status'],'unknown')
                if error:raise ValueError(error)
                return 555
            self.send.side_effect=transport
            if error:
                with self.assertRaisesRegex(ValueError,error):await self.bot.flush()
            else:await self.bot.flush()
            self.db.close();self.open()
            await self.bot.receive(event);await self.bot.flush()
            history=(await self.api('status'))['deliveries']
            self.assertNotIn('private',str(history))
            self.assertEqual(len(history),uid-40)
            self.assertEqual(history[0]['status'],outcome)
            self.assertEqual((history[0]['chat'],history[0]['seq']),(self.bot.channel()['room'],uid-40))
            self.assertEqual(self.send.await_count,uid-40)
        chat=self.sessions.get(history[0]['chat'])
        self.sessions.handle('session.delete',dict(id=chat['id'],revision=chat['revision']))
        self.assertEqual((await self.api('status'))['deliveries'],[])

    async def test_unlink_during_send_discards_even_a_late_acceptance(self):
        await self.bot.receive(update(41,'question'))
        for key in json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0]):
            self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer='reply',tokens=1))
        async def unlink(*args):
            await self.api('unlink');return 991
        self.send.side_effect=unlink
        await self.bot.flush()
        self.assertEqual((await self.api('status'))['deliveries'],[])
        self.send.assert_awaited_once()

    async def test_dropped_send_is_not_replayed(self):
        await self.bot.receive(update(41,'question'))
        for job in json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0]):
            self.jobs.finish(self.jobs.get(job),'done',progress=dict(answer='reply',tokens=7))
        self.send.side_effect = ValueError('telegram_unavailable')
        with self.assertRaisesRegex(ValueError,'telegram_unavailable'):
            await self.bot.flush()
        self.db.close()
        self.open()
        await self.bot.flush()
        self.send.assert_awaited_once_with(TOKEN,USER,'reply')

    async def test_relink_during_delivery_never_forwards_old_reply(self):
        await self.bot.receive(update(41,'first account'))
        for job in json.loads(self.db.execute('SELECT jobs FROM chat_work').fetchone()[0]):
            self.jobs.finish(self.jobs.get(job),'done',progress=dict(answer='old reply',tokens=7))
        async def change_account(op,data):
            self.assertEqual(op,'panel.online')
            await self.api('unlink')
            link = (await self.api('begin'))['link']
            await self.bot.receive(update(42,'/start '+link.split('start=')[1],who=12345679))
            request = (await self.api('status'))['candidate']['request']
            await self.api('confirm',request=request)
            await self.api('save',enabled=True,notices=False,current=self.status['current'])
            return True
        self.bot.core = change_account
        await self.bot.flush()
        self.bot.core = self.core
        await self.bot.flush()
        self.send.assert_not_awaited()
        self.assertEqual(self.status['linked']['user'],12345679)

    async def test_task_notices_without_chat_or_watch_content(self):
        def finish(key):
            self.jobs.enqueue([(key,dict(goal='private goal'),0,[],None)])
            self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer='sensitive',tokens=8))
        finish('earlier')
        self.assertFalse(self.status['tasks'])
        await self.api('save',enabled=False,notices=False,tasks=True,current=None)
        await self.bot.flush()
        self.send.assert_not_awaited()
        finish('later')
        self.db.close()
        self.open()
        await self.bot.flush()
        await self.bot.flush()
        self.send.assert_awaited_once()
        self.assertNotRegex(self.send.await_args.args[2],'private|sensitive|later')

    async def test_disconnect_stops_polling(self):
        self.bot.started = True
        await self.api('disconnect')
        try:
            self.assertFalse(self.bot.tasks)
        finally:
            await self.bot.close(None)

    async def test_no_hidden_provider_change(self):
        self.config['models'] = dict(self.config['models'],t2='other')
        await self.bot.receive(update(41,'not for other'))
        self.assertFalse(self.jobs.rows())
        self.assertFalse((await self.api('status'))['ready'])
        policy = self.jobs.autonomy
        policy.save(dict(revision=policy.saved['revision'],mode='independent',limit=2,reads=[],
                         specialists=False,replan=False,current=policy.describe(self.config)['current']),
                    self.config,self.jobs)
        changed = await self.api('status')
        self.assertFalse(changed['ready'])
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.api('save',enabled=True,notices=True,current=changed['current'])
        await self.api('save',enabled=False,notices=False,current=changed['current'])
        self.assertTrue(self.status['ready'])
        await self.api('save',enabled=True,notices=False,current=changed['current'])
        await self.bot.receive(update(42,'now allowed'))
        self.assertTrue(self.jobs.rows())

    async def test_offline_pause_revokes_delivery(self):
        await self.bot.receive(update(41,'pause'))
        self.online = False
        await self.api('save',enabled=False,notices=False,current=None)
        self.assertFalse(self.status['enabled'])
        self.assertTrue(all(j['status']=='cancelled' for j in self.jobs.rows()))
        self.send.assert_not_awaited()

    async def test_atomic_update_and_queue(self):
        event = update(41,'once')
        with patch.object(telegram.delivery,'track',side_effect=RuntimeError()):
            with self.assertRaises(RuntimeError):
                await self.bot.receive(event)
        self.assertFalse(self.jobs.rows())
        self.assertFalse(self.sessions.listing(''))
        await self.bot.receive(event)
        self.assertTrue(self.jobs.rows())


if __name__=='__main__':
    unittest.main(verbosity=2)
