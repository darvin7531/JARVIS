"""Authenticated Chromium, real Core and a disposable TLS MCP peer from r17_panel."""
from panel_nav import settings
import http.server
import json
import secrets
import threading
import time


class Model(http.server.BaseHTTPRequestHandler):
    seen=[]
    held=threading.Event()
    release=threading.Event()

    def do_POST(self):
        data=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(data)
        assert 'internal-only-sentinel' not in str(data) and 'SECRET' not in str(data)
        assert len(data['tools'])==1 and data['tools'][0]['function']['name']=='m0_peer_echo'
        messages=data['messages']
        goal=messages[0]['content']
        assert messages[0]['role']=='user'
        results=[]
        for n in range(1,len(messages),2):
            a,r=messages[n:n+2]
            assert a['role']=='assistant' and r['role']=='tool'
            assert a['tool_calls'][0]['id']==r['tool_call_id']
            results.append(r['content'])
        answer=None
        if 'held-case' in goal:
            self.held.set();self.release.wait(10);arg='runs'
        elif 'private-case' in goal:
            arg='private'
            if results:
                assert results==['public excerpt']
                answer='Принято [1]'
        elif 'lost-case' in goal:
            arg='drop'
        elif 'correction-case' in goal:
            if not results:
                arg='bad-log'
            elif len(results)==1:
                assert results==['Tool reported an error. Choose a different request.']
                arg='runs'
            else:
                assert results[1]=='CI run 72 failed'
                answer='Сбой [2]' if 'INVALID_CITATIONS' in goal else 'Сбой [1]'
        elif 'repeat-case' in goal:
            arg='runs'
        elif not results:
            arg='runs'
        elif 'citation-case' in goal:
            answer='Не подтверждено [99]'
        elif 'repair-case' in goal:
            answer='Исправленный ответ [1]' if 'INVALID_CITATIONS' in goal else 'Ошибка ссылки [5]'
        elif len(results)==1:
            assert results==['CI run 72 failed']
            arg='log:72'
        else:
            assert results==['CI run 72 failed','compile: error E0425 on line 8']
            answer='Сборка 72 [1] упала с ошибкой E0425 в строке 8 [2].'
        if answer:
            delta,reason={'content':answer},'stop'
        else:
            tool={'index':0,'id':'peer_action','type':'function',
                  'function':{'name':'m0_peer_echo','arguments':json.dumps({'text':arg})}}
            delta,reason={'tool_calls':[tool]},'tool_calls'
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream');self.end_headers()
        for event in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
                      {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise_agent(page,post,ok,calls):
    with http.server.ThreadingHTTPServer(('127.0.0.1',0),Model) as peer:
        threading.Thread(target=peer.serve_forever,daemon=True).start()
        assert ok('agent.status') is None
        cfg=ok('provider')
        url=f'http://127.0.0.1:{peer.server_port}/v1'
        ok('save_provider',kind='local',base_url=url,models=cfg['models'],limit=cfg['limit'],
           max_output=1024,allow_public=True)
        ok('ctl.budget',kind='tool',expected=3,limit=15,offline=True)
        server=ok('ext.list')['servers'][0]
        dest=dict(kind='local',base_url=url,model=cfg['models']['t2'])
        selected=[dict(name='peer',tool='echo',revision=server['revision'])]
        grants=[dict(index=0,arguments={'text':v}) for v in ('runs','log:72')]
        task=dict(goal='Find build failure',tier='t2',destination=dest,max_output=512,
                  steps=4,selected=selected,grants=grants)
        assert post('agent.start',**task).status>=400
        task['class']='public'
        for bad in [dict(destination=dict(dest,model='else')),dict(steps=9),dict(steps=True),
                    dict(selected=[{'builtin':'start'}]),dict(observations=[]),
                    dict(grants=[dict(index=2,arguments={})]),dict(grants=[dict(index=0,arguments='*')])]:
            assert post('agent.start',**dict(task,**bad)).status>=400
        assert not Model.seen and ok('agent.status') is None
        initial=len(calls)
        def wait(state):
            deadline=time.monotonic()+12
            while time.monotonic()<deadline:
                current=ok('agent.status')
                if current['status']!='running':
                    assert current['status']==state,(state,current['status'],current.get('error'))
                    return current
                time.sleep(.08)
            raise AssertionError('agent did not stop')
        def clear(group):
            assert ok('agent.clear',id=group['id']) and ok('agent.status') is None
        def form(title):
            page.click('#session-new')
            page.fill('#draft','/agent '+title);page.click('#send')
            assert page.input_value('#agent-goal')==title
            page.get_by_label('peer / echo',exact=False).check()
        form('Найди последний сбой CI и установи причину')
        page.locator('.agent-auto:visible').fill(json.dumps([g['arguments'] for g in grants]))
        page.check('#agent-consent');page.click('#agent-run')
        page.wait_for_selector('#agent-answer')
        assert 'E0425' in page.inner_text('#agent-answer')
        group=wait('done')
        assert len(Model.seen)==3 and group['tokens']==69 and len(calls)==initial+2
        assert [x['arguments'] for x in calls[initial:]]==[g['arguments'] for g in grants]
        page.screenshot(path='target/r19-answer.png',full_page=True)
        page.click('#agent-clear');page.wait_for_selector('#agent-goal')
        form('private-case')
        page.check('#agent-consent');page.click('#agent-run');page.wait_for_selector('#agent-approve')
        g=wait('review');approval=dict(id=g['id'],ticket=g['ticket'])
        assert len(calls)==initial+2 and len(Model.seen)==4
        assert post('ext.execute',ticket=g['ticket']).status>=400
        assert post('agent.approve',**approval,arguments={}).status>=400
        page.click('#agent-approve');page.wait_for_selector('#agent-share')
        assert len(calls)==initial+3 and len(Model.seen)==4
        assert post('agent.approve',**approval).status>=400
        g=wait('share');share=dict(id=g['id'],ticket=g['ticket'],text='public excerpt')
        assert post('agent.share',**share).status>=400
        assert 'internal-only-sentinel' in page.input_value('#agent-result')
        page.fill('#agent-result',share['text'])
        page.set_viewport_size({'width':390,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r19-share.png',full_page=True)
        page.check('#agent-public');page.click('#agent-share');page.wait_for_selector('#agent-answer')
        assert post('agent.share',**share,**{'class':'public'}).status>=400
        assert len(Model.seen)==5 and len(calls)==initial+3
        page.set_viewport_size({'width':1400,'height':930})
        settings(page,'extensions');page.wait_for_selector('#ext-url')
        clear(wait('done'))
        for name,steps,error in [('repeat-case',4,'repeated_call'),('citation-case',4,'missing_evidence'),
                                 ('limit-case',1,'step_limit')]:
            count=len(calls)
            ok('agent.start',**dict(task,goal=name,steps=steps))
            g=wait('failed');assert g['error']==error and not g['answer'] and len(calls)==count+1
            clear(g)
        count=len(Model.seen)
        ok('agent.start',**dict(task,goal='repair-case'))
        g=wait('done');assert g['answer']=='Исправленный ответ [1]'
        assert len(Model.seen)==count+3 and len(calls)==initial+7
        clear(g)
        ok('agent.start',**dict(task,goal='lost-case',grants=[dict(index=0,arguments={'text':'drop'})]))
        g=wait('failed');assert g['error']=='uncertain_result' and len(calls)==initial+8
        clear(g)
        ok('agent.start',**dict(task,goal='private-case'))
        g=wait('review');assert not g['events'][-1]['auto']
        ok('agent.reject',id=g['id'],ticket=g['ticket'])
        assert len(calls)==initial+8
        clear(ok('agent.status'))
        g=ok('agent.start',**dict(task,goal='held-case'))
        assert Model.held.wait(8)
        assert post('agent.start',**task).status>=400
        ok('agent.cancel',id=g['id']);Model.release.set()
        clear(wait('cancelled'));assert len(calls)==initial+8
        count=len(Model.seen)
        repair=[dict(index=0,arguments={'text':'bad-log'}), grants[0]]
        ok('agent.start',**dict(task,goal='correction-case',grants=repair))
        g=wait('done')
        assert g['answer']=='Сбой [2]' and g['events'][0]['error']=='tool_reported_error'
        assert len(Model.seen)==count+4 and len(calls)==initial+10
        clear(g)
        # A local permission must never authorize the same call on a cloud turn.
        count=len(Model.seen)
        ok('save_provider',kind='openai',base_url='https://cloud.example.org/v1',key=secrets.token_urlsafe(24),
           models=cfg['models'],limit=cfg['limit'],max_output=1024,allow_public=True)
        cloud=dict(dest,kind='openai',base_url='https://cloud.example.org/v1')
        refused=post('agent.start',**dict(task,destination=cloud))
        assert refused.status>=400 and refused.json()['error']=='invalid_grant'
        chat={'class':'public','text':'public request','destination':cloud,'tier':task['tier'],
              'selected':[dict(builtin='tasks')],'session':dict(id=None,revision=0,context=False)}
        for patch in [{'class':'private'},dict(grants=[]),dict(history=[]),dict(observations=[]),
                      dict(session=None),dict(session=dict(chat['session'],context=True)),dict(destination=dest),
                      dict(selected=[dict(builtin='start')]),dict(selected=[dict(builtin='memory',host='other')])]:
            assert post('agent.chat',**(chat|patch)).status>=400
        assert ok('agent.status') is None and len(Model.seen)==count and len(calls)==initial+10
        peer.shutdown()
