"""Private evidence from saved owner turns; no model, search or browser required."""
import asyncio
from pathlib import Path
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from datetime import datetime, timezone

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import interests
from sessions import Sessions, notice
import initiative_context as memory
from watch import Watches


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

    def test_idle_tick_after_a_week_without_updates(self):
        self.say('Не могу сохранить заголовки в проекте Atlas')
        self.say('Отложил проект Atlas: экспорт таблицы в CSV')
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=?',(self.now,))
        self.learn()
        self.db.close()
        self.open()

        async def inbox(op,data):
            self.assertEqual((op,data),('ctl.inbox',{}))
            return dict(paused=False)

        async def idle():
            watches = Watches(self.db,asyncio.Event(),inbox,SimpleNamespace(saved=dict(mode='independent')))
            with patch.object(memory,'active',side_effect=AssertionError('rescanned unchanged facts')):
                for day in range(7):
                    watches.tick(self.now+day*memory.DAY,True)
                    self.assertIsNone(watches.worker)
            when = self.now+7*memory.DAY
            with patch('watch.time.time',return_value=when):
                watches.tick(when,True)
                await watches.worker

        asyncio.run(idle())
        message, = self.db.execute("""SELECT reply FROM turns JOIN watch_notices USING(chat,seq)
                                      WHERE source='local:initiative'""").fetchone()
        for term in ('Atlas','экспорт таблицы в CSV','сохранить заголовки','пример','пустым полем'):
            self.assertIn(term,message)
        self.assertEqual(self.tick(self.now+8*memory.DAY),[message])
        self.say('Вернулся к проекту Atlas')
        self.assertEqual(self.tick(self.now+9*memory.DAY),['Записка отозвана.'])

    def test_project_detail_from_another_chat_is_revocable(self):
        source = self.say('Работаю над проектом Atlas: экспорт каталога')
        self.say('Отложил проект Atlas')
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=?',(self.now,))
        self.learn()
        message, = self.tick(self.now+7*memory.DAY)
        self.assertIn('экспорт каталога',message)
        self.sessions.handle('session.delete',dict(id=source,revision=self.sessions.get(source)['revision']))
        self.assertEqual(self.tick(self.now+8*memory.DAY),['Записка отозвана.'])

    def test_unscheduled_pause_needs_current_unconditional_work(self):
        self.say('Отложил проект Atlas')
        self.say('Коллега отложил проект Luna: импорт таблицы')
        self.say('Поставил проект Aurora на паузу')
        self.say('Отложил проект Solaris на время')
        self.say('Работаю над проектом Boreal с экспортом таблиц')
        self.say('Отложил проект Orion до выхода драйвера')
        self.say('Отложил перенос в проекте Nova, когда появится поддержка Vulkan')
        self.say('Отложил проект Vega: экспорт таблиц')
        stale = self.say('Отложил проект Sirius: перенос базы')
        with self.db:
            self.db.execute('UPDATE interest_turns SET created=?',(self.now,))
            self.db.execute('UPDATE interest_turns SET created=? WHERE chat=?',(self.now-60*memory.DAY,stale))
        self.learn()
        self.assertTrue(memory.due(self.db,self.now+7*memory.DAY,self.prefs))
        self.say('Снова работаю над проектом Vega')
        self.assertFalse(self.tick(self.now+7*memory.DAY))

    def test_skip_missed_preparation(self):
        tomorrow = datetime.fromtimestamp(self.now+memory.DAY,timezone.utc).date().isoformat()
        self.say('Нужно перенести проект Atlas на SQLite к '+tomorrow)
        self.learn()
        self.assertTrue(memory.due(self.db,self.now,self.prefs))
        self.assertFalse(self.tick(self.now+2*memory.DAY))

    def test_explicit_deadline_has_priority_over_an_old_pause(self):
        due = datetime.fromtimestamp(self.now+8*memory.DAY,timezone.utc).date().isoformat()
        self.say('Срок сдачи макета проекта Atlas — '+due)
        self.say('Отложил проект Vega: экспорт таблиц')
        self.learn()
        self.assertFalse(self.tick(self.now+6*memory.DAY))
        message, = self.tick(self.now+7*memory.DAY)
        self.assertIn('макета',message)
        self.assertIn(due,message)

    def test_owner_reports_the_planned_work_done(self):
        self.say('Завтра нужно подготовить демонстрацию проекта Vega')
        self.learn()
        self.assertTrue(memory.due(self.db,self.now,self.prefs))
        self.say('Подготовил демонстрацию проекта Vega')
        self.assertFalse(self.tick(self.now))

    def test_changed_evidence_withdraws_preparation_without_replay(self):
        obstacle = self.say('Не могу настроить шрифты в проекте Atlas')
        self.say('Завтра нужно подготовить показ проекта Atlas')
        self.learn()
        message, = self.tick(self.now)
        self.assertIn('шрифты',message)
        self.sessions.handle('session.delete',dict(id=obstacle,revision=self.sessions.get(obstacle)['revision']))
        self.assertEqual(self.tick(self.now+memory.DAY),['Записка отозвана.'])

    def test_deadline_preparation_changes_across_chats(self):
        def date_in(days):
            return datetime.fromtimestamp(self.now+days*memory.DAY,timezone.utc).date().isoformat()

        self.say('Нужно подготовить демонстрацию проекта Atlas к '+date_in(5))
        self.say('Нужно проверить импорт проекта Vega к '+date_in(5))
        self.learn()
        self.assertFalse(self.tick(self.now))
        self.assertTrue(memory.due(self.db,self.now+4*memory.DAY,self.prefs))
        self.say('Перенёс срок проекта Atlas с '+date_in(5)+' на '+date_in(9))
        self.say('Проект Vega завершён')
        self.assertFalse(self.tick(self.now+4*memory.DAY))
        self.assertFalse(self.tick(self.now+5*memory.DAY))
        message, = self.tick(self.now+8*memory.DAY)
        for term in ('Atlas','демонстрацию',date_in(9),'пример'):
            self.assertIn(term,message)
        self.assertNotIn(date_in(5),message)
        self.assertNotIn('наступил срок',message)
        self.assertEqual(self.tick(self.now+9*memory.DAY),[message])
        self.say('Отменил проект Atlas')
        self.assertEqual(self.tick(self.now+10*memory.DAY),['Записка отозвана.'])

    def test_project_move_follows_the_matching_deadline_without_replay(self):
        first,moved,other = (memory.date_text(self.now//memory.DAY+n) for n in (1,4,7))
        export = self.say('Нужно подготовить экспорт CSV в проекте Atlas к '+first)
        self.say('I need to import JSON in project Atlas by '+other)
        self.learn()
        message, = self.tick(self.now)
        self.assertIn('CSV',message)
        self.say(f'I rescheduled project Atlas from {first} to {moved}')
        self.assertEqual(self.tick(self.now),['Записка отозвана.'])
        goals = {r['chat']:r['summary'] for r in memory.context(self.db,'Мои цели по Atlas')}
        self.assertIn(moved,goals[export])
        self.say(f'Перенёс срок задачи в проекте Atlas: экспорт CSV с {moved} на {first}')
        cancelled = self.say('Отменил экспорт CSV в проекте Atlas')
        self.refresh()
        remaining, = memory.context(self.db,'Что дальше по Atlas?')
        with self.subTest(task='JSON'):
            self.assertIn(other,remaining['summary'])
        self.sessions.handle('session.delete',dict(id=cancelled,revision=self.sessions.get(cancelled)['revision']))
        self.refresh()
        tasks = {r['chat']:r['summary'] for r in memory.context(self.db,'What’s next for Atlas?')}
        self.assertIn(first,tasks[export])
        self.assertEqual(self.tick(self.now+memory.DAY),['Записка отозвана.'])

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

    def test_explicit_decisions_survive_recent_window_and_restart(self):
        source = self.say('Моя цель — перенести Atlas на SQLite')
        self.say('Предпочитаю Python')
        thread = self.say('Как настроить освещение в Godot?')
        for _ in range(260):
            self.say('Как настроить освещение в Godot?',thread)
        self.learn()
        self.db.close()
        self.open()
        self.assertIn('SQLite',str(memory.context(self.db,'Atlas')))
        self.assertIn('Python',str(memory.context(self.db,'Python')))
        self.say('Проект Atlas завершён')
        self.say('Больше не предпочитаю Python')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Atlas'))
        self.assertFalse(memory.context(self.db,'Python'))
        self.sessions.handle('session.delete',dict(id=source,revision=self.sessions.get(source)['revision']))
        self.refresh()
        self.assertFalse(memory.context(self.db,'Atlas'))

    def test_recall_filters_by_intent(self):
        self.say('Моя цель — перенести Atlas на SQLite')
        self.say('Предпочитаю Python')
        self.say('В проекте Boreal использую Vulkan')
        self.say('Меня интересует Godot')
        self.learn()
        for question,expected in [('Какие у меня цели?','Atlas'),('What are my goals?','Atlas'),
                                  ('Напомни мои предпочтения','Python'),('Какие у меня проекты?','Boreal')]:
            with self.subTest(question=question):
                self.assertEqual([x['topic'] for x in memory.context(self.db,question)],[expected])

    def test_distinct_goals_under_same_project(self):
        self.say('Моя цель в проекте Atlas — подготовить экспорт CSV')
        self.say('Моя цель в проекте Atlas — проверить импорт JSON')
        self.learn()
        self.assertEqual(len(memory.context(self.db,'Atlas')),2)
        self.say('Завершил экспорт CSV в проекте Atlas')
        self.refresh()
        self.assertIn('JSON',str(memory.context(self.db,'Atlas')))
        self.assertNotIn('CSV',str(memory.context(self.db,'Atlas')))
        self.say('Проект Atlas завершён')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Atlas'))

    def test_next_step_uses_active_work_without_publishing_a_notice(self):
        task = self.say('Нужно подготовить экспорт CSV в проекте Atlas')
        self.say('Отложил проект Boreal до завтра')
        self.say('Меня интересует Godot')
        self.learn()
        for question in ('Что дальше по Atlas?', 'Какой следующий шаг по Atlas?', 'Что у меня дальше?',
                         'Что у меня в работе?', 'What’s next for Atlas?'):
            with self.subTest(question=question):
                rows = memory.context(self.db,question)
                self.assertEqual([x['chat'] for x in rows],[task])
                self.assertIn('пустым полем',rows[0]['summary'])
        self.assertFalse(self.db.execute('SELECT 1 FROM watch_notices').fetchone())
        self.say('Завершил экспорт CSV в проекте Atlas')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Что дальше по Atlas?'))

    def test_multiple_decisions_have_separate_sources_and_revocation(self):
        first = self.say('Для проекта Atlas предпочитаю Python. Моя цель — перенести Boreal на SQLite.')
        self.learn()
        original, = memory.context(self.db,'Atlas')
        self.assertNotIn('Boreal',original['summary'])
        self.assertIn('SQLite',str(memory.context(self.db,'Boreal')))
        changed = self.say('Теперь для проекта Atlas предпочитаю PostgreSQL')
        self.refresh()
        row, = memory.context(self.db,'Atlas')
        self.assertEqual(row['chat'],changed)
        self.assertIn('PostgreSQL',row['summary'])
        self.sessions.handle('session.delete',dict(id=changed,revision=self.sessions.get(changed)['revision']))
        self.refresh()
        self.assertEqual(memory.context(self.db,'Atlas'),[original])
        self.assertEqual(original['chat'],first)
        self.sessions.handle('session.delete',dict(id=first,revision=self.sessions.get(first)['revision']))
        self.refresh()
        self.assertFalse(memory.context(self.db,'Boreal'))
        self.assertFalse(self.db.execute('SELECT 1 FROM context_slots').fetchone())

    def test_pre_index_chats_migrate_including_previously_unrecognized_text(self):
        self.say('Для проекта Atlas предпочитаю Python. Моя цель — перенести Boreal на SQLite.')
        self.learn()
        with self.db:
            self.db.execute('DROP TABLE IF EXISTS context_slots')
            self.db.execute('DELETE FROM context_facts')
        self.db.close()
        self.open()
        self.refresh()
        self.assertIn('SQLite',str(memory.context(self.db,'Boreal')))
        self.assertIn('Python',str(memory.context(self.db,'Atlas')))

    def test_completed_work_does_not_reopen_after_another_result(self):
        self.say('Нужно подготовить экспорт CSV в проекте Atlas')
        self.say('Подготовил экспорт CSV в проекте Atlas')
        self.say('Подготовил импорт JSON в проекте Atlas')
        self.learn()
        self.assertFalse(memory.context(self.db,'Мои цели'))
        self.assertFalse(memory.context(self.db,'Что дальше по Atlas?'))

    def test_watch_matches_a_project_dependency_in_a_later_digest_item(self):
        task = self.say('Не могу включить Vulkan в проекте Boreal на Godot')
        self.learn()
        self.assertIn('Vulkan',str(memory.context(self.db,'Boreal')))
        def news(text):
            with self.db:
                notice(self.db,'Сводка · Godot',[dict(text=text,url='https://news.example/release')],self.now)
        for title in ('Godot: исправлены шрифты','Unity: добавлена поддержка Vulkan',
                      'Godot: добавлена поддержка звука без Vulkan','Godot: Vulkan запланирован',
                      'Godot: исправлены шрифты\nСовпадение с вашей задачей: Vulkan.'):
            news(title)
            self.assertFalse(self.tick(self.now),title)
        news('Godot: обновление звука\n\nGodot 4.5: добавлена поддержка Vulkan')
        message, = self.tick(self.now)
        for term in ('Boreal','Godot','4.5','Vulkan'):
            self.assertIn(term,message)
        self.assertNotIn('звука',message)
        self.db.close()
        self.open()
        self.assertEqual(self.tick(self.now+memory.DAY),[message])
        self.sessions.handle('session.delete',dict(id=task,revision=self.sessions.get(task)['revision']))
        self.assertEqual(self.tick(self.now+memory.DAY),['Записка отозвана.'])

    def test_search_headline_keeps_its_own_spelling(self):
        self.say('Не могу включить CPP в проекте Boreal на Godot')
        self.learn()
        item = dict(text='Godot Engine: добавлена поддержка C++',url='https://news.example/release')
        result = focus.decide(self.db,'watch','Godot',dict(level='digest',updates=[item]))
        self.assertIn('В заголовке поиска есть совпадение с вашей задачей: C++.',result['updates'][0]['text'])
        with self.db:
            notice(self.db,'Сводка · Godot',result['updates'],self.now)
        message, = self.tick(self.now)
        self.assertIn('В заголовке поиска упоминаются «Godot Engine» и «C++».',message)
        self.assertIn('Не могу включить CPP',message)

    def test_retracted_change_is_not_a_reason_to_resume(self):
        self.say('Вернусь к Atlas, когда появится поддержка Vulkan')
        self.learn()
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: вышло обновление без Vulkan',
                                         url='https://news.example/no')],self.now)
        self.assertFalse(self.tick(self.now))
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: добавлена поддержка Vulkan',
                                         url='https://news.example/release')],self.now)
            notice(self.db,'Atlas',[dict(text='Atlas: поддержка Vulkan отозвана',
                                         url='https://news.example/correction')],self.now)
        self.assertFalse(self.tick(self.now))
        with self.db:
            notice(self.db,'Atlas',[dict(text='Atlas: добавлена поддержка Vulkan',
                                         url='https://news.example/fixed')],self.now)
        message, = self.tick(self.now)
        self.assertIn('Vulkan',message)

    def test_project_pause_suppresses_next_steps_until_resume(self):
        self.say('Работаю над проектом Atlas: экспорт CSV')
        self.say('Не могу настроить импорт JSON в проекте Atlas')
        self.say('Отложил проект Atlas')
        self.learn()
        self.assertFalse(memory.context(self.db,'Что дальше по Atlas?'))
        self.assertIn('Отложил',str(memory.context(self.db,'Atlas')))
        self.say('Возобновил проект Atlas')
        self.refresh()
        self.assertIn('JSON',str(memory.context(self.db,'Что дальше по Atlas?')))

    def test_upgrade_reindexes_old_fragment_numbers_before_recall(self):
        self.say('Предпочитаю Python. Моя цель — перенести Atlas на SQLite.')
        self.learn()
        with self.db:
            self.db.execute('UPDATE context_slots SET part=99 WHERE part=1')
            if 'parser' in {row[1] for row in self.db.execute('PRAGMA table_info(context_scan)')}:
                self.db.execute('ALTER TABLE context_scan DROP COLUMN parser')
        self.db.close()
        self.open()
        self.assertFalse(memory.ready(self.db))
        self.refresh()
        self.assertIn('SQLite',str(memory.context(self.db,'Atlas')))
        self.db.close()
        self.open()
        self.assertTrue(memory.ready(self.db))

    def test_project_queries_keep_shared_tools_and_prefixes_separate(self):
        north = self.say('Нужно подготовить экспорт CSV в проекте Atlas North')
        south = self.say('Нужно подготовить экспорт CSV в проекте Atlas South')
        self.say('Для проекта Space Station 14 предпочитаю C++')
        self.learn()
        for query in ('Что дальше по Atlas North?', 'Мои цели по Atlas North',
                      'Проверь экспорт CSV в проекте Atlas North'):
            with self.subTest(query=query):
                self.assertEqual([item['chat'] for item in memory.context(self.db,query)],[north])
        self.assertIn('C++',str(memory.context(self.db,'Напомни мои предпочтения по SS14')))
        self.say('Проект Atlas North завершён')
        self.refresh()
        self.assertFalse(memory.context(self.db,'Что дальше по Atlas North?'))
        self.assertEqual([item['chat'] for item in memory.context(self.db,'Мои цели')],[south])

if __name__=='__main__':
    unittest.main(verbosity=2)
