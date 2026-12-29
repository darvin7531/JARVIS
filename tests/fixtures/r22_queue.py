"""Hosted real gateway restart, owner review, offline checks and stale approvals."""
import http.cookiejar
import http.server
import json
import os
from pathlib import Path
import secrets
import subprocess as sp
import tempfile
import threading
import time
import urllib.error
import urllib.request

import r23_specialists
import r24_plans
import r25_experience
import r26_tools
import r27_checkpoints


class Model(http.server.BaseHTTPRequestHandler):
    seen = []
    wake = threading.Event()
    held = threading.Event()
    release = threading.Event()
    cancel_pending = threading.Event()
    settle = threading.Event()

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        msgs = data['messages']
        goal = msgs[0]['content'].split('Task: ')[-1]
        planning = goal.startswith(('REFLECT:', 'REPLAN:', 'PLAN:', 'WORK:', 'REVISE:', 'CHECK:', 'JOIN:'))
        specialist = '-only' in msgs[0]['content']
        if not planning and not specialist:
            assert [x['function']['name'] for x in data['tools']] == ['memory']
        self.seen.append((goal, len(msgs), time.time()))
        if goal == 'scheduled':
            self.wake.set()
        if goal == 'cancel':
            self.cancel_pending.set()
            assert self.settle.wait(12)
        if goal == 'interrupt':
            self.held.set()
            self.release.wait(15)
        if goal.startswith('REFLECT:'):
            delta, reason = {'content':r25_experience.reflect(data)}, 'stop'
        elif planning and '"goal":"checkpoint ' in goal:
            delta, reason = {'content':r27_checkpoints.reply(data)}, 'stop'
        elif planning and '"goal":"tools ' in goal:
            delta, reason = r26_tools.reply(data,goal)
        elif planning:
            delta, reason = {'content':r24_plans.reply(data)}, 'stop'
        elif specialist:
            delta, reason = r23_specialists.specialist_reply(data)
        elif len(msgs) == 1:
            proposal = {'index':0,'id':'p1','type':'function',
                        'function':{'name':'memory','arguments':json.dumps({'query':'Atlas'})}}
            delta, reason = {'tool_calls':[proposal]}, 'tool_calls'
        else:
            assert len(msgs)==3 and msgs[-1]['role']=='tool'
            if goal=='manual':
                assert msgs[-1]['content']=='public excerpt'
            else:
                assert 'Atlas' in msgs[-1]['content']
            delta, reason = {'content':goal+' [1]'}, 'stop'
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream');self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
                      {'choices':[], 'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise(state, peer, specialists=False, plans=False, tools=False):
    origin='http://127.0.0.1:18174' if specialists else 'http://127.0.0.1:18172'
    command=['/usr/bin/python3','-I','web/server.py','--state',str(state),'--binary','target/debug/jarvis','--origin',origin]
    sp.run(command+['init'],check=True)
    client=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    login=secrets.token_urlsafe(24)
    app=None

    def request(op, data, denied=False):
        req=urllib.request.Request(origin+'/api',json.dumps(dict(op=op,data=data)).encode(),
            {'Content-Type':'application/json','Origin':origin,'X-Panel':'1'})
        try:
            with client.open(req,timeout=10) as response:
                assert not denied,op
                return json.load(response)['ok']
        except urllib.error.HTTPError as error:
            code=json.load(error)['error']
            assert denied,(op,error.code,code)
            return code

    def ok(op, **data):
        return request(op,data)

    def restart(first=False, abrupt=False):
        nonlocal app
        if app:
            app.kill() if abrupt else app.terminate()
            app.wait(timeout=10)
        app=sp.Popen(command+['serve'])
        for _ in range(120):
            try:
                with client.open(origin+'/session',timeout=1) as r:
                    assert not json.load(r)['active']
                    break
            except OSError:
                time.sleep(.05)
        assert request('jobs.list',{},True)=='login_required'
        if first:
            ok('setup',password=login,invite=(state/'invite').read_text().strip())
        else:
            ok('login',password=login)

    def wait(job, status):
        end=time.monotonic()+14
        while time.monotonic()<end:
            row=ok('jobs.open',id=job['id'])
            if row['status']==status:
                return row
            assert row['status'] in ('queued','running'),(status,row['status'],row.get('error'))
            time.sleep(.08)
        raise AssertionError((status,row['status']))

    def ref(row):
        return dict(id=row['id'],revision=row['revision'])

    try:
        restart(first=True)
        assert ok('jobs.list')==[] and ok('jobs.badge')==0
        url=f'http://127.0.0.1:{peer.server_port}/v1'
        config=dict(kind='local',base_url=url,models=dict.fromkeys(('t1','t2','t3'),'lab'),
                    limit=100000,max_output=512,allow_public=True)
        ok('save_provider',**config)
        ok('ctl.budget',kind='tool',expected=0,limit=15,offline=True)
        ok('ctl.register',host='web')
        ok('ctl.note.add',host='web',text='Atlas: 782 public note',public=True)
        task={'class':'public','goal':'manual','tier':'t2','max_output':256,'steps':2,
              'selected':[dict(builtin='memory',host='web')],'grants':[],
              'destination':dict(kind='local',base_url=url,model='lab')}
        add=dict(task=task,background=True,at=0,count=1,interval=0,after=[])
        auto=dict(task,grants=[dict(index=0,arguments={'query':'Atlas'})])
        for invalid in [dict(background=False),dict(count=True),dict(interval=20,count=2),dict(count=13,interval=60),
                        dict(after=['missing']),dict(at=-1),dict(ticket='untrusted'),dict(task=task|{'class':'private'}),
                        dict(task=dict(task,destination=dict(task['destination'],kind='openai'))),
                        dict(task=dict(task,selected=[dict(builtin='start')]))]:
            request('jobs.add',add|invalid,True)
        assert not ok('jobs.list') and not Model.seen
        if tools:
            return r26_tools.exercise(ok,request,wait,ref,restart,task)
        if plans:
            return r24_plans.exercise(ok,request,wait,ref,restart,config)
        if specialists:
            return r23_specialists.exercise(ok,request,wait,ref,restart,config,Model.seen)
        first,=ok('jobs.add',**add)
        review=wait(first,'review')
        request('jobs.evidence',ref(review),True)
        assert review['unread'] and 'ticket' not in review and len(Model.seen)==1
        following,=ok('jobs.add',**(add|dict(task=dict(auto,goal='following'),after=[first['id']])))
        later=int(time.time())+5
        scheduled, repeated=ok('jobs.add',**(add|dict(task=dict(auto,goal='scheduled'),at=later,count=2,interval=60)))
        assert repeated['at']==later+60
        ok('jobs.cancel',**ref(repeated))
        blocked,=ok('jobs.add',**(add|dict(after=[repeated['id']])))
        assert wait(blocked,'blocked')['error']=='dependency_failed'
        ok('logout')
        assert Model.wake.wait(12) and Model.seen[-1][2]>=later
        ok('login',password=login)
        assert wait(scheduled,'done')['answer']=='scheduled [1]'
        assert ok('jobs.open',id=following['id'])['status']=='queued'
        restart(abrupt=True)
        current=wait(first,'review')
        assert current['events']==review['events'] and ok('jobs.badge')>=3
        assert request('jobs.approve',ref(first),True)=='stale_review'
        ok('jobs.approve',**ref(current))
        result=wait(first,'share')
        assert '782' in result['events'][0]['result']
        assert request('jobs.approve',ref(current),True)=='stale_review'
        restart()
        assert wait(first,'share')['events']==result['events']
        share=ref(result)|{'text':'public excerpt','class':'public'}
        request('jobs.share',share|{'class':'private'},True)
        ok('jobs.share',**share)
        done=wait(first,'done')
        summary=ok('jobs.evidence',**ref(done))['summary']
        assert 'memory' in summary and not any(s in summary for s in ('782','Atlas','public excerpt','manual [1]'))
        assert done['answer']=='manual [1]' and done['tokens']==46
        assert wait(following,'done')['answer']=='following [1]'
        assert [goal for goal,n,_ in Model.seen if n==1]==['manual','scheduled','following']
        assert ok('ctl.summary')['usage']['tool']['used']==3
        assert request('jobs.delete',ref(done),True)=='job_referenced'
        ok('jobs.ack',**ref(done));restart()
        assert not wait(first,'done')['unread']
        changed,=ok('jobs.add',**(add|dict(at=int(time.time())+3)))
        ok('save_provider',**dict(config,models=dict.fromkeys(('t1','t2','t3'),'other')))
        assert wait(changed,'failed')['error']=='provider_changed'
        assert len(Model.seen)==6
        ok('save_provider',**config)
        stopping,=ok('jobs.add',**(add|dict(task=dict(auto,goal='cancel'))))
        assert Model.cancel_pending.wait(10)
        ok('jobs.cancel',**ref(wait(stopping,'running')))
        Model.settle.set()
        assert wait(stopping,'cancelled')['tokens']==23
        assert ok('ctl.summary')['usage']['tool']['used']==3
        held,=ok('jobs.add',**(add|dict(task=dict(auto,goal='interrupt'))))
        assert Model.held.wait(10)
        restart(abrupt=True);Model.release.set()
        assert wait(held,'failed')['error']=='agent_interrupted'
        assert len([x for x in Model.seen if x[0]=='interrupt'])==1
        assert ok('session.list',query='Atlas')==[]
        ok('jobs.delete',**ref(wait(following,'done')))
        ok('jobs.delete',**ref(done))
        assert request('jobs.open',dict(id=first['id']),True)=='stale_review'
        # Rejection cannot grant execution.
        reject,=ok('jobs.add',**add)
        stop=wait(reject,'review')
        ok('jobs.reject',**ref(stop))
        assert wait(reject,'cancelled')['unread']
        assert ok('ctl.summary')['usage']['tool']['used']==3
        print('R22: delayed wake after logout, repeat, dependency, restart in review/share, exact billing and no inference replay OK')
    finally:
        Model.release.set()
        if app and app.poll() is None:
            app.terminate();app.wait(timeout=10)


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as d,http.server.ThreadingHTTPServer(('127.0.0.1',0),Model) as peer:
    threading.Thread(target=peer.serve_forever,daemon=True).start()
    try:
        exercise(Path(d),peer)
        Model.seen.clear()
        with tempfile.TemporaryDirectory() as second:
            exercise(Path(second),peer,specialists=True)
        Model.seen.clear()
        with tempfile.TemporaryDirectory() as third:
            exercise(Path(third),peer,plans=True)
        Model.seen.clear()
        with tempfile.TemporaryDirectory() as fourth:
            exercise(Path(fourth),peer,tools=True)
    finally:
        peer.shutdown()
