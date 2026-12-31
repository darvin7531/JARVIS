"""Exercise the packaged gateway, production project socket and native model calls."""
import http.server
import json
import os
import secrets
import subprocess
import sys
import time



def plan_reply(body):
    messages = body['messages']
    prompt = messages[0]['content'].split('Task: ')[-1]
    mode = prompt.split(':')[0]
    context = json.loads(prompt.split('\n')[1])
    assert 'private-field' not in str(body)
    goal = context['goal']
    if mode=='PLAN':
        assert 'tools' not in body and 'project' not in context
        answer = json.dumps(dict(nodes=[dict(role='Inspect',task='Inspect files',after=[]),
                                        dict(role='Report',task='Summarize',after=[1])]))
    elif mode=='WORK' and context['role'] in ('Inspect','JARVIS'):
        tools = [t['function']['name'] for t in body['tools']]
        if goal=='Проверь chat.txt':
            assert tools==['file_read']
            if len(messages)==1:
                item = dict(index=0,id='inspect',type='function',function=dict(name='file_read',arguments=json.dumps(dict(path='chat.txt'))))
                return {'tool_calls':[item]}, 'tool_calls'
            assert messages[-1]['content']=='ready'
            return {'content':'Ready [1]'},'stop'
        if goal=='workspace' or goal.startswith('Создай файл'):
            path='review.txt' if goal=='workspace' else 'chat.txt'
            assert tools==['file_create','file_read','git_status','terminal_run']
            calls = [('file_create',dict(path=path,text='ready')),
                     ('file_read',dict(path=path)), ('git_status',{}),
                     ('terminal_run',dict(runtime='python',source='print(42)'))]
        else:
            calls = [('terminal_run',dict(runtime='python',source='raise SystemExit(7)'))]
        results = [m['content'] for m in messages if m['role']=='tool']
        if len(results)<len(calls):
            name,args = calls[len(results)]
            item = dict(index=0,id='inspect',type='function',function=dict(name=name,arguments=json.dumps(args)))
            return {'tool_calls':[item]}, 'tool_calls'
        assert results[:2]==['created' if goal=='workspace' else path,'ready'] and path in results[2] and results[3]=='42'
        answer = 'Ready [1] [2] [3] [4]'
    else:
        assert 'tools' not in body
        if mode=='CHECK' and context['role']=='Inspect':
            assert [x['name'] for x in context['evidence']]==['file_create','file_read','git_status','terminal_run']
            assert context['evidence'][-1]['text']=='42' and 'print(42)' not in str(body)
        answer = '{"accept":true,"feedback":""}' if mode=='CHECK' else 'Finished'
    return {'content':answer}, 'stop'


