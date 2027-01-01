"""Accelerate 45 days of saved chats and idle watches, substituting only the clock and peers."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from extensions import Extensions
from initiative import DAY
from jobs import Jobs
from sessions import Sessions


PROVIDER = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                base_url='https://cloud.example',models=dict(t2='lab'),max_output=256)
SEARCH = 'https://news.example/search'
UPDATES = {1:'Godot release',8:'Godot patch',10:'Space Station 14 release',13:'Space Station 14 patch'}


class Longevity(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.now = 22000*DAY+12*3600
        self.feed = []
        self.calls = []
        self.enterContext(patch('time.time',lambda:self.now))
        self.enterContext(patch('research.post',self.search))
        self.open()

    def open(self):
        self.sessions = Sessions(self.state)
        db = self.sessions.db
        self.addCleanup(db.close)
        # The trigger that timestamps saved turns must see the same day as the scheduler.
        db.create_function('unixepoch',0,lambda:self.now)
        self.jobs = Jobs(db,Extensions(self.state,'https://panel.example'),self.core,lambda:True)
        self.sessions.changed = self.jobs.wake.set
        self.watches = self.jobs.watches

    async def restart(self):
        await self.watches.close()
        self.sessions.db.close()
        self.open()

    def say(self,text,chat=None):
        revision = self.sessions.get(chat)['revision'] if chat else 0
        commit = self.sessions.begin({'class':'public','text':text,'destination':{'model':'local'}},
                                     dict(id=chat,revision=revision,context=False))
        return commit('Меня интересует C++',1)['id']

    def delete(self,chat):
        self.sessions.handle('session.delete',dict(id=chat,revision=self.sessions.get(chat)['revision']))

    async def search(self,url,data,headers,limit):
        self.calls.append((url,data))
        return json.dumps(dict(results=self.feed))

    async def core(self,op,data):
        if op=='ctl.inbox':
            return dict(paused=False)
        if op=='provider':
            return PROVIDER
        if op=='panel.online':
            return True
        if op=='panel.charge':
            self.calls.append(op)
            return True
        if op=='panel.batch':
            call, = data['calls']
            context = json.loads(call['text'].split('\n',1)[1])
            self.calls.append((op,context))
            answer = dict(level='digest',quote=context['updates'][0],advice='compare')
            return [dict(text=json.dumps(answer))]
        raise RuntimeError(op)

    async def drain(self,search=None,headline=None):
        expected = []
        if search:
            expected.extend(['panel.charge',(SEARCH,dict(q=search,format='json'))])
        if headline:
            expected.append(('panel.batch',dict(goal=search,updates=[headline])))
        for _ in range(24):
            previous = self.watches.worker
            delay = self.watches.tick(self.now,True)
            if self.watches.worker is not previous:
                await self.watches.worker
            elif delay>=1:
                break
        else:
            self.fail('idle work did not settle')
        calls,self.calls = self.calls,[]
        self.assertEqual(calls,expected)
        for row in self.watches.handle('watch.list',{}):
            self.assertFalse(row['error'] or row['running'],row)

    def context(self,topic):
        return self.watches.handle('watch.context',dict(text=topic))

    async def check_chat(self,day):
        chats = [c for c in self.sessions.handle('session.list',{}) if c.get('watch')]
        if day<2:
            self.assertFalse(chats)
            return
        chat, = chats
        turns = self.sessions.handle('session.open',dict(id=chat['id']))['turns']
        expected = [n for n in (1,10) if day>n]
        sources = [f'https://news.example/{n}' for n in expected]
        if day>=33:
            sources.append('local:initiative')
        self.assertEqual([t['source'] for t in turns],sources)
        for turn,n in zip(turns,expected):
            self.assertIn(UPDATES[n],turn['reply'])
        if day in (33,34):
            for term in ('Atlas','Boreal','SQLite'):
                self.assertIn(term,turns[-1]['reply'])
        if day>=35:
            self.assertEqual(turns[-1]['reply'],'Записка отозвана.')
        unread = day in (2,11,33)
        self.assertEqual(chat['unread'],int(unread))
        badge = await self.jobs.handle('watch.badge',{},None)
        self.assertEqual(badge,[dict(chat=chat['id'],seq=len(turns))] if unread else [])
        if day in (34,35):
            status = await self.jobs.handle('watch.badge',dict(chat=chat['id']),None)
            self.assertEqual(status,dict(pending=[],revision=chat['revision']))
        if unread:
            self.sessions.handle('session.seen',dict(id=chat['id'],revision=chat['revision']))

    async def morning(self):
        import telegram_delivery
        self.enterContext(patch.dict('os.environ',JARVIS_DAILY_DIGEST='1'))
        await self.restart()
        telegram_delivery.init(self.sessions.db)
        policy=self.jobs.autonomy
        saved=policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=False,
                               replan=False,current=policy.describe(PROVIDER)['current']),PROVIDER,self.jobs)
        prefs=self.watches.handle('watch.focus',{})
        await self.jobs.handle('watch.focus.save',dict(prefs,policy=saved['revision'],history=True,
                               public=True,endpoint=SEARCH,digest=9,offset=180),self.core)
        plan=dict(goal='Atlas',days=10,verify='',priority='normal',digest=9,offset=180,analysis=None)
        rule=dict(topic='Atlas',url=SEARCH,query='Atlas',minutes=1440,terms=[],background=True,initiative=plan)
        await self.jobs.handle('watch.add',rule|{'class':'public'},self.core)
        self.feed=[dict(title='Atlas baseline',url='https://wire.example/base')]
        await self.drain('Atlas')
        return self.now+18*3600  # Next 09:00 at UTC+3.

    async def test_daily_digest_aligns_a_quiet_watch_and_survives_restart(self):
        import telegram_content as content
        deadline=await self.morning()
        self.now=deadline-1801
        await self.drain()
        self.now+=1
        await self.drain('Atlas')
        await self.restart()
        self.now=deadline-1
        await self.drain()
        self.assertEqual(content.notice(self.sessions.db,0,True),(0,None))
        self.now=deadline
        await self.drain()
        self.assertEqual(content.notice(self.sessions.db,0,False),(1,content.NOTICE))
        marker,text=content.notice(self.sessions.db,0,True)
        self.assertIn('Новых находок нет',text)
        await self.restart()
        self.now+=60
        await self.drain()
        self.assertEqual(content.notice(self.sessions.db,marker,True),(marker,None))
        self.now=deadline+DAY-1800
        self.feed.append(dict(title='Atlas update',url='https://wire.example/new'))
        await self.drain('Atlas')
        self.assertEqual(content.notice(self.sessions.db,marker,True),(marker,None))
        self.now+=1800
        await self.drain()
        last,summary=content.notice(self.sessions.db,marker,True)
        self.assertIn('Atlas update',summary)
        self.assertNotIn('Новых находок нет',summary)
        self.assertEqual(content.notice(self.sessions.db,last,True),(last,None))

    async def test_daily_digest_distinguishes_failure_and_respects_pause(self):
        import telegram_content as content
        deadline=await self.morning()
        self.now=deadline-1800
        with patch('research.post',side_effect=ValueError('down')) as post:
            self.watches.tick(self.now,True)
            if self.watches.worker:await self.watches.worker
            post.assert_awaited_once()
        self.assertEqual(self.calls,['panel.charge']);self.calls.clear()
        await self.restart()
        self.now=deadline
        self.watches.tick(self.now,True)
        if self.watches.worker:await self.watches.worker
        marker,text=content.notice(self.sessions.db,0,True)
        self.assertIn('не удалось проверить',text)
        self.assertNotIn('Новых находок нет',text)
        row,=self.watches.handle('watch.list',{})
        self.watches.handle('watch.pause',dict(id=row['id'],revision=row['revision']))
        self.now+=DAY
        self.watches.tick(self.now,True)
        if self.watches.worker:await self.watches.worker
        self.assertEqual(self.calls,[])
        self.assertEqual(content.notice(self.sessions.db,marker,True),(marker,None))

    async def test_daily_digest_automatic_watch_keeps_daytime_checks_and_urgent_alerts(self):
        import telegram_content as content
        deadline=await self.morning()
        row,=self.watches.handle('watch.list',{})
        self.watches.handle('watch.pause',dict(id=row['id'],revision=row['revision']))
        self.say('Меня интересует Godot')
        await self.drain('Godot')
        active,=[r for r in self.watches.handle('watch.list',{}) if r.get('automatic')]
        self.watches.handle('watch.feedback',dict(id=active['id'],revision=active['revision'],value='more'))
        self.now=deadline-1800
        self.feed=[dict(title='Godot patch',url='https://wire.example/patch')]
        await self.drain('Godot')
        self.assertEqual(content.notice(self.sessions.db,0,True),(0,None))
        self.now=deadline
        await self.drain()
        marker,text=content.notice(self.sessions.db,0,True)
        self.assertIn('Godot patch',text)
        self.now+=6*3600
        self.feed.append(dict(title='Godot critical security vulnerability',url='https://wire.example/security'))
        await self.drain('Godot')
        self.assertIn('security',content.notice(self.sessions.db,marker,True)[1])
        for _ in range(2):
            self.now+=6*3600
            await self.drain('Godot')
        current,=[r for r in self.watches.handle('watch.list',{}) if r.get('automatic')]
        self.assertLessEqual(current['next'],self.now+6*3600)

    async def test_hourly_active_and_new_topics_share_the_morning_slot(self):
        import telegram_content as content
        deadline=await self.morning()
        self.enterContext(patch.dict('os.environ',JARVIS_HOURLY_WATCHES='1'))
        await self.restart()
        self.now=deadline-3*3600
        await self.drain()
        manual,=self.watches.handle('watch.list',{})
        self.assertEqual((manual['minutes'],manual['next']),(60,deadline-9000))
        self.now=deadline-9000
        await self.drain('Atlas')
        self.now+=3600
        await self.drain('Atlas')
        await self.restart()
        self.now=deadline-1801
        await self.drain()
        self.now+=1
        await self.drain('Atlas')
        await self.drain()
        self.now=deadline
        await self.drain()
        marker,text=content.notice(self.sessions.db,0,True)
        self.assertIn('Новых находок нет',text)
        manual,=self.watches.handle('watch.list',{})
        self.watches.handle('watch.pause',dict(id=manual['id'],revision=manual['revision']))
        self.say('Меня интересует Godot')
        await self.drain('Godot')
        automatic,=[r for r in self.watches.handle('watch.list',{}) if r.get('automatic')]
        self.assertEqual((automatic['minutes'],automatic['next']),(60,deadline+1800))
        self.now+=1800
        await self.drain('Godot')
        self.now+=3600
        await self.drain('Godot')
        await self.restart()
        self.now+=3600
        await self.drain('Godot')
        self.assertEqual(content.notice(self.sessions.db,marker,True),(marker,None))

    async def test_hourly_manual_page_splits_critical_and_digest_without_cloud(self):
        import telegram_content as content
        self.enterContext(patch.dict('os.environ',JARVIS_HOURLY_WATCHES='1'))
        deadline=await self.morning()
        manual,=self.watches.handle('watch.list',{})
        self.watches.handle('watch.pause',dict(id=manual['id'],revision=manual['revision']))
        url='https://wire.example/releases'
        rule=dict(topic='Beta',url=url,query='',minutes=1440,terms=[],background=True,
                  initiative=dict(goal='Beta',days=10,verify='',priority='normal',digest=9,offset=180,analysis=None))
        await self.jobs.handle('watch.add',rule|{'class':'public'},self.core)
        async def page(body):
            with patch('watch.document',return_value=(url,'text/plain',body)) as read:
                for _ in range(12):
                    previous=self.watches.worker
                    delay=self.watches.tick(self.now,True)
                    if previous is not self.watches.worker:await self.watches.worker
                    elif delay>=1:break
                read.assert_awaited_once()
            self.assertEqual(self.calls,['panel.charge']);self.calls.clear()
        await page('Beta baseline')
        self.now+=1800
        body='Beta update available\nBeta critical security bug'
        await page(body)
        marker,alert=content.notice(self.sessions.db,0,True)
        self.assertIn('critical security',alert)
        self.assertNotIn('update available',alert)
        await self.restart()
        self.now=deadline-1800
        await page(body)
        self.now=deadline
        await self.drain()
        last,summary=content.notice(self.sessions.db,marker,True)
        self.assertIn('update available',summary)
        self.assertNotIn('critical security',summary)
        self.assertEqual(content.notice(self.sessions.db,last,True),(last,None))

    async def test_pause_between_online_and_charge_skips_overdue_slot(self):
        rule = dict(topic='Atlas',url=SEARCH,query='Atlas',minutes=60,terms=[],background=True)
        await self.jobs.handle('watch.add',rule|{'class':'public'},self.core)
        await self.drain('Atlas')
        first, = self.watches.handle('watch.list',{})
        await self.restart()
        self.now += DAY+600  # The unattended scheduler wakes ten minutes off the hourly grid.
        paused = False

        async def pause_before_charge(op,data):
            nonlocal paused
            if op=='panel.online':
                paused = True
            if op=='ctl.inbox':
                return dict(paused=paused)
            return await self.core(op,data)

        self.watches.core = pause_before_charge
        self.watches.tick(self.now,True)
        await self.watches.worker
        self.assertTrue(paused)
        self.assertEqual(self.calls,[])
        await self.restart()
        blocked, = self.watches.handle('watch.list',{})
        self.assertEqual((blocked['error'],blocked['next']),('watch_paused',first['next']+DAY))
        self.watches.resume_checks()
        self.watches.tick(self.now,True)
        self.assertIsNone(self.watches.worker)
        self.now = blocked['next']
        await self.drain('Atlas')
        await self.restart()
        self.now += 600
        await self.drain()

    async def test_sources_refresh_per_topic_without_replaying_the_baseline(self):
        self.say('Меня интересует Godot')
        policy=self.jobs.autonomy
        saved=policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=False,
                               replan=False,current=policy.describe(PROVIDER)['current']),PROVIDER,self.jobs)
        prefs=self.watches.handle('watch.focus',{})
        await self.jobs.handle('watch.focus.save',dict(prefs,policy=saved['revision'],history=True,
                               public=True,endpoint=SEARCH,digest=12),self.core)
        self.feed=[dict(title=f'Godot patch {i}',url=f'https://wire.example/{i}') for i in range(13)]
        self.feed.extend([dict(title='Unreal Engine release',url='https://wrong.example/unreal'),
                          dict(title='Godot 4.7 release',url='https://studio.example/blog'),
                          dict(title='Godot promo code',url='https://coupon.example/post')])
        await self.drain('Godot')
        def current():
            row,=self.watches.handle('watch.list',{})
            return row
        self.assertEqual(set(current()['sources']),{'wire.example','studio.example'})
        self.assertEqual(current()['pending'],0)
        await self.restart()
        self.assertIn('studio.example',current()['sources'])
        self.feed.reverse()
        self.now+=DAY
        await self.drain('Godot')
        self.assertFalse(current()['notes'])
        self.feed=[dict(title='Godot patch 12',url='https://mirror.example/copy'),
                   dict(title='Godot 4.8 release',url='https://new.example/launch')]
        self.now+=DAY
        await self.drain('Godot')
        self.assertIn('new.example',current()['sources'])
        self.assertEqual(current()['notes'],['Godot 4.8 release'])
        print('Discovery: new publisher beyond top ten, silent baseline, restart, no mirror replay')

    async def test_project_waits_for_the_fix_not_the_promise(self):
        self.say('Меня интересует Godot')
        self.say('Не могу настроить освещение в проекте Nimbus на Godot')
        policy = self.jobs.autonomy
        saved = policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=False,
                                 replan=False,current=policy.describe(PROVIDER)['current']),PROVIDER,self.jobs)
        prefs = self.watches.handle('watch.focus',{})
        await self.jobs.handle('watch.focus.save',dict(prefs,policy=saved['revision'],history=True,
                               public=True,endpoint=SEARCH,digest=12),self.core)
        await self.drain('Godot')
        self.assertIn('освещение',str(self.context('Nimbus')))
        for day,title in enumerate(('Godot 4.5: освещение исправят в следующем патче',
                                    'Godot 4.5: освещение исправлено'),1):
            self.now += DAY
            self.feed.append(dict(title=title,url=f'https://news.example/{day}'))
            await self.drain('Godot')
            chat, = [c for c in self.sessions.handle('session.list',{}) if c.get('watch')]
            turns = self.sessions.handle('session.open',dict(id=chat['id']))['turns']
            self.assertIn(title,turns[day-1]['reply'])
            notes = [t['reply'] for t in turns if t['source']=='local:initiative']
            self.assertEqual(len(notes),day-1,notes)
        self.assertIn('Nimbus',notes[0])

    async def test_saved_history_and_idle_delivery(self):
        goal = self.say('Моя цель — перенести Atlas на SQLite')
        self.say('Меня интересует Godot')
        question = 'Как настроить освещение в Nimbus?'
        thread = self.say(question)
        for _ in range(130):
            self.say(question,thread)
        self.assertFalse(self.context('Atlas'))
        policy = self.jobs.autonomy
        saved = policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=False,
                                 replan=False,current=policy.describe(PROVIDER)['current']),PROVIDER,self.jobs)
        grant = dict(current=saved['current'],revision=saved['revision'],public=True,tier='t2')
        prefs = self.watches.handle('watch.focus',{})
        await self.jobs.handle('watch.focus.save',dict(prefs,policy=saved['revision'],history=True,
                               public=True,endpoint=SEARCH,analysis=grant),self.core)
        self.assertLess(self.watches.tick(self.now,True),1)
        self.assertIsNone(self.watches.worker)
        await self.restart()

        topic = 'Godot'
        busy_days = range(14,32)
        for day in range(45):
            with self.subTest(day=day):
                if day:
                    self.now += DAY
                if day==9:
                    topic = 'Space Station 14'
                    self.feed.clear()
                    self.say('Меня интересует SS14')
                # All scheduled public updates arrive while the owner is away.
                if day in busy_days:
                    for _ in range(16):
                        self.say(question,thread)
                if day==32:
                    recall = self.say('На чём остановились в Atlas?')
                if day==33:
                    source = self.say('В проекте Boreal уже настроил SQLite')
                if day==35:
                    self.delete(source)
                if day==39:  # Thirty days without new evidence for SS14.
                    topic = None
                if day==41:
                    topic = 'Space Station 14'
                    renewed = self.say('Меня снова интересует Space Station 14')
                if day==42:
                    self.delete(renewed)
                    topic = None
                if day==43:
                    topic = 'оптика'
                    self.feed.clear()
                    self.say('Меня интересует оптика')
                if day==44:
                    topic = None
                    prefs = self.watches.handle('watch.focus',{})
                    self.watches.handle('watch.focus.save',dict(prefs,policy=saved['revision'],history=False,
                                        public=False,endpoint='',analysis=None))
                if day in UPDATES:
                    self.feed.append(dict(title=UPDATES[day],url=f'https://news.example/{day}'))
                await self.drain(topic,UPDATES.get(day))
                if day in (1,8,10):
                    row, = self.watches.handle('watch.list',{})
                    self.assertEqual(row['pending'],1)
                if day==8:
                    self.assertTrue(self.context('Godot'))
                    stop = dict(text='Не следи за Godot')
                    review = self.watches.handle('watch.decline',stop)
                    self.assertEqual((review['status'],review['pending']),('confirm',1))
                    stopped = self.watches.handle('watch.decline',dict(stop,id=review['id'],revision=review['revision']))
                    self.assertEqual(stopped['status'],'stopped')
                    topic = None
                if day==12:
                    row, = self.watches.handle('watch.list',{})
                    self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='less'))
                if day in (1,2,8,10,11,12,32,33,35,39,41,42,44):
                    await self.restart()
                await self.drain()  # No second charge for a slot already checked, even on restart.
                rows = self.watches.handle('watch.list',{})
                self.assertEqual([r['topic'] for r in rows if r['enabled']],[topic] if topic else [])
                if day==13:
                    row, = rows
                    self.assertIn(UPDATES[13],str(row['notes']))
                    self.assertEqual(row['pending'],0)
                if day==41:
                    row, = rows
                    self.assertEqual((row['feedback'],row['notes']),('less',[]))
                if day>=8:
                    self.assertFalse(self.context('Godot'))
                if day==32:
                    last = self.sessions.handle('session.open',dict(id=recall))['turns'][-1]
                    self.watches.relate(last,recall)
                    self.assertIn(goal,[r['chat'] for r in last['related']])
                    self.assertIn('SQLite',str(self.context('Atlas')))
                if day==33:
                    self.assertIn(source,[r['chat'] for r in self.context('Boreal')])
                if day>=35:
                    self.assertFalse(self.context('Boreal'))
                    self.assertFalse(self.sessions.handle('session.list',dict(query='Boreal')))
                if day==43:
                    self.assertTrue(self.context('Atlas'))
                if day==44:
                    self.assertFalse(self.context('Atlas'))
                await self.check_chat(day)
        self.assertEqual(self.sessions.get(thread)['count'],131+len(busy_days)*16)


if __name__=='__main__':
    unittest.main(verbosity=2)
