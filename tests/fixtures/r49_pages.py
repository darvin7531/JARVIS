"""Saved chat windows use the original transcript and a revision-bound cursor."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from history_pages import page
from sessions import Sessions, notice


class Pages(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()

    def open(self):
        self.sessions = Sessions(self.state)
        self.addCleanup(self.sessions.db.close)

    def chat(self,count,jobs=None):
        key = dict(id=None,revision=0)
        for n in range(1,count+1):
            data = {'class':'public','text':f'Вопрос {n}.','destination':{'model':'lab'}}
            save = self.sessions.begin(data,dict(key,context=False))
            meta = save(f'Ответ {n}.',n,jobs if n==count else None)
            key = dict(id=meta['id'],revision=meta['revision'])
        return key

    def test_estimate_survives_reopen_in_both_history_views(self):
        key = self.chat(1)
        data = {'class':'public','text':'next','destination':{'model':'lab'}}
        self.sessions.begin(data,dict(key,context=False))('reply',77,estimated=True)
        self.sessions.db.close()
        self.open()
        request = dict(id=key['id'])
        for chat in (self.sessions.handle('session.open',request),page(self.sessions,request)):
            self.assertNotIn('estimated',chat['turns'][0])
            self.assertIs(chat['turns'][1]['estimated'],True)
            self.assertEqual(chat['turns'][1]['tokens'],77)

    def test_restore_and_prepend(self):
        key = self.chat(65,['queued'])
        self.sessions.db.close()
        self.open()
        match, = self.sessions.listing('оТвЕт 1.')
        self.assertEqual(match['id'],key['id'])
        request = dict(id=key['id'])
        full = self.sessions.handle('session.open',request)
        latest = page(self.sessions,request)
        self.assertEqual(latest,dict(full,turns=full['turns'][-32:],before=34))
        self.assertEqual(latest['turns'][-1]['jobs'],['queued'])
        middle = page(self.sessions,dict(key,before=latest['before']))
        self.assertEqual(middle['before'],2)
        first = page(self.sessions,dict(key,before=middle['before']))
        self.assertIsNone(first['before'])
        self.assertEqual(first['turns']+middle['turns']+latest['turns'],full['turns'])

    def test_cursor_validation_and_revision(self):
        key = self.chat(32)
        self.assertIsNone(page(self.sessions,dict(id=key['id']))['before'])
        cursor = dict(key,before=2)
        for bad in [dict(id=key['id'],before=2),key,dict(cursor,limit=100),
                    dict(cursor,revision=False),dict(cursor,id=[]),
                    *(dict(cursor,before=value) for value in (None,True,1,0,-1,33,2.0,'2',2**63))]:
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError,'invalid_request'):
                page(self.sessions,bad)
        self.assertEqual(len(page(self.sessions,cursor)['turns']),1)
        self.sessions.handle('session.rename',dict(key,title='Другой заголовок'))
        with self.assertRaisesRegex(ValueError,'session_stale'):
            page(self.sessions,cursor)
        with self.assertRaisesRegex(ValueError,'session_stale'):
            page(self.sessions,dict(cursor,id='missing'))

    def test_watch_is_complete_before_seen(self):
        with self.sessions.db as db:
            for n in range(33):
                notice(db,'Atlas',[dict(text=str(n),url='local:initiative')],n)
        chat, = self.sessions.listing('')
        request = dict(id=chat['id'])
        self.assertEqual(page(self.sessions,request),
                         dict(self.sessions.handle('session.open',request),before=None))
        self.assertEqual(self.sessions.listing('')[0]['unread'],33)


if __name__=='__main__':
    unittest.main()
