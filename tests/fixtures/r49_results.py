"""Large tool output belongs to the saved job, not to the transcript or delivery."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import unittest
import urllib.request

sys.path.insert(0,str(Path(__file__).resolve().parent))


def browser(origin,state):
    import secrets
    from panel_nav import settings
    from playwright.sync_api import expect, sync_playwright

    with sync_playwright() as pw:
        chrome = pw.chromium.launch(channel='chrome',headless=True)
        page = chrome.new_page()
        calls = []
        def watch(request):
            if request.url==origin+'/api' and request.post_data_json['op']=='jobs.result':
                calls.append(request.post_data_json['data'])
        page.on('request',watch)
        page.goto(origin)
        page.fill('#invite',(state/'invite').read_text().strip())
        page.fill('#password',secrets.token_urlsafe(24))
        page.click('#enter')
        settings(page,'jobs')
        card = page.locator('.agent-event')
        card.locator('summary').click()
        expect(card).to_contain_text('<b>данные</b>')
        expect(card).not_to_contain_text('private-tail')
        assert not calls
        card.get_by_role('button',name='Показать полный результат').click()
        expect(card).to_contain_text('private-tail')
        expect(card.locator('b')).to_have_count(0)
        card.get_by_role('button',name='Свернуть результат').click()
        expect(card).not_to_contain_text('private-tail')
        assert calls==[dict(id='job',revision=2,index=0)]
        chrome.close()


if __name__=='__main__' and sys.argv[1:2]==['--browser']:
    assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
    browser(sys.argv[2],Path(sys.argv[3]))
    sys.exit()

import r43_queue as fixture
import telegram_content
from jobs import READ_ONLY
from telegram import Telegram


RAW = '<b>данные</b>\n'+'🌍'*1800+'\x00private-tail'
SHARED = 'public '*800+'shared-tail'


class Results(unittest.IsolatedAsyncioTestCase):
    setUp = fixture.Queue.setUp
    open = fixture.Queue.open
    api = fixture.Queue.api
    entry = fixture.Queue.entry

    async def test_terminal_read_is_lossless_and_local(self):
        Telegram(self.state,self.sessions,self.jobs,None)
        save = self.sessions.begin({'class':'public','text':'prompt','destination':{'model':'lab'}},
                                   dict(id=None,revision=0,context=False))
        task = {'class':'public','goal':'work','selected':[],'steps':0,'grants':[]}
        meta = self.jobs.enqueue([('work',task,0,[],None)],chat=lambda:save('',1,['work']))
        small = dict(name='memory',status='sent',result='Я'*2048,shared='excerpt')
        events = [small,dict(small,result=RAW),dict(small,result=SHARED,shared=SHARED),
                  dict(small,result=RAW,shared=SHARED)]
        self.jobs.finish(self.jobs.get('work'),'done',progress=dict(answer='final',events=events,tokens=3))
        saved = self.jobs.get('work')['progress']
        self.assertEqual(json.loads(saved)['events'],events)
        self.assertIn('jobs.result',READ_ONLY)
        before = self.db.total_changes
        job = await self.api('open',id='work')
        ref = dict(id='work',revision=job['revision'])
        self.assertNotRegex(str(job),'private-tail|shared-tail')
        self.assertEqual(job['events'][0],small)
        self.assertEqual(job['events'][1]['shared'],'excerpt')
        preview = job['events'][1]['archived']['result']
        self.assertEqual(preview,dict(text=RAW[:256],size=len(RAW)))
        self.assertEqual(await self.api('result',**ref,index=1),dict(result=RAW))
        self.assertEqual(await self.api('result',**ref,index=2),dict(both=SHARED))
        self.assertEqual(await self.api('result',**ref,index=3),dict(result=RAW,shared=SHARED))
        self.assertEqual(self.db.total_changes,before)
        self.assertEqual(telegram_content.task(self.db,0,True)[1],telegram_content.TASK)
        turn, = self.sessions.handle('session.open',dict(id=meta['id']))['turns']
        self.assertEqual(turn['reply'],'final')
        follow = {'class':'public','text':'next','destination':{'kind':'local','model':'lab'}}
        self.sessions.begin(follow,dict(id=meta['id'],revision=self.sessions.get(meta['id'])['revision'],context=True))
        self.assertEqual(follow['history'],[dict(text='prompt',reply='final')])
        for value in (turn,await self.api('list'),await self.api('evidence',**ref)):
            self.assertNotRegex(str(value),'данные|private-tail|shared-tail')
        self.jobs.enqueue([self.entry(str(i)) for i in range(64)])
        self.db.close()
        self.open()
        self.assertEqual(self.jobs.get('work')['progress'],saved)
        self.assertNotIn('данные',str(await self.api('archive')))
        self.assertTrue((await self.api('open',id='work'))['archive'])
        self.assertEqual(await self.api('result',**ref,index=1),dict(result=RAW))
        for change in (dict(index=True),dict(index=-1),dict(index=0),dict(index=4),
                       dict(revision=True),dict(revision=1),dict(field='answer')):
            with self.assertRaises(ValueError):
                await self.api('result',**(dict(ref,index=1)|change))
        await self.api('delete',**ref)
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.api('result',**ref,index=1)

    async def test_pending_decisions_keep_exact_input(self):
        for status in ('review','share','checkpoint'):
            self.jobs.enqueue([self.entry(status)])
            events = [dict(name='memory',status='sent',result=RAW,shared=SHARED),
                      dict(name='memory',status=status,arguments='{}')]
            if status=='share':
                events[-1]['result'] = RAW
            self.jobs.finish(self.jobs.get(status),status,progress=dict(events=events,tokens=1))
            job = await self.api('open',id=status)
            self.assertEqual(job['events'],events)
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.api('result',id=status,revision=job['revision'],index=0)
            ref = dict(id=status,revision=job['revision'])
            await self.api('cancel',**ref)
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.api('result',**ref,index=0)
            ref['revision'] = self.jobs.get(status)['revision']
            self.assertEqual(await self.api('result',**ref,index=0),dict(result=RAW,shared=SHARED))

    def test_browser_reads_only_on_click(self):
        self.assertEqual(os.environ.get('RUNNER_ENVIRONMENT'),'github-hosted')
        origin = 'http://127.0.0.1:18194'
        run = [sys.executable,'-I','web/server.py','--state',self.state,'--binary','target/debug/jarvis','--origin',origin]
        subprocess.run(run+['init'],check=True)
        task = dict(goal='Atlas',steps=1,selected=[],tier='t2',destination=dict(model='lab',base_url=origin))
        self.jobs.enqueue([('job',task,0,[],None)])
        event = dict(name='memory',status='sent',label='Atlas',arguments='{}',result=RAW,shared='excerpt')
        self.jobs.finish(self.jobs.get('job'),'done',progress=dict(answer='final',events=[event],tokens=1))
        self.db.close()
        app = subprocess.Popen(run+['serve'])
        try:
            for _ in range(100):
                try:
                    with urllib.request.urlopen(origin,timeout=1):
                        break
                except OSError:
                    time.sleep(.1)
            else:
                self.fail('missing gateway')
            subprocess.run(['python3',__file__,'--browser',origin,self.state],check=True,timeout=60)
        finally:
            app.terminate()
            app.wait(timeout=10)


if __name__=='__main__':
    unittest.main()
