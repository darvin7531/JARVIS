"""Notice provenance stays private and follows the delivered watch, not its title."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import focus
import initiative
from sessions import Sessions, notice
from watch import Watches


class Origin(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()

    def open(self):
        self.sessions = Sessions(self.state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)

    def origins(self):
        return [tuple(r) for r in self.db.execute('''SELECT reply,watch_id FROM turns
            JOIN watch_notices USING(chat,seq) ORDER BY turns.rowid''')]

    def test_legacy_and_unattributed_without_watches(self):
        update = [dict(text='Release',url='https://news.example/')]
        with self.db:
            notice(self.db,'Atlas',update,42)
            self.db.execute('UPDATE watch_notices SET unread=0')
            self.db.execute('ALTER TABLE watch_notices DROP COLUMN watch_id')
        self.db.close()
        self.open()
        with self.db:
            notice(self.db,'Atlas',update,43,watch_id='first')
            notice(self.db,'Atlas',update,44)
        self.db.close()
        self.open()
        self.assertEqual(self.origins(),[('Release',None),('Release','first'),('Release',None)])
        chat, = self.sessions.listing('')
        self.assertEqual(chat['unread'],2)
        turns = self.sessions.handle('session.open',dict(id=chat['id']))['turns']
        self.assertEqual(turns,[dict(text='Atlas',reply='Release',model='JARVIS',tokens=0,
                                    source=update[0]['url'],created=t) for t in (42,43,44)])

    def test_same_topic_rollback_and_deletion(self):
        Watches(self.db,None,None,None)
        now = 9*3600
        with self.db:
            for key,text in [('first','One'),('second','Two')]:
                rule = dict(topic='Atlas',url='https://news.example/'+key,initiative=focus.plan(focus.DEFAULT,'Atlas'))
                self.db.execute('INSERT INTO watches(id,revision,rule,due) VALUES(?,1,?,1)',(key,json.dumps(rule)))
                self.db.execute('INSERT INTO initiatives(id,until) VALUES(?,?)',(key,initiative.DAY))
                updates = [dict(text=text,url='https://news.example/shared')]
                initiative.record(self.db,key,rule,dict(level='digest',updates=updates),now)
        expected = [('One','first'),('Two','second')]
        initiative.deliver(self.db,now)
        self.assertEqual(self.origins(),expected)
        self.db.rollback()
        self.assertEqual(self.origins(),[])
        with self.db:
            initiative.deliver(self.db,now)
            self.db.execute('DELETE FROM watches')
        self.assertEqual(self.origins(),expected)
        chat, = self.sessions.listing('')
        self.sessions.handle('session.delete',dict(id=chat['id'],revision=chat['revision']))
        self.assertIsNone(self.db.execute('SELECT 1 FROM watch_notices').fetchone())


if __name__=='__main__':
    unittest.main()
