"""Disposable gateway: real batch concurrency, DAG isolation, verification and stop."""
import json
import threading

import r25_experience
import r27_checkpoints


pair = threading.Barrier(2,timeout=8)
held = threading.Event()
release = threading.Event()
log = []


def reply(data):
    assert len(data['messages'])==1 and 'tools' not in data
    prompt = data['messages'][0]['content']
    mode = prompt.split(':')[0]
    body = json.loads(prompt.split('\n')[-1])
    goal = body['goal']
    log.append((mode,body))
    role = body.get('role')
    if mode=='PLAN':
        assert {k:v for k,v in body.items() if k!='guide'}==dict(goal=goal,roles=['Author','Research','Editor'])
        assert 'private-note' not in prompt
        nodes = [dict(role=r,task='draft '+r,after=[]) for r in body['roles']]
        nodes[2]['after']=[1]
        if goal=='zero':
            nodes[1]['after']=[0]
        if goal=='cycle':
            nodes[0]['after']=[2]
        if goal=='inject':
            nodes[1]['grants']=['memory']
        if goal=='unknown':
            nodes[2]['role']='Other'
        if goal=='repeat':
            nodes[2]['role']='Author'
        return json.dumps(dict(nodes=nodes))
    if mode=='WORK':
        assert data['max_tokens']==150 and body['instructions']=='private-note '+role
        if role=='Editor':
            assert body['inputs']==[dict(role='Author',answer='corrected')]
            assert 'Research' not in prompt and 'first version' not in prompt
            return 'edited'
        assert not body['inputs']
        pair.wait()
        if goal in ('halt','crash'):
            held.set()
            release.wait(12)
        return 'first version' if role=='Author' else 'second branch'
    if mode=='REVISE':
        assert body['answer']=='first version' and role=='Author' and body['feedback']=='fix date'
        return 'corrected'
    assert 'private-note' not in prompt and data['max_tokens']==400
    if mode=='CHECK':
        accept = body['answer']!='first version' and (role!='Author' or goal!='twice')
        return json.dumps(dict(accept=accept,feedback='' if accept else 'fix date'))
    assert mode=='JOIN' and goal=='release'
    assert [i['answer'] for i in body['inputs']]==['corrected','second branch','edited']
    return 'merged answer'


def exercise(ok, request, wait, ref, restart, config):
    def save(role, **changes):
        return ok('jobs.profile.save',role=role,instructions='private-note '+role,host='web',tier='t1',
                  steps=2,capacity=2,max_output=150,**changes)
    profiles = [save(role) for role in ('Author','Research','Editor')]
    base = {'goal':'release','tier':'t2','class':'public','max_output':400,'profiles':list(map(ref,profiles)),
            'destination':dict(kind='local',base_url=config['base_url'],model='lab')}
    def draft(goal):
        return ok('jobs.plan',**dict(base,goal=goal))
    def approve(plan):
        return {'ticket':plan['ticket'],'background':True,'class':'public'}
    preview = draft('release')
    assert len(preview['nodes'])==3 and preview['tokens']==23 and not ok('jobs.list')
    assert preview['destinations']==[base['destination']]*3
    for bad in [dict(profiles=[]),dict(profiles=[ref(profiles[0])]*2),dict(destination={}),{'class':'private'}]:
        request('jobs.plan',base|bad,True)
    assert len(log)==1
    for goal in ('zero','cycle','unknown','inject','repeat'):
        assert request('jobs.plan',dict(base,goal=goal),True)=='invalid_plan'
    preview = draft('release')
    restart()
    assert request('jobs.launch',approve(preview),True)=='stale_review'
    stale = draft('release')
    base['profiles'][0] = ref(save('Author',**ref(profiles[0])))
    assert request('jobs.launch',approve(stale),True)=='stale_review'
    assert not ok('jobs.list')
    plan = draft('release')
    for bad in [dict(background=False),dict(nodes=[]),{'class':'private'}]:
        request('jobs.launch',approve(plan)|bad,True)
    before = ok('ctl.summary')['usage']['inference']['used']
    a,b,c,final = ok('jobs.launch',**approve(plan))
    assert c['after']==[a['id']] and final['after']==[x['id'] for x in (a,b,c)]
    assert wait(final,'done')['answer']=='merged answer'
    done = wait(a,'done')
    assert done['feedback']=='fix date'
    assert sum(wait(r,'done')['tokens'] for r in (a,b,c,final))==9*23
    assert ok('ctl.summary')['usage']['inference']['used']==before+9*23
    assert request('jobs.launch',approve(plan),True)=='stale_review'
    r27_checkpoints.exercise(ok,request,wait,ref,restart,base)
    a,b,c,final = ok('jobs.launch',**approve(draft('twice')))
    assert wait(a,'failed')['error']=='revision_failed'
    wait(b,'done');wait(c,'blocked');wait(final,'blocked')
    r25_experience.exercise(ok,request,wait,ref,restart,base,done,wait(a,'failed'),log)
    a,b,c,final = ok('jobs.launch',**approve(draft('halt')))
    assert held.wait(8)
    try:
        ok('jobs.stop_plan',**ref(wait(a,'running')))
    finally:
        release.set()
    for r in (a,b,c,final):
        assert wait(r,'cancelled')['tokens']==(23 if r in (a,b) else 0)
    assert all(mode in ('PLAN','WORK') for mode,body in log if body['goal']=='halt')
    held.clear();release.clear()
    a,b,c,final = ok('jobs.launch',**approve(draft('crash')))
    try:
        assert held.wait(8)
        restart(abrupt=True)
    finally:
        release.set()
    for row in (a,b):
        assert wait(row,'failed')['error']=='agent_interrupted'
    wait(c,'blocked');wait(final,'blocked')
    assert len([1 for _,body in log if body['goal']=='crash'])==3
    assert ok('ctl.summary')['usage']['tool']['used']==0
    print('R24: parallel branches, restricted edges, one revision, synthesis, billing, stop and crash recovery OK')
