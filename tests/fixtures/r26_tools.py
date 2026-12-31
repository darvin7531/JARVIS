"""Per-role capabilities, durable approval, checked evidence and graph cancellation."""
import json
import threading


held = threading.Event()
release = threading.Event()
seen = []


def reply(data, prompt):
    messages = data['messages']
    mode = prompt.split(':',1)[0]
    body = json.loads(prompt.split('\n')[1])
    goal = body['goal']
    seen.append((mode,body['role'] if 'role' in body else None))
    assert '782' not in str(data) or goal in ('tools auto','tools bad revision','tools recover')
    if mode=='WORK' and body['role']=='Lookup':
        assert [x['function']['name'] for x in data['tools']]==['memory']
        assert body['task']=='Find the name' and body['instructions']=='Use the lookup.'
        if goal=='tools hold':
            held.set()
            assert release.wait(12)
        if len(messages)==1:
            proposal = {'index':0,'id':'p1','type':'function',
                        'function':{'name':'memory','arguments':json.dumps({'query':'Atlas'})}}
            return {'tool_calls':[proposal]}, 'tool_calls'
        assert len(messages)==3 and messages[-1]['role']=='tool'
        assert '782' in messages[-1]['content'] if goal!='tools manual' else messages[-1]['content']=='editor excerpt'
        answer = 'Atlas [1]'
    else:
        assert 'tools' not in data and len(messages)==1
        if mode=='PLAN':
            assert body==dict(goal=goal,roles=['Format','Lookup'])
            answer = json.dumps(dict(nodes=[dict(role='Lookup',task='Find the name',after=[]),
                                            dict(role='Format',task='Publish it',after=[1])]))
        elif body['role']=='Lookup':
            evidence, = body['evidence']
            assert evidence['name']=='memory' and evidence['index']==1
            assert '782' in evidence['text'] if goal!='tools manual' else evidence['text']=='editor excerpt'
            assert 'query' not in str(body)
            if mode=='REPLAN':
                assert goal=='tools recover' and 'instructions' not in body
                answer = json.dumps(dict(approach='Use only the cited name'))
            elif mode=='REVISE':
                answer = 'updated [99]' if goal=='tools bad revision' else 'updated [1]'
                if goal=='tools recover' and not body.get('approach'):
                    answer = 'incomplete [1]'
            else:
                assert mode=='CHECK'
                answer = json.dumps(dict(accept=body['answer']=='updated [1]',feedback='use updated format'))
        else:
            assert '782' not in str(body) and 'editor excerpt' not in str(body) and 'evidence' not in body
            assert body['inputs'][0]==dict(role='Lookup',answer='updated [1]')
            answer = '{"accept":true,"feedback":""}' if mode=='CHECK' else 'published'
    return {'content':answer}, 'stop'


def exercise(ok, request, wait, ref, restart, task):
    def profile(role,host):
        return ref(ok('jobs.profile.save',role=role,host=host,tier='t2',steps=2,capacity=1,
                      instructions='Use the lookup.',max_output=256))
    plain = profile('Format','')
    lookup = profile('Lookup','web')
    memory = dict(builtin='memory',host='web')
    auto = [dict(index=0,arguments={'query':'Atlas'})]
    base = {key:task[key] for key in ('class','destination','tier','max_output')}
    def run(goal, grants):
        plan = ok('jobs.plan',**base,goal='tools '+goal,profiles=[plain,dict(lookup,selected=[memory],grants=grants)])
        assert plan['access']==[dict(selected=[memory],grants=grants,steps=2),dict(selected=[],grants=[],steps=0)]
        launch = {'class':'public','background':True,'ticket':plan['ticket']}
        if goal=='recover':
            launch['checkpoint'] = dict(before=0,replan=True)
        if grants:
            assert request('jobs.launch',launch,True)=='invalid_grant'
            assert request('jobs.launch',dict(launch,auto=1),True)=='invalid_grant'
            launch['auto'] = True
        request('jobs.launch',dict(launch,grants=auto),True)
        return ok('jobs.launch',**launch)
    for invalid in [dict(selected=[dict(memory,host='other')]),dict(selected=[memory,memory]),
                    dict(selected=[dict(builtin='start')]),dict(selected=[dict(name='test',revision='x',tool='read')]),
                    dict(selected=[dict(project='x',tool='ssh_read')]),dict(grants=auto),
                    dict(selected=[memory],grants=[dict(index=0,arguments=dict(query='*'))])]:
        request('jobs.plan',dict(base,goal='tools invalid',profiles=[plain,lookup|invalid]),True)
    assert not seen
    first,second,final = run('manual',[])
    review = wait(first,'review')
    assert not ok('ctl.summary')['usage']['tool']['used']
    restart()
    ok('jobs.approve',**ref(review))
    shared = wait(first,'share')
    restart()
    request('jobs.approve',ref(review),True)
    assert '782' in shared['events'][0]['result']
    ok('jobs.share',**ref(shared),**{'class':'public','text':'editor excerpt'})
    assert wait(final,'done')['answer']=='Lookup: updated [1]\n\nFormat: published'
    assert wait(first,'done')['tokens']==115 and not wait(second,'done')['selected']
    assert ok('ctl.summary')['usage']['inference']['used']==23*len(seen)
    first,second,final = run('auto',auto)
    wait(final,'done')
    assert wait(first,'done')['events'][0]['auto']
    first,second,final = run('bad revision',auto)
    assert wait(first,'failed')['error']=='missing_evidence'
    wait(final,'blocked')
    first,second,final = run('stop',[])
    review = wait(first,'review')
    ok('jobs.stop_plan',**ref(final))
    for row in (first,second,final):
        wait(row,'cancelled')
    request('jobs.approve',ref(review),True)
    first,second,final = run('hold',auto)
    assert held.wait(8)
    ok('jobs.stop_plan',**ref(final))
    release.set()
    for row in (first,second,final):
        wait(row,'cancelled')
    assert ok('ctl.summary')['usage']['tool']['used']==3
    assert ok('ctl.summary')['usage']['inference']['used']==23*len(seen)
    before = len(seen)
    first,second,final = run('recover',auto)
    wait(final,'done')
    assert seen[before:].count(('WORK','Lookup'))==2 and seen[before:].count(('REPLAN','Lookup'))==1
    assert len(wait(first,'done')['events'])==1 and ok('ctl.summary')['usage']['tool']['used']==4
    print('R27: replan reused cited memory without a second tool call')
    print('R26: role isolation, restart at both gates, scoped reads, evidence and cancellation OK')
