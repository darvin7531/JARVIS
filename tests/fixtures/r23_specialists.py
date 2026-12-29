"""Hosted specialist chain on the R22 gateway, not an alternative task runner."""
import json
import threading


started = threading.Event()
release = threading.Event()


def specialist_reply(data):
    messages = data['messages']
    prompt = messages[0]['content']
    assert '782' not in prompt and 'private-note' not in str(data)
    if 'source-only' in prompt:
        assert data['max_tokens']==184 and 'reviewer-only' not in prompt
        if len(messages)==1:
            assert [x['function']['name'] for x in data['tools']]==['memory']
            return {'tool_calls':[{'index':0,'id':'p1','type':'function',
                    'function':{'name':'memory','arguments':json.dumps({'query':'Atlas'})}}]},'tool_calls'
        assert len(messages)==3 and messages[-1]['content']=='approved excerpt'
        return {'content':'source report [1]'},'stop'
    assert len(messages)==1 and 'tools' not in data and 'source-only' not in prompt
    if 'reviewer-only' in prompt:
        assert 'source report [1]' in prompt and 'approved excerpt' not in prompt
        assert data['max_tokens']==210
        return {'content':'review complete'},'stop'
    assert 'writer-only' in prompt and 'reviewer-only' not in prompt
    if 'hold lane' in prompt:
        started.set()
        assert release.wait(12)
    if 'manual handoff' in prompt:
        assert 'edited summary' in prompt and 'review complete' not in prompt
    if 'third step' in prompt:
        assert 'review complete' in prompt and 'source report' not in prompt
    return {'content':'writer complete'},'stop'


def exercise(ok, request, wait, ref, restart, config, seen):
    assert not ok('jobs.profiles')
    def save(role, **changes):
        data=dict(role=role,instructions=role+'-only',tier='t2',max_output=256,capacity=2,steps=2,host='')
        return ok('jobs.profile.save',**(data|changes))

    a=save('source',max_output=184,host='web',capacity=1)
    b=save('reviewer',max_output=210,capacity=1)
    c=save('writer')
    dest=dict(kind='local',base_url=config['base_url'],model='lab')
    def route(*profiles):
        return [ref(p)|dict(destination=dest) for p in profiles]

    submit={'goal':'third step','route':route(a,b,c),'background':True,'class':'public','source':None}
    for invalid in [dict(route=[]),dict(route=route(a,a)),dict(route=route(a)+[dict(ref(b),destination=dict(dest,model='bad'))]),
                    dict(source={}),dict(background=False),{'class':'private'},dict(goal=' '),dict(grants=[]),
                    dict(route=[dict(ref(a),destination=dict(dest,kind='openai'))])]:
        request('jobs.assign',submit|invalid,True)
    profile={k:v for k,v in c.items() if k not in ('active','id','revision')}
    for invalid in [dict(role='WRITER'),dict(role=' '),dict(capacity=True),dict(steps=9),dict(host='../'),
                    dict(max_output=0),dict(selected=[dict(builtin='start')])]:
        request('jobs.profile.save',profile|invalid,True)
    assert not ok('jobs.list') and not seen
    first,second,third=ok('jobs.assign',**submit)
    assert [r['specialist']['position'] for r in (first,second,third)]==[1,2,3]
    assert second['after']==[first['id']] and third['after']==[second['id']]
    assert len({r['specialist']['chain'] for r in (first,second,third)})==1
    review=wait(first,'review')
    assert request('jobs.profile.delete',ref(a),True)=='profile_busy'
    assert request('jobs.assign',submit|dict(route=route(c,b)),True)=='profile_full'
    assert len(ok('jobs.list'))==3
    # A full or waiting lane cannot stall a ready specialist in another lane.
    other,=ok('jobs.assign',**(submit|dict(goal='independent',route=route(c))))
    assert wait(other,'done')['answer']=='writer complete'
    assert len(seen)==2 and ok('ctl.summary')['usage']['tool']['used']==0
    restart(abrupt=True)
    assert {p['role']:p['active'] for p in ok('jobs.profiles')}==dict(source=1,reviewer=1,writer=1)
    assert wait(first,'review')['revision']==review['revision'] and wait(second,'queued')['tokens']==0
    ok('jobs.approve',**ref(review))
    raw=wait(first,'share')
    assert '782' in raw['events'][0]['result']
    restart()
    ok('jobs.share',**(ref(raw)|{'class':'public','text':'approved excerpt'}))
    done=wait(third,'done')
    assert done['answer']=='writer complete' and done['brief']['source']['text']=='review complete'
    middle=wait(second,'done')
    assert middle['answer']=='review complete' and not middle['events'] and middle['steps']==0
    assert len(seen)==5 and ok('ctl.summary')['usage']['tool']['used']==1
    assert all(not p['active'] for p in ok('jobs.profiles'))
    handoff=submit|dict(goal='manual handoff',route=route(c),source=dict(ref(middle),text='edited summary'))
    assert request('jobs.assign',handoff|dict(source=dict(ref(second),text='old')),True)=='stale_review'
    single,=ok('jobs.assign',**handoff)
    assert wait(single,'done')['brief']['source']['text']=='edited summary'
    updated=ok('jobs.profile.save',**(profile|ref(c)|dict(role='new writer')))
    assert request('jobs.assign',handoff,True)=='stale_review'
    assert request('jobs.profile.delete',ref(c),True)=='stale_review'
    ok('jobs.profile.delete',**ref(updated))
    assert wait(single,'done')['specialist']['role']=='writer'
    one,two=ok('jobs.assign',**(submit|dict(route=route(a,b))))
    ok('jobs.reject',**ref(wait(one,'review')))
    assert wait(two,'blocked')['error']=='dependency_failed'
    assert len(seen)==7 and ok('ctl.summary')['usage']['tool']['used']==1
    assert not ok('session.list',query='writer')
    # Queue two ready lanes behind a live request. A backlog cannot monopolise the worker.
    left=save('left',instructions='writer-only',capacity=3)
    right=save('right',instructions='writer-only',capacity=1)
    def start(p, goal):
        job,=ok('jobs.assign',**(submit|dict(goal=goal,route=route(p))))
        return job
    start(left,'hold lane')
    assert started.wait(10)
    try:
        start(left,'left second')
        last=start(left,'left third')
        right_job=start(right,'right first')
    finally:
        release.set()
    wait(last,'done');wait(right_job,'done')
    assert [json.loads(prompt.split('\n')[-1])['goal'] for prompt,_,_ in seen[-4:]]==[
        'hold lane','right first','left second','left third']
    print('R23: persistent roles, independent capacity, restart, reviewed delegation, filtered exchange and blocked descendants OK')
