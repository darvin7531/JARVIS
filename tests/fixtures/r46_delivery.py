"""Telegram delivery against the saved chat, job and watch tables, without a network."""
import asyncio
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import telegram_delivery as delivery
from extensions import Extensions
from jobs import Jobs
from sessions import Sessions, notice


class Delivery(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()

    def open(self):
        self.sessions = Sessions(self.state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.jobs = Jobs(self.db,Extensions(self.state,'https://panel.example'),None,lambda:False)
        delivery.init(self.db)

    def turn(self,reply,chat=None,jobs=None):
        data = {'class':'public','text':'private prompt','destination':{'model':'lab'}}
        revision = self.sessions.get(chat)['revision'] if chat else 0
        commit = self.sessions.begin(data,dict(id=chat,revision=revision,context=False))
        saved = commit(reply,0,jobs)
        return saved['id'],saved['count']

    def claim(self):
        with self.db:
            item=delivery.claim(self.db)
            return item[1] if item else None

    def test_wait_prompt_and_exact_final_turn(self):
        for status in ('review','share','checkpoint'):
            key = 'private-'+status
            self.jobs.enqueue([(key,dict(goal=key),0,[],None)])
            chat,_ = self.turn('web before')
            turn = self.turn('private placeholder',chat,[key])
            with self.db:
                delivery.track(self.db,*turn)
            self.assertIsNone(self.claim())
            self.jobs.finish(self.jobs.get(key),status)
            self.assertEqual(self.claim(),'Откройте очередь JARVIS в панели для продолжения.')
            self.db.close()
            self.open()
            self.assertIsNone(self.claim())
            self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer='final',tokens=1))
            self.turn('web after',chat)
            self.assertEqual(self.claim(),'final')
            self.assertEqual(delivery.task_marker(self.db),0)
            self.db.close()
            self.open()
            self.assertIsNone(self.claim())

    def test_only_new_unread_completed_tasks(self):
        def finish(key,status='done'):
            self.jobs.enqueue([(key,dict(goal='private goal'),0,[],None)])
            self.jobs.finish(self.jobs.get(key),status,progress=dict(answer='private result',tokens=1))

        finish('old')
        marker = delivery.task_marker(self.db)
        self.assertGreater(marker,0)
        self.jobs.finish(self.jobs.get('old'),'done')
        for status in ('failed','cancelled','blocked','checkpoint'):
            finish(status,status)
        self.assertEqual(delivery.new_tasks(self.db,marker),(marker,False))
        for action in ('jobs.ack','jobs.delete'):
            finish(action)
            data = dict(id=action,revision=self.jobs.get(action)['revision'])
            asyncio.run(self.jobs.handle(action,data,None))
            latest,found = delivery.new_tasks(self.db,marker)
            self.assertGreater(latest,marker)
            self.assertIs(found,False)
            marker = latest
        self.assertIsNone(self.db.execute("SELECT 1 FROM telegram_tasks WHERE job='jobs.delete'").fetchone())
        finish('fresh')
        self.db.close()
        self.open()
        latest,found = delivery.new_tasks(self.db,marker)
        self.assertIs(found,True)
        self.assertEqual(delivery.new_tasks(self.db,latest),(latest,False))
        self.assertEqual(self.jobs.get('fresh')['unread'],1)
        self.assertEqual(delivery.notice_marker(self.db),0)
        self.assertIsNone(self.claim())

    def test_exclude_only_the_tracked_turn(self):
        self.jobs.enqueue([(key,dict(goal=key),0,[],None) for key in ('one','two','panel')])
        chat,seq = self.turn('',jobs=['one','two'])
        with self.db:
            delivery.track(self.db,chat,seq)
        for key in ('one','two'):
            self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer=key,tokens=1))
        self.assertEqual(delivery.task_marker(self.db),0)
        self.turn('',chat,['panel'])
        self.jobs.finish(self.jobs.get('panel'),'done',progress=dict(answer='private',tokens=1))
        self.assertEqual(self.claim(),'two')
        self.assertIs(delivery.new_tasks(self.db,0)[1],True)

    def test_attempts_keep_only_last_ten_references(self):
        chat=None
        for i in range(12):
            chat,seq=self.turn('private text',chat)
            with self.db:delivery.track(self.db,chat,seq)
            self.assertEqual(self.claim(),'private text')
        self.assertEqual([r['seq'] for r in delivery.history(self.db)],list(range(12,2,-1)))
        self.assertEqual(self.db.execute('SELECT count(*) FROM telegram_attempts').fetchone()[0],10)

    def test_rollback_revoke_and_delete(self):
        turn = self.turn('answer')
        delivery.track(self.db,*turn)
        self.db.rollback()
        self.assertIsNone(self.claim())
        with self.db:
            delivery.track(self.db,*turn)
        delivery.clear(self.db)
        self.db.rollback()
        self.assertEqual(delivery.claim(self.db)[1],'answer')
        self.db.rollback()
        self.assertFalse(delivery.history(self.db))
        self.assertEqual(self.claim(),'answer')
        for delete in (False,True):
            chat,seq = self.turn('must not send')
            with self.db:
                delivery.track(self.db,chat,seq)
            if delete:
                self.sessions.handle('session.delete',dict(id=chat,revision=1))
            else:
                with self.db:
                    delivery.clear(self.db)
            self.assertIsNone(self.db.execute('SELECT 1 FROM telegram_outbox').fetchone())
            self.assertIsNone(self.claim())

    def test_ready_and_length(self):
        for reply in ('','я'*3800,'я'*3801):
            turn = self.turn(reply)
            with self.db:
                delivery.track(self.db,*turn)
        self.assertEqual(self.claim(),'я'*3800)
        self.assertEqual(self.claim(),'Откройте панель JARVIS, чтобы прочитать полный ответ.')
        self.assertIsNone(self.claim())

    def test_only_new_unread_notices(self):
        def append():
            with self.db:
                notice(self.db,'private topic',[dict(text='private news',url='https://news.example/')],42)
            chat, = self.sessions.listing('')
            return dict(id=chat['id'],revision=chat['revision'])

        append()
        marker = delivery.notice_marker(self.db)
        self.assertEqual(delivery.new_notices(self.db,marker),(marker,False))
        self.sessions.handle('session.seen',append())
        seen,found = delivery.new_notices(self.db,marker)
        self.assertGreater(seen,marker)
        self.assertIs(found,False)
        self.sessions.handle('session.delete',append())
        deleted,found = delivery.new_notices(self.db,seen)
        self.assertGreater(deleted,seen)
        self.assertIs(found,False)
        append()
        append()
        self.db.close()
        self.open()
        latest,found = delivery.new_notices(self.db,deleted)
        self.assertIs(found,True)
        self.assertEqual(delivery.new_notices(self.db,latest),(latest,False))
        self.assertEqual(self.sessions.listing('')[0]['unread'],2)
        self.assertIsNone(self.claim())


if __name__ == '__main__':
    unittest.main()
