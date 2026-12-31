"""Owner regressions across real saved conversations, the scheduler and the queue."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request


def reopen_review(origin,state):
    from playwright.sync_api import expect, sync_playwright

    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        context = browser.new_context()
        page, other = context.new_page(),context.new_page()
        decisions = []

        def post(op,**data):
            return other.request.post(origin+'/api',data=dict(op=op,data=data),
                                      headers={'Origin':origin,'X-Panel':'1'})

        def ok(op,**data):
            reply = post(op,**data)
            assert reply.ok,(op,reply.status,reply.json().get('error'))
            return reply.json()['ok']

        ok('setup',invite=(state/'invite').read_text().strip(),password=secrets.token_urlsafe(24))
        chat, = ok('session.list')
        worker, join = ok('session.open',id=chat['id'])['turns'][-1]['jobs']
        job = ok('jobs.open',id=worker)
        ok('save_provider',kind='local',base_url=job['destination']['base_url'],
           models=dict.fromkeys(('t1','t2','t3'),'lab'),limit=100000,max_output=512,allow_public=True)
        page.goto(origin)
        result = page.locator('.assistant-monitor #agent-result')
        expect(result).to_have_value('Atlas private')
        result.fill('Atlas')
        page.check('#agent-public')
        other.goto(origin)
        expect(other.locator('#agent-result')).to_have_value('Atlas private')
        expect(other.locator('#agent-public')).not_to_be_checked()

        # Settle and archive the plan between the reloading tab's session.open and jobs.list.
        def delay(route):
            op = route.request.post_data_json['op']
            if op in ('jobs.approve','jobs.share'):
                decisions.append(op)
            if op!='session.open':
                return route.continue_()
            response = route.fetch()
            if response.json()['ok']['turns'][-1].get('jobs'):
                ok('jobs.stop_plan',id=join,revision=ok('jobs.open',id=join)['revision'])
                task = {k:job[k] for k in ('goal','tier','class','steps','max_output','selected','grants','destination')}
                ok('jobs.add',task=task,background=True,at=int(time.time())+3600,after=[],count=1,interval=0)
                archived = ok('jobs.open',id=worker)
                assert archived['archive'] and archived['revision']!=job['revision']
                stale = post('jobs.share',id=worker,revision=job['revision'],text='Atlas',**{'class':'public'})
                assert stale.status==409 and stale.json()=={'error':'stale_review'}
                assert ok('jobs.open',id=worker)==archived
            route.fulfill(response=response)

        page.route(origin+'/api',delay)
        page.reload()
        expect(page.locator('.thread .reply .bubble')).to_contain_text('Задание остановлено')
        expect(page.locator('#draft')).to_be_visible()
        expect(page.locator('#send')).to_be_enabled()
        expect(result).to_have_count(0)
        assert not decisions
        browser.close()


# The hosted workflow installs Playwright in PATH's Python and gateway dependencies in system Python.
if __name__=='__main__' and sys.argv[1:2]==['--browser']:
    assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
    reopen_review(sys.argv[2],Path(sys.argv[3]))
    sys.exit()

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
        self.state = state = Path(temp.name)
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

    def test_reload_during_share_archival(self):
        self.assertEqual(os.environ.get('RUNNER_ENVIRONMENT'),'github-hosted')
        origin = 'http://127.0.0.1:18184'
        run = [sys.executable,'-I','web/server.py','--state',self.state,'--binary','target/debug/jarvis','--origin',origin]
        subprocess.run(run+['init'],check=True)
        dest = dict(kind='local',base_url='http://127.0.0.1:18185/v1',model='lab')
        focus.revoke(self.db,forget=True)
        config = dict(kind='local',base_url=dest['base_url'],models={'t2':'lab'},max_output=512)
        lead = dict(destination=dest,tier='t2',max_output=256)
        profile = dict(id='assistant',role='JARVIS',instructions='Read Atlas',**lead)
        scope = dict(selected=[dict(builtin='memory',host='web')],grants=[],steps=2)
        plan = dict(goal='Atlas',coordinator=lead,nodes=[dict(task='Read Atlas',after=[])],
                    profiles=[profile],targets=[lead],access=[scope])
        entries = self.jobs.plans.entries(plan,config)
        ids = [entry[0] for entry in entries]
        save = self.sessions.begin({'class':'public','text':'Atlas','destination':dest},
                                   dict(id=None,revision=0,context=False))
        self.jobs.enqueue(entries,chat=lambda:save('',0,ids))
        event = dict(name='memory',label='Core / memory / web',arguments='{"query":"Atlas"}',
                     status='share',result='Atlas private',auto=False)
        self.jobs.finish(self.jobs.get(ids[0]),'share',progress=dict(stage='work',events=[event],tokens=1))
        with self.db:
            self.db.execute('UPDATE agent_jobs SET expires=? WHERE id=?',(self.now+900,ids[0]))
        self.jobs.enqueue([(str(i),dict(goal='later'),self.now+3600,[],None) for i in range(64-len(ids))])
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
    unittest.main(verbosity=2)
