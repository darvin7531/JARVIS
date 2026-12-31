"""Exercise the durable initiative outbox against real saved sessions."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import initiative
from sessions import Sessions
from watch import Watches


HOUR = 3600
URL = 'https://news.example/'


class Delivery(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()
        self.rule = dict(topic='Atlas',initiative=focus.plan(focus.DEFAULT,'Atlas'))
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('a',1,?,1)",(json.dumps(self.rule),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('a',?)",(30*initiative.DAY,))

    def open(self):
        self.db = Sessions(self.state).db
        self.addCleanup(self.db.close)
        Watches(self.db,None,None,None)

    def record(self,now,level,*names):
        updates = [dict(text=name,url=URL+name) for name in names]
        with self.db:
            initiative.record(self.db,'a',self.rule,dict(level=level,updates=updates),now)

    def deliver(self,now):
        with self.db:
            initiative.deliver(self.db,now)

    def queue(self):
        return tuple(self.db.execute('SELECT deliver_at,last_alert,json_array_length(pending) FROM initiatives').fetchone())

    def notices(self):
        return [tuple(r) for r in self.db.execute('SELECT text,reply,source FROM turns JOIN watch_notices USING(chat,seq) ORDER BY turns.rowid')]

    def test_quiet_hours_and_cooldown_are_checked_at_delivery(self):
        self.record(21*HOUR,'urgent','late')
        self.assertFalse(self.notices())
        self.deliver(22*HOUR)
        morning = 31*HOUR
        self.assertEqual(self.queue(),(morning,0,1))
        self.deliver(morning)
        self.record(morning+1,'urgent','second')
        self.assertEqual(self.queue(),(morning+HOUR,morning,1))
        with self.db:
            self.db.execute('UPDATE initiatives SET deliver_at=1')
        self.deliver(morning+HOUR-1)
        self.assertEqual(self.queue(),(morning+HOUR,morning,1))
        self.deliver(morning+HOUR)
        self.assertEqual(self.notices(),[('Atlas',name,URL+name) for name in ('late','second')])
        self.record(morning+HOUR+1,'digest','ordinary')
        self.deliver(morning+2*HOUR)
        self.assertEqual(self.queue(),(None,morning+HOUR,0))
        self.assertEqual(self.notices()[-1],('Сводка · Atlas','ordinary',URL+'ordinary'))

    def test_urgent_overflow_waits_for_next_slot(self):
        names = ('a','b','c','d','e','f')
        self.record(21*HOUR,'urgent',*names[:5])
        self.record(21*HOUR+1,'urgent',names[-1])
        sent = 21*HOUR+2
        self.deliver(sent)
        self.assertEqual(self.queue(),(31*HOUR,sent,1))
        self.deliver(31*HOUR)
        self.assertEqual(self.notices(),[('Atlas',name,URL+name) for name in names])
        self.assertEqual(self.queue(),(None,31*HOUR,0))

    def test_reschedule_mixed_queue(self):
        self.record(5*HOUR,'digest','daily')
        self.record(5*HOUR,'urgent','early')
        self.rule['initiative'].update(offset=60,digest=11)
        with self.db:
            self.db.execute('UPDATE watches SET rule=?',(json.dumps(self.rule),))
            initiative.reschedule(self.db,'a',self.rule['initiative'],5*HOUR)
        self.assertEqual(self.queue(),(6*HOUR,0,2))
        self.deliver(6*HOUR)
        self.assertEqual(self.notices(),[('Atlas','early',URL+'early')])
        self.assertEqual(self.queue(),(10*HOUR,6*HOUR,1))
        self.deliver(10*HOUR)
        self.assertEqual(self.queue(),(None,6*HOUR,0))

    def test_due_digest_does_not_downgrade_a_shared_alert(self):
        self.record(6*HOUR,'digest','shared','daily')
        self.record(8*HOUR,'urgent','shared')
        self.deliver(9*HOUR)
        self.assertEqual(self.notices(),[('Atlas','shared',URL+'shared'),
                                         ('Сводка · Atlas','daily',URL+'daily')])
        self.assertEqual(self.queue(),(None,9*HOUR,0))

    def test_delayed_digest_does_not_replay_an_already_queued_alert(self):
        shared = dict(text='Release\nCheck compatibility',url=URL)
        daily = dict(text='Roadmap\nCheck dates',url=URL)
        self.record(5*HOUR,'digest','first')
        with self.db:
            initiative.record(self.db,'a',self.rule,dict(level='digest',updates=[shared,daily]),6*HOUR)
            initiative.record(self.db,'a',self.rule,dict(level='urgent',updates=[shared]),7*HOUR)
        self.deliver(7*HOUR)
        alert = ('Atlas',shared['text'],URL)
        first = ('Сводка · Atlas','first',URL+'first')
        self.assertEqual(self.notices(),[alert])
        with patch('sessions.MAX_TOTAL',len(''.join(alert+first).encode())):
            with self.assertRaisesRegex(ValueError,'sessions_full'):
                self.deliver(9*HOUR)
        self.db.close()
        self.open()
        self.assertEqual(self.notices(),[alert])
        # History remained full beyond the recent-notice window.
        self.deliver(initiative.DAY+9*HOUR)
        self.assertEqual(self.notices(),[alert,first,('Сводка · Atlas',daily['text'],URL)])
        self.assertEqual(self.queue(),(None,7*HOUR,0))

    def test_full_history_retries_delivery_only(self):
        with self.db:
            self.db.execute("UPDATE initiatives SET investigation='[]',claimed=1")
        self.record(12*HOUR,'urgent','one','two')
        # Fail after the first insert so a partial delivery would duplicate it on retry.
        with patch('sessions.MAX_TOTAL',len('Atlasone'+URL+'one')):
            with self.assertRaisesRegex(ValueError,'sessions_full'):
                self.deliver(12*HOUR)
        self.db.close()
        self.open()
        self.assertFalse(self.notices())
        self.assertEqual(self.queue(),(12*HOUR,0,2))
        self.assertEqual(tuple(self.db.execute('SELECT investigation,claimed FROM initiatives').fetchone()),(None,0))
        self.deliver(12*HOUR+1)
        self.deliver(12*HOUR+2)
        self.assertEqual(self.notices(),[('Atlas',name,URL+name) for name in ('one','two')])
        self.assertEqual(self.queue(),(None,12*HOUR+1,0))

    def test_legacy_and_large_digest(self):
        with self.db:
            old = [dict(text='old',url=URL+'0')]
            self.db.execute('UPDATE initiatives SET pending=?,deliver_at=?',(json.dumps(old),9*HOUR))
        for start in range(0,25,5):
            self.record(8*HOUR,'digest',*(str(i) for i in range(start,start+5)))
        self.assertEqual(initiative.describe(self.db,'a')['pending'],26)
        with self.db:
            self.db.execute('UPDATE initiatives SET deliver_at=1')
        self.deliver(8*HOUR+1)
        expected = [('Сводка · Atlas',str(i),URL+str(i)) for i in range(25)]
        expected[0] = ('Сводка · Atlas','old\n\n0',URL+'0')
        self.assertEqual(self.notices(),expected)
        self.assertEqual(self.queue(),(None,0,0))

    def test_simultaneous_alerts_keep_queue_age_and_digest(self):
        # All three alerts have the same morning deadline, in reverse watch order.
        with self.db:
            for key,topic,hour in [('b','Boreal',5),('c','Cirrus',4)]:
                rule = dict(self.rule,topic=topic)
                self.db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,1)',(key,json.dumps(rule)))
                self.db.execute('INSERT INTO initiatives(id,until) VALUES(?,?)',(key,30*initiative.DAY))
                item = dict(text=topic,url=URL+key)
                initiative.record(self.db,key,rule,dict(level='urgent',updates=[item]),hour*HOUR)
        self.record(6*HOUR,'urgent','latest')
        self.record(8*HOUR,'digest','daily')
        self.deliver(9*HOUR)
        self.assertEqual([n[0] for n in self.notices()],['Cirrus','Сводка · Atlas'])
        self.db.close()
        self.open()
        self.deliver(10*HOUR)
        self.assertEqual(self.notices()[-1],('Boreal','Boreal',URL+'b'))
        self.deliver(11*HOUR)
        self.assertEqual([n[1] for n in self.notices()],['Cirrus','daily','Boreal','latest'])

    def test_migrate_owner_cooldown_without_resetting_quota(self):
        now = 12*HOUR
        with self.db:
            self.db.execute('ALTER TABLE attention DROP COLUMN last_alert')
            self.db.execute('UPDATE attention SET day=1,calls=7')
            self.db.execute('UPDATE initiatives SET last_alert=?',(now-HOUR,))
            self.db.execute("INSERT INTO focus_saved(interest,last_alert) VALUES('parked',?)",(now,))
        self.db.close()
        self.open()
        self.assertEqual(tuple(self.db.execute('SELECT day,calls,last_alert FROM attention').fetchone()),(1,7,now))
        self.record(now+1,'urgent','new')
        self.assertEqual(self.queue(),(now+HOUR,now-HOUR,1))
        self.deliver(now+HOUR)
        self.assertEqual(self.notices(),[('Atlas','new',URL+'new')])

    def test_shared_finding_does_not_take_another_slot(self):
        now = 12*HOUR
        self.record(now,'urgent','shared')
        self.deliver(now)
        other = dict(self.rule,topic='Boreal')
        shared = dict(text='shared',url=URL+'shared')
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('b',1,?,1)",(json.dumps(other),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('b',?)",(30*initiative.DAY,))
            initiative.record(self.db,'b',other,dict(level='urgent',updates=[shared]),now+1)
        self.db.close()
        self.open()
        self.deliver(now+HOUR)
        self.assertEqual(self.notices(),[('Atlas','shared',shared['url'])])
        self.assertEqual(initiative.describe(self.db,'b')['pending'],0)
        with self.db:
            changed = dict(shared,text='correction')
            initiative.record(self.db,'b',other,dict(level='urgent',updates=[changed]),now+HOUR+1)
        self.deliver(now+HOUR+1)
        self.assertEqual(self.notices()[-1],('Boreal','correction',shared['url']))

    def test_duplicate_does_not_move_a_newer_alert_ahead_of_another_topic(self):
        shared = dict(text='Release\nCheck compatibility',url=URL)
        page = [dict(text='Patch',url=URL),shared]
        with self.db:
            initiative.record(self.db,'a',self.rule,dict(level='urgent',updates=page),7*HOUR)
        self.deliver(7*HOUR)
        other = dict(self.rule,topic='Boreal')
        with self.db:
            initiative.record(self.db,'a',self.rule,dict(level='urgent',updates=[shared]),7*HOUR+1)
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('b',1,?,1)",(json.dumps(other),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('b',?)",(30*initiative.DAY,))
            item = dict(text='older',url=URL+'older')
            initiative.record(self.db,'b',other,dict(level='urgent',updates=[item]),7*HOUR+2)
        self.record(7*HOUR+3,'urgent','newer')
        self.db.close()
        self.open()
        self.deliver(8*HOUR)
        self.deliver(9*HOUR)
        self.assertEqual([n[1] for n in self.notices()],['Patch\n\n'+shared['text'],'older','newer'])

    def test_owner_cooldown_across_topics_and_restart(self):
        now = 12*HOUR
        self.record(now,'urgent','first')
        self.deliver(now)
        self.db.close()
        self.open()
        other = dict(self.rule,topic='Boreal')
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('b',1,?,1)",(json.dumps(other),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('b',?)",(30*initiative.DAY,))
            initiative.record(self.db,'b',other,dict(level='urgent',updates=[dict(text='next',url=URL+'next')]),now+1)
        self.deliver(now+2)
        self.assertEqual([n[0] for n in self.notices()],['Atlas'])
        self.deliver(now+HOUR)
        self.assertEqual([n[0] for n in self.notices()],['Atlas','Boreal'])

if __name__=='__main__':
    unittest.main(verbosity=2)