def project_plan(ok, post, task, policy):
    def save(role):
        return ref(ok('jobs.profile.save',role=role,host='',steps=4,tier='t2',instructions='Run checks',
                      capacity=1,max_output=256))
    def ref(row):
        return dict(id=row['id'],revision=row['revision'])
    def wait(job,status):
        end = time.monotonic()+14
        while time.monotonic()<end:
            row = ok('jobs.open',id=job['id'])
            if row['status']==status:
                return row
            assert row['status'] in ('queued','running'),(status,row['status'],row.get('error'))
            time.sleep(.08)
        raise AssertionError(status)
    worker, reporter = save('Inspect'),save('Report')
    def proposal(goal):
        names = ['file_create','file_read','git_status','terminal_run'] if goal=='workspace' else ['terminal_run']
        tools = [dict(project=policy['revision'],tool=name) for name in names]
        grants = [dict(index=1,arguments=dict(path='review.txt')),dict(index=2,arguments={})] if goal=='workspace' else []
        data = {k:task[k] for k in ('tier','class','destination','max_output')}
        return dict(data,goal=goal,profiles=[dict(worker,selected=tools,grants=grants),reporter])
    def preview(goal):
        ticket = ok('jobs.plan',**proposal(goal))['ticket']
        return {'ticket':ticket,'background':True,'class':'public','auto':goal=='workspace'}
    invalid = proposal('workspace')
    invalid['profiles'][0]['grants']=[dict(index=0,arguments=dict(path='review.txt',text='ready'))]
    assert post('jobs.plan',**invalid).json()['error']=='invalid_grant'
    stale = preview('workspace')
    policy = ok('ext.policy',revision=policy['revision'],allow=policy['allow'],repo='',node='')
    assert post('jobs.launch',**stale).json()['error']=='stale_review'
    start = ok('ctl.summary')['usage']['tool']['used']
    first,_,last = ok('jobs.launch',**preview('workspace'))
    for name,excerpt in [('file_create','created'),('terminal_run','42')]:
        review = wait(first,'review')
        assert review['events'][-1]['name']==name
        ok('jobs.approve',**ref(review))
        share = wait(first,'share')
        if name=='terminal_run':
            assert json.loads(share['events'][-1]['result'])['exit']==0
        ok('jobs.share',**ref(share),**{'class':'public','text':excerpt})
    wait(last,'done')
    assert [event['auto'] for event in wait(first,'done')['events']]==[False,True,True,False]
    first,_,last = ok('jobs.launch',**preview('nonzero'),checkpoint=dict(before=0,replan=True))
    ok('jobs.approve',**ref(wait(first,'review')))
    failed = wait(first,'failed')
    assert failed['error']=='terminal_failed' and json.loads(failed['events'][-1]['result'])['exit']==7
    wait(last,'blocked')
    denied = post('jobs.resume',**ref(failed),**{'class':'public','note':'retry','at':0,'background':True})
    assert denied.json()['error']=='stale_review'
    assert ok('ctl.summary')['usage']['tool']['used']==start+5
    print('R26: project worker created and read file, checked Git, verified interpreter exit and blocked bad run')
    intent = 'Создай файл chat.txt, прочитай и проверь результат.'
    message = {'tier':'t2','text':intent,'class':'public','assistant':True,'destination':task['destination'],
               'session':dict(id=None,revision=0,context=False)}
    def start_chat():
        response=post('chat',**message)
        assert response.ok,response.status
        preview=json.loads(response.text().splitlines()[-1])['ok']['proposal']
        assert preview['tools']==['Проект / '+n for n in ('file_create','file_read','git_status','terminal_run')]
        return {'ticket':preview['ticket'],'background':True,'class':'public','urls':[]}
    stale = start_chat()
    policy = ok('ext.policy',revision=policy['revision'],allow=policy['allow'],repo='',node='')
    assert post('jobs.start',**stale).json()['error']=='stale_review'
    launched=ok('jobs.start',**start_chat())
    first,last=[dict(id=k) for k in launched['ids']]
    for name,value in [('file_create','chat.txt'),('file_read','ready'),('git_status','chat.txt'),('terminal_run','42')]:
        review=wait(first,'review')
        assert review['events'][-1]['name']==name and not review['grants']
        ok('jobs.approve',**ref(review))
        share=wait(first,'share')
        assert value in share['events'][-1]['result']
        ok('jobs.share',**ref(share),**{'class':'public','text':value})
    wait(last,'done')
    chat=ok('session.open',id=launched['session']['id'])
    # The peer deliberately omitted every citation at JOIN. Deliver the verified report instead.
    assert chat['turns'][0]['reply']=='JARVIS: Ready [1] [2] [3] [4]' and 'private-field' not in str(chat),chat
    assert ok('ctl.summary')['usage']['tool']['used']==start+9
    print('R29: chat to isolated create, read, status, terminal receipt and delivered answer OK')
    info=ok('autonomy.get')
    rights=dict(mode='independent',revision=info['revision'],current=info['current'],reads=['file_read'],
                specialists=False,limit=1,replan=False)
    for name in ('file_create','terminal_run','git_commit','ssh_read','github_runs','git_log'):
        assert not post('autonomy.save',**dict(rights,reads=[name])).ok
    ok('autonomy.save',**rights)
    def ask(goal):
        res=post('chat',**dict(message,text=goal,autonomous=True))
        assert res.ok,res.status
        return json.loads(res.text().splitlines()[-1])['ok']
    assert 'proposal' in ask(intent)
    read=ask('Проверь chat.txt')['started']
    wait(dict(id=read['ids'][-1]),'done')
    event,=wait(dict(id=read['ids'][0]),'done')['events']
    assert event['auto'] and event['shared']=='ready'
    policy=ok('ext.policy',revision=policy['revision'],allow=policy['allow'],repo='',node='')
    assert ok('autonomy.get')['stale'] and 'proposal' in ask('Проверь chat.txt')
    assert ok('ctl.summary')['usage']['tool']['used']==start+10
    print('R32: only approved project reads run automatically, policy change requires fresh consent')
    return policy


