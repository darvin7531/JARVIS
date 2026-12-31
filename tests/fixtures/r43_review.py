"""Owner regressions across real saved conversations, the scheduler and the queue."""
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import initiative
import interests
import watch_research
from extensions import Extensions
from jobs import Jobs
from sessions import Sessions


class Review(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        state = Path(temp.name)
        self.sessions = Sessions(state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.jobs = Jobs(self.db,Extensions(state,'http://127.0.0.1'),None,lambda:True)
        self.now = int(time.time())
        self.policy = dict(mode='independent',revision=1)
        self.prefs = focus.save(self.db,dict(focus.DEFAULT,history=True,policy=1,public=True,
                                endpoint='https://cloud.example/search'),self.policy)

    def say(self,topic):
        save = self.sessions.begin({'class':'public','text':'Меня интересует '+topic,
                                    'destination':{'model':'local'}},dict(id=None,revision=0,context=False))
        save('OK',1)

    def reconcile(self):
        with self.db:
            focus.reconcile(self.db,self.prefs,self.now)
        return self.jobs.watches.handle('watch.list',{})

    def test_names_stay_local(self):
        self.say('иван иванов')
        self.assertFalse(self.reconcile())

    def test_project_labels(self):
        for name in ('Space Station 14','C++','Unreal Engine'):
            self.say(name)
        self.assertEqual(len(interests.handle(self.db,'watch.interests',{})['items']),3)
        self.assertEqual(len(interests.ranked(self.db,self.now)),3)

    def test_schedule_edit_keeps_findings(self):
        self.say('Godot')
        row, = self.reconcile()
        rule = json.loads(self.db.execute('SELECT rule FROM watches').fetchone()[0])
        with self.db:
            initiative.record(self.db,row['id'],rule,dict(level='digest',updates=[
                dict(text='Godot patch',url='https://news.example/patch')]),self.now)
        self.prefs = focus.save(self.db,dict(self.prefs,policy=1,public=True,digest=11),self.policy)
        self.assertEqual(self.reconcile()[0]['pending'],1)

    def test_mixed_delivery(self):
        self.say('Godot')
        self.prefs = focus.save(self.db,dict(self.prefs,policy=1,public=True,digest=23),self.policy)
        row, = self.reconcile()
        rule = json.loads(self.db.execute('SELECT rule FROM watches').fetchone()[0])
        midnight = self.now//86400*86400
        with self.db:
            for hour,level in [(20,'digest'),(22,'urgent')]:
                item = dict(text=level,url='https://news.example/'+level)
                initiative.record(self.db,row['id'],rule,dict(level=level,updates=[item]),midnight+hour*3600)
            initiative.deliver(self.db,midnight+23*3600)
            self.assertEqual([r[0] for r in self.db.execute('SELECT reply FROM turns JOIN watch_notices USING(chat,seq)')],['digest'])
            initiative.deliver(self.db,midnight+31*3600)
            self.assertEqual(self.db.execute('SELECT count(*) FROM watch_notices').fetchone()[0],2)

    def test_relative_paths_redacted(self):
        self.assertEqual(watch_research.public_text('Atlas /preview/report?id=123 released'),'Atlas released')

    def test_queue_reclaims_completed(self):
        for n in range(64):
            self.jobs.enqueue([(str(n),dict(goal='test'),self.now,[],None)])
            with self.db:
                self.db.execute("UPDATE agent_jobs SET status='done',unread=0,progress=? WHERE id=?",
                                (json.dumps(dict(answer='done')),str(n)))
        self.jobs.enqueue([('next',dict(goal='next'),self.now,[],None)])
        self.assertEqual(self.jobs.get('next')['status'],'queued')


if __name__=='__main__':
    unittest.main(verbosity=2)
