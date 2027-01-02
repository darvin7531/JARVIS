"""Exercise automatic topic rotation and headline selection without network access."""
import asyncio
import json
from pathlib import Path
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import initiative
import initiative_context
import interests
from sessions import Sessions
from watch import Watches, changes


class Focus(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.now = int(time.time())
        self.policy = dict(mode='independent',revision=1)
        self.open()
        self.save(endpoint='https://cloud.example/search')

    def open(self):
        self.sessions = Sessions(self.state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.watches = Watches(self.db,asyncio.Event(),None,SimpleNamespace(saved=self.policy))

    def save(self,**changes):
        data = dict(focus.get(self.db),policy=1,public=True,history=True)
        self.prefs = focus.save(self.db,data|changes,self.policy)

    def say(self,topic):
        return self.message('Меня интересует '+topic)

    def message(self,text):
        commit = self.sessions.begin({'class':'public','text':text,
                                      'destination':{'model':'local'}},dict(id=None,revision=0,context=False))
        return commit('OK',1)['id']

    def remove(self,chat):
        self.sessions.handle('session.delete',dict(id=chat,revision=self.sessions.get(chat)['revision']))

    def active(self):
        with self.db:
            focus.reconcile(self.db,self.prefs,self.now)
        return {r['topic']:r for r in self.watches.handle('watch.list',{}) if r.get('automatic') and r['enabled']}

    def test_failed_live_index_resumes_without_import_or_quoted_veto(self):
        self.db.execute("""CREATE TEMP TRIGGER fail_profile BEFORE INSERT ON interest_signals
                           BEGIN SELECT raise(ABORT,'profile write refused'); END""")
        owner='Меня интересует Godot'
        save=self.sessions.begin({'class':'public','text':owner+'\nНе следи за Godot.',
                                  'destination':{'model':'lab'}},dict(id=None,revision=0,context=False),owner_length=len(owner))
        chat=save('Меня интересует C++',1)['id']
        self.assertFalse(self.db.execute('SELECT 1 FROM interest_scan').fetchone())
        self.assertFalse(self.db.execute('SELECT 1 FROM interest_signals').fetchone())
        self.db.close();self.open()
        for _ in range(2):self.watches.tick(self.now,False)
        self.assertEqual([tuple(r) for r in self.db.execute('SELECT topic,imported FROM interest_signals')],[('Godot',0)])
        self.assertEqual(set(self.active()),{'Godot'})
        self.assertEqual(self.sessions.handle('session.open',dict(id=chat))['turns'][0]['reply'],'Меня интересует C++')
        self.db.close();self.open();self.watches.tick(self.now,False)
        self.assertEqual(self.db.execute('SELECT count(*) FROM interest_signals').fetchone()[0],1)

    def test_pending_interest_is_revocable_without_history_permission(self):
        self.save(history=False,public=False,endpoint='')
        def fail():
            self.db.execute("""CREATE TEMP TRIGGER fail_profile BEFORE INSERT ON interest_signals
                               BEGIN SELECT raise(ABORT,'profile write refused'); END""")
        fail();self.say('Godot');self.remove(self.say('C++'))
        self.db.close();self.open();self.watches.tick(self.now,False)
        self.assertEqual([r[0] for r in self.db.execute('SELECT topic FROM interest_signals')],['Godot'])
        fail();self.say('Unreal Engine')
        for enabled in (False,True):
            revision=self.watches.handle('watch.interests',{})['revision']
            self.watches.handle('watch.learn',dict(enabled=enabled,revision=revision))
        self.db.close();self.open();self.watches.tick(self.now,False)
        self.assertFalse(self.db.execute('SELECT 1 FROM interest_signals').fetchone())

    def test_explicit_monitoring_beats_repeated_incidental_mentions(self):
        for _ in range(4):
            for topic in ('Godot','Unreal Engine','Space Station 14'):
                self.message('Разрабатываю игру на '+topic)
        self.assertEqual(len(self.active()),3)
        self.message('Можешь отслеживать теперь новости про ИИ, про ИИ технологии?')
        self.assertIn('искусственный интеллект',self.active())

    def test_rotation(self):
        for name in ('Godot','C++','Unreal Engine','C++','Unreal Engine'):
            self.say(name)
        row = self.active()['Godot']
        key = row['id']
        future = self.now+43200
        item = dict(text='Godot patch',url='https://news.example/patch')
        with self.db:
            initiative.record(self.db,key,row,dict(level='digest',updates=[item]),self.now)
            self.db.execute('UPDATE watches SET due=?,snapshot=? WHERE id=?',(future,json.dumps([item['url']]),key))
            self.db.execute("UPDATE initiatives SET misses=3,investigation=? WHERE id=?",(json.dumps([item]),key))
            focus.select(self.db,key,'Godot',[(item['text'],item['url'])],[],None)
        other = self.say('Space Station 14')
        self.say('Space Station 14')
        self.assertEqual(set(self.active()),{'C++','Unreal Engine','Space Station 14'})
        self.db.close()
        self.open()
        self.save(digest=13,offset=60)
        self.remove(other)
        self.say('Godot')
        self.say('Godot')
        restored = self.active()['Godot']
        self.assertEqual((restored['id'],restored['next'],restored['notes'],restored['pending']),
                         (key,future,[item['text']],1))
        self.assertTrue(restored['running'])
        self.assertEqual(restored['initiative']['digest'],13)
        snapshot,misses = self.db.execute('SELECT snapshot,misses FROM watches JOIN initiatives USING(id) WHERE id=?',(key,)).fetchone()
        self.assertEqual(misses,3)
        hits = [(item['text'],item['url']),(item['text'],item['url']+'-mirror')]
        _,updates = changes(restored,json.loads(snapshot),hits)
        self.assertEqual(len(updates),1)
        self.assertFalse(focus.select(self.db,key,'Godot',hits,updates,None))
        self.save(digest=15)
        self.assertTrue(self.active()['Godot']['running'])
        self.assertEqual(self.db.execute('SELECT deliver_at FROM initiatives WHERE id=?',(key,)).fetchone()[0]%86400,14*3600)
        self.save(endpoint='https://other.example/search')
        fresh = self.active()['Godot']
        self.assertEqual((fresh['next'],fresh['notes'],fresh['pending'],fresh['running']),(self.now,[],0,False))

    def test_feedback_and_forget(self):
        self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='less'))
        chats = [self.say(topic) for topic in ('C++','Space Station 14','Unreal Engine')]
        for _ in range(3):
            self.assertNotIn('Godot',self.active())
        self.remove(chats.pop())
        self.assertEqual(self.active()['Godot']['feedback'],'less')
        self.say('Unreal Engine')
        self.assertNotIn('Godot',self.active())
        profile = interests.handle(self.db,'watch.interests',{})
        key = next(i['id'] for i in profile['items'] if i['topic']=='Godot')
        self.watches.handle('watch.forget',dict(id=key,revision=profile['revision']))
        self.assertFalse(self.db.execute('SELECT 1 FROM focus_saved WHERE interest=?',(key,)).fetchone())
        self.say('керамика')
        self.say('керамика')
        self.active()
        self.assertTrue(self.db.execute('SELECT 1 FROM focus_saved').fetchone())
        with self.db:
            focus.revoke(self.db,forget=True)
        self.assertFalse(self.db.execute('SELECT 1 FROM focus_saved').fetchone())
        self.assertFalse(self.db.execute('SELECT 1 FROM watches').fetchone())

    def test_feedback_follows_topic_until_forgotten(self):
        chat = self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='more'))
        self.remove(chat)
        self.assertFalse(self.active())
        self.db.close()
        self.open()
        self.say('Godot Engine')
        for topic in ('C++','SS14','Unreal Engine'):
            self.say(topic)
            self.say(topic)
        rows = self.active()
        self.assertEqual(rows.pop('Godot')['feedback'],'more')
        row = next(iter(rows.values()))
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='less'))
        profile = self.watches.handle('watch.interests',{})
        key = next(i['id'] for i in profile['items'] if i['topic']=='Godot')
        self.watches.handle('watch.forget',dict(id=key,revision=profile['revision']))
        self.assertEqual(dict(self.db.execute('SELECT * FROM focus_feedback')),{interests.tag(row['topic']):'less'})
        self.save(history=False,endpoint='',public=False)
        self.assertFalse(self.db.execute('SELECT 1 FROM focus_feedback').fetchone())

    def test_forget_renamed_interest_after_original_chat_removed(self):
        original = self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='less'))
        profile = self.watches.handle('watch.interests',{})
        key = profile['items'][0]['id']
        self.watches.handle('watch.rename',dict(id=key,revision=profile['revision'],topic='C++',priority='normal'))
        self.assertFalse(self.active())
        current = self.say('C++')
        row = self.active()['C++']
        self.assertEqual(row['feedback'],'')
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='more'))
        self.remove(original)
        self.db.close()
        self.open()
        profile = self.watches.handle('watch.interests',{})
        self.watches.handle('watch.forget',dict(id=key,revision=profile['revision']))
        self.remove(current)
        self.assertFalse(self.db.execute('SELECT 1 FROM focus_feedback').fetchone())
        self.say('Godot Engine')
        self.say('C++')
        self.assertFalse(self.active())

    def test_delete_renamed_watch_does_not_stop_previous_topic_on_restart(self):
        original = self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='more'))
        profile = self.watches.handle('watch.interests',{})
        self.watches.handle('watch.rename',dict(id=profile['items'][0]['id'],revision=profile['revision'],
                                                topic='C++',priority='normal'))
        current = self.say('C++')
        row = self.active()['C++']
        self.watches.handle('watch.delete',dict(id=row['id'],revision=row['revision']))
        self.db.close()
        self.open()
        self.remove(original)
        self.remove(current)
        self.say('Godot Engine')
        self.say('C++')
        rows = self.active()
        self.assertEqual(set(rows),{'Godot'})
        self.assertEqual(rows['Godot']['feedback'],'more')

    def test_migrate_live_and_rotated_feedback(self):
        self.say('Godot')
        self.say('C++')
        for topic,row in self.active().items():
            value = 'less' if topic=='Godot' else 'more'
            self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value=value))
        self.say('SS14')
        self.say('Unreal Engine')
        self.assertNotIn('Godot',self.active())
        with self.db:
            self.db.execute('DROP TABLE focus_feedback')
            self.db.execute('UPDATE interest_turns SET created=created-?',(31*initiative.DAY,))
        self.db.close()
        self.open()
        self.assertFalse(self.active())
        self.assertEqual(dict(self.db.execute('SELECT * FROM focus_feedback')),
                         {interests.tag('Godot'):'less',interests.tag('C++'):'more'})

    def test_renewal_before_first_tick_after_expiry(self):
        feedback = {'Godot':'less','C++':'more'}
        for topic in feedback:
            self.say(topic)
        old = self.active()
        for topic,row in old.items():
            self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value=feedback[topic]))
            item = dict(text=topic+' patch',url='https://news.example/patch')
            with self.db:
                initiative.record(self.db,row['id'],row,dict(level='digest',updates=[item]),self.now)
        chats = [self.say(topic) for topic in ('SS14','Unreal Engine')]
        self.assertNotIn('Godot',self.active())
        for chat in chats:
            self.remove(chat)
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=created-?',(30*initiative.DAY,))
            self.db.execute('UPDATE initiatives SET until=?',(self.now,))
            self.db.execute('UPDATE focus_saved SET until=?',(self.now,))
        for topic in feedback:
            self.say(topic)
        rows = self.active()
        for topic,value in feedback.items():
            self.assertNotEqual(rows[topic]['id'],old[topic]['id'])
            self.assertEqual((rows[topic]['feedback'],rows[topic]['notes'],rows[topic]['pending']),(value,[],0))

    def test_decline_and_reconsider(self):
        self.say('Godot. Освещение')
        key = self.active()['Godot']['id']
        with self.db:
            self.assertTrue(interests.decline(self.db,'Не следи за Godot'))
        self.assertFalse(self.active())
        self.say('Godot')
        fresh = self.active()['Godot']['id']
        self.assertNotEqual(key,fresh)
        self.assertNotIn('освещение',focus.context_terms(self.db,fresh,'Godot'))

    def test_manual_stops_outlive_evidence(self):
        for topic,op in [('Godot','delete'),('C++','feedback'),('Space Station 14','pause')]:
            chat = self.say(topic)
            row = self.active()[topic]
            args = dict(id=row['id'],revision=row['revision'])
            if op=='feedback':
                args['value'] = 'done'
            self.watches.handle('watch.'+op,args)
            self.remove(chat)
            self.now = int(time.time())
            self.assertFalse(self.active())
        self.db.close()
        self.open()
        for topic in ('Godot Engine','C++','SS14'):
            self.say(topic)
        self.assertEqual(len(interests.ranked(self.db,self.now)),3)
        self.assertFalse(self.active())
        paused, = self.watches.handle('watch.list',{})
        self.assertEqual(paused['topic'],'Space Station 14')

    def test_expired_pause_still_allows_manual_resume_after_return(self):
        chat = self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.pause',dict(id=row['id'],revision=row['revision']))
        self.remove(chat)
        with self.db:
            self.db.execute('UPDATE initiatives SET until=?',(self.now,))
        self.assertFalse(self.active())
        self.db.close()
        self.open()
        self.say('Godot Engine')
        self.assertFalse(self.active())
        paused, = self.watches.handle('watch.list',{})
        self.assertGreater(paused['until'],self.now)
        self.watches.handle('watch.resume',dict(id=paused['id'],revision=paused['revision']))
        self.assertIn('Godot',self.active())

    def test_pause_resume(self):
        self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.pause',dict(id=row['id'],revision=row['revision']))
        self.assertFalse(self.active())
        paused, = self.watches.handle('watch.list',{})
        self.watches.handle('watch.resume',dict(id=paused['id'],revision=paused['revision']))
        self.assertEqual(self.active()['Godot']['id'],row['id'])

    def test_manual_slots_and_aliases(self):
        for index in range(23):
            rule = dict(topic='SS14' if index==0 else str(index),query='',url='https://news.example/',
                        minutes=360,terms=[],background=True)
            self.watches.handle('watch.add',rule|{'class':'public'})
        for topic in ('Godot','C++','Space Station 14','Space Station 14'):
            self.say(topic)
        rows = self.active()
        self.assertEqual(len(rows),1)
        self.assertNotIn('Space Station 14',rows)
        self.assertEqual(len(self.watches.handle('watch.list',{})),24)
        with self.db:
            focus.revoke(self.db)
        self.assertEqual(len(self.watches.handle('watch.list',{})),23)

    def test_project_match_stays_local(self):
        self.say('Godot')
        task = self.message('Не могу включить Vulkan в проекте Boreal на Godot после обновления версии')
        self.message('Не могу включить Metal в проекте Atlas на Unreal Engine')
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,self.now))
        row = self.active()['Godot']
        key = row['id']
        titles = ['Godot release','Godot Metal','Godot Vulkanized','Godot после версии',
                  'Godot Vulkan','Godot critical bug']
        updates = [dict(text=t,url='https://news.example/'+str(i)) for i,t in enumerate(titles)]
        chosen = focus.select(self.db,key,'Godot',[],updates,None)
        self.assertEqual([u['text'] for u in chosen],[titles[5],titles[4],titles[0]])
        public = focus.select(self.db,key,'Godot',[],updates[:-1],True)
        self.assertEqual(public[0],dict(text='Godot Vulkan',url='https://news.example/4'))
        self.assertNotIn('Boreal',str(public)+str(row))
        assessed = dict(public[0],text='Godot Vulkan\nСравните условия.')
        for level,item in [(None,public[0]),('digest',assessed)]:
            result = focus.decide(self.db,key,'Godot',dict(level=level,updates=[item]))
            self.assertEqual(result['level'],level)
            finding, = result['updates']
            self.assertEqual(finding['url'],item['url'])
            self.assertTrue(finding['text'].startswith(item['text']+'\n'))
            explanation = finding['text'][len(item['text']):]
            self.assertIn('Vulkan',explanation)
            self.assertIn('ограничение',explanation)
            self.assertIn('проверьте',explanation.casefold())
            self.assertNotIn('Boreal',explanation)
        skipped = dict(level='skip',updates=[assessed])
        self.assertEqual(focus.decide(self.db,key,'Godot',skipped),skipped)
        for title in ('Godot Metal','Godot Vulkanized','Godot после обновления версии','Unity Vulkan',
                      'Godot без поддержки Vulkan','Godot: Vulkan пока не работает',
                      'Godot Vulkan?','Godot Vulkan запланирован','Godot Boreal',
                      'Godot release\nСравните Vulkan.'):
            result = dict(level='digest',updates=[dict(text=title,url=assessed['url'])])
            self.assertEqual(focus.decide(self.db,key,'Godot',result)['updates'][0]['text'],title)
        self.remove(task)
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,self.now))
        self.assertEqual(focus.decide(self.db,key,'Godot',dict(level=None,updates=[public[0]]))['level'],'skip')
        result = focus.decide(self.db,key,'Godot',dict(level='digest',updates=[assessed]))
        self.assertEqual(result['updates'][0]['text'],'Godot Vulkan\nСравните условия.')

    def test_only_active_task_matches(self):
        self.say('Godot')
        self.message('Вернусь к Godot, когда появится поддержка C#')
        key = self.active()['Godot']['id']
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,self.now))
        updates = [dict(text='Godot '+s,url='https://news.example/'+str(i))
                   for i,s in enumerate(('C++','C#'))]
        self.assertEqual(focus.select(self.db,key,'Godot',[],updates,None),updates[1:])
        self.message('Отменил Godot')
        with self.db:
            self.assertFalse(initiative_context.refresh(self.db,self.now))
        self.assertEqual(focus.decide(self.db,key,'Godot',dict(level=None,updates=updates))['level'],'skip')

    def test_context_ignores_attached_excerpt(self):
        owner = 'Меня интересует Godot. Vulkan'
        chat = self.message(owner+' Metal')
        with self.db:
            self.db.execute('UPDATE interest_turns SET owner_length=? WHERE chat=?',(len(owner),chat))
        key = self.active()['Godot']['id']
        terms = focus.context_terms(self.db,key,'Godot')
        self.assertIn('vulkan',terms)
        self.assertNotIn('metal',terms)

    def test_headlines(self):
        for topic in ('C++','Space Station 14','Godot. Освещение Vulkan Ориентир','Godot. Освещение'):
            self.say(topic)
        rows = self.active()
        def choose(topic,*titles):
            updates = [dict(text=t,url='https://news.example/'+str(i)) for i,t in enumerate(titles)]
            result = focus.select(self.db,rows[topic]['id'],topic,[],updates,None)
            self.assertNotIn('Ориентир',str(result)+str(rows))
            return [r['text'] for r in result]
        self.assertEqual(choose('C++','C release','C# release','C++23 release'),['C++23 release'])
        self.assertEqual(choose('Space Station 14','SS14 patch','Station 14 in space release',
                                'Space Station 14 update'),['SS14 patch','Space Station 14 update'])
        self.assertEqual(choose('Godot','Godot release','Godot Vulkan','Godot освещение Vulkan',
                                'Godot critical bug','Godot promo code'),
                         ['Godot critical bug','Godot освещение Vulkan','Godot Vulkan','Godot release'])

    def test_feedback_survives_expiry_without_stale_watch_data(self):
        self.say('Godot')
        row = self.active()['Godot']
        self.watches.handle('watch.feedback',dict(id=row['id'],revision=row['revision'],value='less'))
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=created-?',(31*initiative.DAY,))
        self.assertFalse(self.active())
        self.db.close()
        self.open()
        self.say('Godot Engine')
        current = self.active()['Godot']
        self.assertNotEqual(row['id'],current['id'])
        self.assertEqual(current['feedback'],'less')
        self.assertFalse(current['pending'] or current['notes'])

if __name__=='__main__':
    unittest.main(verbosity=2)