def peer():
    class Model(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            messages = body['messages']
            if messages[0]['content'].startswith(('Создай файл','Проверь chat.txt')):
                assert body['tools'][-1]['function']['name']=='delegate'
                args=dict(plan='Создать файл и проверить',tools=['file_create','file_read','git_status','terminal_run'])
                if messages[0]['content']=='Проверь chat.txt':
                    args=dict(plan='Проверить содержимое',tools=['file_read'])
                proposal=dict(index=0,id='chat',type='function',function=dict(name='delegate',arguments=json.dumps(args)))
                return self.respond({'tool_calls':[proposal]},'tool_calls')
            if messages[0]['content'].split('Task: ')[-1].startswith(('PLAN:', 'WORK:', 'CHECK:', 'JOIN:')):
                delta, reason = plan_reply(body)
                return self.respond(delta,reason)
            name, = [tool['function']['name'] for tool in body['tools']]
            assert name in ('file_read','file_search','terminal_run')
            search = name == 'file_search'
            assert 'private-field' not in str(body) and 'lab-node' not in str(body)
            if len(messages) == 1:
                args = {'query':'never-present'} if search else {'path':'manual.txt'}
                if name=='terminal_run':
                    args={'runtime':'python','source':'import time; time.sleep(20)'}
                proposal = {'index':0,'id':'file1','type':'function',
                    'function':{'name':name,'arguments':json.dumps(args)}}
                delta, reason = {'tool_calls':[proposal]}, 'tool_calls'
            else:
                assert messages[-1]['role']=='tool'
                assert messages[-1]['content']==('Совпадений нет.' if search else 'Atlas')
                delta, reason = {'content':'Нет совпадений [1]' if search else 'Проект Atlas [1]'}, 'stop'
            self.respond(delta,reason)

        def respond(self,delta,reason):
            self.send_response(200)
            self.send_header('Content-Type','text/event-stream')
            self.end_headers()
            for event in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                          {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
                          {'choices':[], 'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
                self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
            self.wfile.write(b'data: [DONE]\n\n')
    http.server.HTTPServer(('127.0.0.1',18124), Model).serve_forever()


def browser():
    from panel_nav import settings
    from playwright.sync_api import sync_playwright, expect
    origin = 'http://127.0.0.1:8787'
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel='chrome',headless=True)
        page = browser.new_page(viewport={'width':1360,'height':968})
        page.set_default_timeout(12000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.on('dialog',lambda dialog: dialog.accept())
        page.goto(origin)
        def post(op, **data):
            return page.request.post(origin+'/api',data=dict(op=op,data=data),
                                     headers={'Origin':origin,'X-Panel':'1'})
        def ok(op, **data):
            resp=post(op,**data)
            assert resp.status==200,(op,resp.status,resp.json().get('error'))
            return resp.json()['ok']
        assert post('ext.project').status==401
        invite = subprocess.check_output(['docker','exec',sys.argv[1],'cat','/data/private/invite'],text=True)
        login=secrets.token_urlsafe(24)
        page.fill('#invite',invite.strip());page.fill('#password',login);page.click('#enter')
        settings(page,'models');page.wait_for_selector('#kind')
        initial = ok('ext.project')
        assert initial['available'] and not initial['allow'] and ok('ext.list')['project']==[]
        assert post('panel.node',id='lab-node',capability='heartbeat').status==400
        assert post('ext.propose',project=initial['revision'],tool='file_read',arguments={'path':'manual.txt'}).status>=400
        for extra in [dict(allow=['*']),dict(allow=['ssh_read']),dict(repo='user/..'),dict(node='host;ls'),
                      dict(allow=['file_read'],path='/data'),dict(revision='other')]:
            policy_data=dict(revision=initial['revision'],allow=[],repo='',node='')
            assert post('ext.policy',**(policy_data|extra)).status>=400
        ok('ctl.budget',kind='tool',expected=0,limit=16,offline=True)
        settings(page,'project')
        for tool in ['file_read','file_create','file_search','git_status','terminal_run']:
            page.check('#allow-'+tool)
        page.click('#project-save')
        page.wait_for_selector('#project-tool')
        policy=ok('ext.project')
        assert len(policy['allow'])==5
        item=dict(project=policy['revision'],tool='file_create')
        args=dict(path='manual.txt',text='Atlas\nprivate-field')
        assert post('ext.propose',**item,arguments=dict(args,extra='x')).status>=400
        assert post('ext.catalog',items=[dict(item,tool='file_edit')]).status>=400
        assert post('ext.catalog',items=[dict(item,builtin='tasks')]).status>=400
        proposal=ok('ext.propose',**item,arguments=args)
        assert post('ext.execute',ticket=proposal['ticket'],arguments=args).status>=400
        policy=ok('ext.policy',revision=item['project'],allow=policy['allow'],repo='',node='')
        assert post('ext.execute',ticket=proposal['ticket']).status>=400
        assert ok('ctl.summary')['usage']['tool']['used']==0
        settings(page,'project')
        page.select_option('#project-tool','file_create')
        page.fill('#arg-path',args['path']);page.fill('#arg-text',args['text'])
        page.click('#project-review');page.wait_for_selector('#approve-call')
        page.screenshot(path='target/r21-review.png',full_page=True)
        page.click('#approve-call');page.get_by_text('Результат · только в браузере').wait_for()
        assert ok('ctl.summary')['usage']['tool']['used']==1
        item=dict(project=policy['revision'],tool='file_read')
        review=ok('ext.propose',**item,arguments={'path':args['path']})
        assert 'private-field' in ok('ext.execute',ticket=review['ticket'])
        assert post('ext.execute',ticket=review['ticket']).status>=400
        url='http://127.0.0.1:18124/v1'
        ok('save_provider',kind='local',base_url=url,models=dict.fromkeys(('t1','t2','t3'),'lab'),
           limit=100000,max_output=512,allow_public=True)
        task={'class':'public','tier':'t2','max_output':512,'goal':'read','steps':2,
              'destination':dict(kind='local',base_url=url,model='lab')}
        for tool in ['file_create','terminal_run']:
            assert post('agent.start',**task,selected=[dict(item,tool=tool)],
                        grants=[dict(index=0,arguments=args)]).json()['error']=='invalid_grant'
        settings(page,'agent');page.fill('#agent-goal','Как называется проект в manual.txt?')
        page.get_by_label('Проект / file_read',exact=False).check()
        expect(page.locator('#agent-consent')).to_be_enabled()
        page.check('#agent-consent');page.click('#agent-run');page.click('#agent-approve')
        page.wait_for_selector('#agent-share')
        assert 'private-field' in page.input_value('#agent-result')
        page.fill('#agent-result','Atlas');page.check('#agent-public');page.click('#agent-share')
        expect(page.locator('#agent-answer')).to_have_text('Проект Atlas [1]')
        page.click('#agent-clear');page.wait_for_selector('#agent-goal')
        assert ok('ctl.summary')['usage']['tool']['used']==3
        page.fill('#agent-goal','Найди never-present')
        page.get_by_label('Проект / file_search',exact=False).check()
        page.locator('.agent-auto:visible').fill('[{"query":"never-present"}]')
        expect(page.locator('#agent-consent')).to_be_enabled()
        page.check('#agent-consent');page.click('#agent-run')
        expect(page.locator('#agent-answer')).to_have_text('Нет совпадений [1]')
        assert ok('agent.status')['events'][0]['auto']
        assert ok('ctl.summary')['usage']['tool']['used']==4
        assert ok('session.list',query='private-field')==[]
        settings(page,'project');page.select_option('#project-tool','terminal_run')
        page.fill('#arg-source','print(42)');page.click('#project-review');page.click('#approve-call')
        page.get_by_text('Результат · только в браузере').wait_for()
        assert '42' in page.inner_text('#project-result')
        page.set_viewport_size({'width':390,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r21-terminal.png',full_page=True)
        assert not errors,errors
        # The remaining checks are API-only; stop periodic settings reads racing the gateway lock.
        page.goto('about:blank')
        policy = project_plan(ok,post,task,policy)
        item = dict(item,project=policy['revision'])
        # Kill only the disposable gateway after the isolated interpreter actually starts.
        queued,=ok('jobs.add',task=dict(task,selected=[dict(item,tool='terminal_run')],grants=[]),
                   background=True,after=[],count=1,interval=0,at=0)
        until=time.monotonic()+12
        while time.monotonic()<until:
            saved=ok('jobs.open',id=queued['id'])
            if saved['status']=='review':
                break
            time.sleep(.08)
        assert saved['status']=='review',saved.get('error')
        ok('jobs.approve',id=queued['id'],revision=saved['revision'])
        until=time.monotonic()+5
        while time.monotonic()<until:
            processes=subprocess.check_output(['docker','top',sys.argv[2],'-eo','pid,args'],text=True)
            if '/usr/bin/python3 -ISBu -' in processes:
                break
            time.sleep(.05)
        else:
            raise AssertionError('no approved interpreter launched')
        subprocess.run(['docker','restart','--signal','SIGKILL',sys.argv[1]],check=True,stdout=subprocess.DEVNULL)
        for _ in range(80):
            if subprocess.run(['curl','-fs','-o','/dev/null',origin+'/session']).returncode==0:
                break
            time.sleep(.1)
        ok('login',password=login)
        recovered=ok('jobs.open',id=queued['id'])
        assert recovered['status']=='failed' and recovered['error']=='uncertain_result'
        assert post('jobs.approve',id=queued['id'],revision=saved['revision']).status>=400
        assert ok('ctl.summary')['usage']['tool']['used']==16
        print('R22: gateway killed while real interpreter ran; no second dispatch or charge')
        browser.close()


if __name__ == '__main__':
    if len(sys.argv)==1:
        peer()
    else:
        assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
        browser()
