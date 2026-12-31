"""Prepared history never rewrites the transcript or grants disclosure by itself."""
import asyncio
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from sessions import Sessions

DEST = dict(kind='openai',base_url='https://cloud.example/v1',model='lab')
CONFIG = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind=DEST['kind'],
              base_url=DEST['base_url'],models={'t2':'lab'},max_output=512)


class Preparation(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.open()
        self.key = dict(id=None,revision=0)
        self.calls = []

    def open(self):
        self.sessions = Sessions(self.state)
        self.addCleanup(self.sessions.db.close)

    def add(self,text,**extra):
        data = dict(text=text,destination=DEST,tier='t2',**extra)
        data['class'] = 'public'
        commit = self.sessions.begin(data,dict(self.key,context=False))
        meta = commit('Ответ на '+text,17)
        self.key.update(id=meta['id'],revision=meta['revision'])

    async def test_local_prefix_survives_restart_and_keeps_fresh_tail(self):
        for i in range(24):
            self.add(f'Проверить src/view{i}.rs')
        data = dict(text='Продолжай',destination=dict(DEST,kind='local'))
        data['class'] = 'public'
        self.sessions.begin(data,dict(self.key,context=True))
        self.assertIn('Сводка',str(data['history']))
        self.assertEqual(data['history'][-1]['text'],'Проверить src/view23.rs')
        self.assertLessEqual(len(data['history']),16)
        self.sessions.db.close()
        self.open()
        state = self.sessions.prepared.describe(self.key,CONFIG)
        self.assertFalse(state['enabled'])
        self.assertEqual(state['status'],'local')
        self.assertGreater(state['through'],0)
        self.assertLess(state['through'],24)
        self.assertEqual(len(self.sessions.handle('session.open',{'id':self.key['id']})['turns']),24)


if __name__=='__main__':
    unittest.main(verbosity=2)
