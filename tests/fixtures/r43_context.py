"""Private evidence from saved owner turns; no model, search or browser required."""
from pathlib import Path
import sys
import tempfile
import time
import unittest
from datetime import datetime, timezone

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import interests
from sessions import Sessions, notice
import initiative_context as memory


class Context(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()
        self.now = int(time.time())//86400*86400+12*3600

    def open(self):
        self.sessions = Sessions(self.state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        interests.setup(self.db)
        focus.setup(self.db)
        memory.setup(self.db)

    def say(self,text,chat=None):
        revision = self.sessions.get(chat)['revision'] if chat else 0
        save = self.sessions.begin({'class':'public','text':text,'destination':{'model':'local'}},
                                   dict(id=chat,revision=revision,context=False))
        return save('Моя цель — освоить Mirage',1)['id']

    def learn(self):
        self.prefs = focus.save(self.db,dict(focus.get(self.db),history=True,policy=1,public=False),
                                dict(mode='independent',revision=1))
        self.refresh()

    def refresh(self):
        for _ in range(12):
            with self.db:
                if not interests.advance(self.db) and not memory.refresh(self.db,self.now):
                    return
        self.fail('history scan did not converge')

    def tick(self,when):
        self.refresh()
        with self.db:
            if memory.due(self.db,when,self.prefs):
                memory.tick(self.db,when,self.prefs)
        return [r[0] for r in self.db.execute("""SELECT reply FROM turns JOIN watch_notices USING(chat,seq)
                                             WHERE source='local:initiative' ORDER BY created""")]

    def test_cross_chat(self):
        old = self.say('Моя цель — перенести Atlas на SQLite')
        for _ in range(130):
            self.say('Спасибо!',old)
        self.assertFalse(memory.context(self.db,'Atlas'))
        self.learn()
        self.say('Для Atlas предпочитаю резервные копии')
        self.say('Не могу настроить репликацию в Atlas')
        self.assertFalse(self.tick(self.now))
        rows = memory.context(self.db,'Как продолжить Atlas?')
        self.assertEqual(len(rows),3)
        self.assertTrue(all(set(r)=={'topic','summary','chat'} for r in rows))
        self.assertIn(old,[r['chat'] for r in rows])
        for term in ('SQLite','копии','репликацию'):
            self.assertIn(term,str(rows))
        self.assertFalse(memory.context(self.db,'Mirage'))
        new = self.say('В проекте Boreal уже настроил SQLite')
        self.assertFalse(self.tick(self.now-11*3600))
        message, = self.tick(self.now)
        for term in ('Atlas','Boreal','SQLite'):
            self.assertIn(term,message)
        self.db.close()
        self.open()
        self.assertEqual(self.tick(self.now+86400),[message])
        self.sessions.handle('session.delete',dict(id=new,revision=self.sessions.get(new)['revision']))
        self.refresh()
        self.assertFalse(memory.context(self.db,'Boreal'))
        self.assertNotIn('Boreal',str(self.tick(self.now+2*86400)))
        self.say('Проект Atlas завершён')
        self.refresh()
        self.assertNotIn('репликацию',str(memory.context(self.db,'Atlas')))
        self.assertNotIn('SQLite',str(memory.context(self.db,'Atlas')))

    def test_recall_not_an_alert(self):
        self.say('Как сделать освещение в Godot?')
        self.say('Разрабатываю игру на Godot')
        self.learn()
        self.assertFalse(memory.due(self.db,self.now,self.prefs))
        self.assertFalse(self.tick(self.now))
        self.say('Не могу настроить тени в Godot')
        self.refresh()
        for query in ('На чём остановились в Godot?', 'Что ты помнишь обо мне?'):
            self.assertIn('тени',str(memory.context(self.db,query)))
        self.assertFalse(memory.context(self.db,'Как дела?'))
        self.assertFalse(memory.due(self.db,self.now,self.prefs))

    def test_open_question_and_change_of_status(self):
        self.say('Открытый вопрос: как перенести шейдеры в Godot?')
        self.say('Предпочитаю Godot для прототипов')
        self.learn()
        self.assertIn('шейдеры',str(memory.context(self.db,'Godot')))
        self.assertFalse(self.tick(self.now))
        self.say('Вопрос по Godot решён')
        self.refresh()
        rows = memory.context(self.db,'Godot')
        self.assertNotIn('шейдеры',str(rows))
        self.assertIn('прототипов',str(rows))
        self.say('Больше не предпочитаю Godot')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Godot'))

    def test_wait_for_evidence(self):
        self.say('Вернусь к Atlas, когда появится поддержка Vulkan')
        self.say('Как включить Vulkan в Atlas?')
        self.learn()
        self.assertIn('Vulkan',str(memory.context(self.db,'Atlas')))
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: вышло обновление звука',url='https://news.example/a')],self.now)
        self.assertFalse(self.tick(self.now))
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: поддержка Vulkan запланирована',url='https://news.example/plan')],self.now)
        self.assertFalse(self.tick(self.now))
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: добавлена поддержка Vulkan',url='https://news.example/b')],self.now)
        message, = self.tick(self.now)
        self.assertIn('Vulkan',message)
        self.assertIn('Atlas',message)
        self.say('Больше не интересует Atlas')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Atlas'))
        self.assertNotIn('Vulkan',str(self.tick(self.now+86400)))

    def test_relative_date_uses_original_turn(self):
        chat = self.say('Отложил Atlas до завтра')
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=? WHERE chat=?',(self.now,chat))
        self.learn()
        self.say('Спасибо!',chat)
        self.assertFalse(self.tick(self.now))
        self.assertTrue(memory.due(self.db,self.now+86400,self.prefs))
        self.say('Отменил Atlas')
        self.assertFalse(self.tick(self.now+86400))

    def test_dates_and_limit(self):
        due = datetime.fromtimestamp(self.now+86400,timezone.utc).date().isoformat()
        self.say('Отложил перенос Atlas до '+due)
        self.say('Отложил сборку Boreal до '+due)
        self.learn()
        self.assertFalse(self.tick(self.now))
        first, = self.tick(self.now+86400)
        self.assertIn(due,first)
        self.assertEqual(self.tick(self.now+86500),[first])
        self.assertEqual(len(self.tick(self.now+2*86400)),2)
        self.assertEqual(len(self.tick(self.now+3*86400)),2)

    def test_decline_before_delivery(self):
        self.say('Моя цель — перенести Atlas на SQLite')
        self.say('В проекте Boreal уже настроил SQLite')
        self.learn()
        self.assertTrue(memory.due(self.db,self.now,self.prefs))
        with self.db:
            interests.decline(self.db,'Не следи за Atlas')
            memory.tick(self.db,self.now,self.prefs)
        self.assertFalse(self.tick(self.now))
        self.assertFalse(memory.context(self.db,'Atlas'))

    def test_revocation_and_edits(self):
        self.say('Меня интересует Atlas')
        original = self.say('Моя цель — освоить Atlas')
        self.say('Не хочу изучать Boreal')
        self.say('Моя цель — изучить пароль Polaris')
        self.say('Моя цель — узнать личный адрес Sirius')
        self.learn()
        self.assertFalse(memory.context(self.db,'Boreal Polaris Sirius'))
        self.assertTrue(memory.context(self.db,'Atlas'))
        with self.db:
            self.db.execute('UPDATE turns SET text=? WHERE chat=?',('Предпочитаю Atlas для экспорта',original))
        self.refresh()
        self.assertIn('экспорта',str(memory.context(self.db,'Atlas')))
        profile = interests.handle(self.db,'watch.interests',{})
        item = next(i for i in profile['items'] if i['topic']=='Atlas')
        interests.handle(self.db,'watch.forget',dict(id=item['id'],revision=profile['revision']))
        self.assertFalse(memory.context(self.db,'Atlas'))
        self.say('Моя цель — освоить Atlas')
        self.say('Моя цель — освоить Orion')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Atlas'))
        self.assertTrue(memory.context(self.db,'Orion'))
        with self.db:
            interests.history(self.db,False)
            focus.store(self.db,dict(self.prefs,history=False))
            memory.clear(self.db)
        self.assertFalse(memory.context(self.db,'Orion'))
        self.assertFalse(self.tick(self.now))


if __name__=='__main__':
    unittest.main(verbosity=2)
