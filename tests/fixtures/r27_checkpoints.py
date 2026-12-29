"""Durable checkpoints on the authenticated R24 queue, using a local test peer."""
import json
import threading
import time


seen = []
opened = []
held = threading.Event()
release = threading.Event()


def reply(data):
    prompt = data['messages'][0]['content']
    phase = prompt.split(':')[0]
    body = json.loads(prompt.split('\n')[-1])
    assert 'tools' not in data and len(data['messages'])==1
    role = body.get('role')
    mode = body['goal'].split()[-1]
    seen.append((phase,role,mode))
    if phase=='PLAN':
        return json.dumps(dict(nodes=[dict(role='Research',task='Report date',after=[]),
                                      dict(role='Editor',task='Produce copy',after=[1])]))
    if role=='Research':
        assert not body['inputs'] and 'guidance' not in body
        if phase=='WORK':
            return 'Monday'
    elif phase=='JOIN':
        assert [x['answer'] for x in body['inputs']]==['Monday','Opens Monday']
        assert 'guidance' not in body and 'approach' not in body
        return 'Complete'
    else:
        assert role=='Editor' and body['inputs']==[dict(role='Research',answer='Monday')]
        if phase=='WORK':
            if mode=='pause':
                opened.append(time.time())
                assert body['guidance']=='Mention opening'
                return 'Opens Monday'
            if mode=='crash':
                if 'guidance' not in body:
                    held.set();release.wait(15)
                return 'Opens Monday'
            return 'no date'
        if phase=='REPLAN':
            assert body['feedback']=='missing date' and 'instructions' not in body
            proposal = dict(approach='Use weekday')
            if mode=='inject':
                proposal['after'] = []
            return json.dumps(proposal)
        if phase=='REVISE':
            return 'Opens Monday' if (body.get('guidance')=='Use Monday' or
                (mode=='automatic' and body.get('approach')=='Use weekday')) else 'no date'
    assert phase=='CHECK'
    return json.dumps(dict(accept=body['answer']!='no date',feedback='missing date'))


def exercise(ok, request, wait, ref, restart, base):
    def launch(mode, before=0):
        plan = ok('jobs.plan',**dict(base,goal='checkpoint '+mode))
        args = {'ticket':plan['ticket'],'background':True,'class':'public'}
        for bad in [None,dict(before=4,replan=False),dict(before=True,replan=True),
                    dict(before=0,replan=1),dict(before=0,replan=True,permissions=True)]:
            assert request('jobs.launch',dict(args,checkpoint=bad),True)=='invalid_plan'
        return ok('jobs.launch',**args,checkpoint=dict(before=before,replan=mode!='limit'))
    def resume(row, note=''):
        return ref(row)|{'class':'public','background':True,'note':note,'at':0}
    def calls(mode, phase):
        return seen.count((phase,'Editor',mode))

    start = ok('ctl.summary')['usage']['inference']['used']
    first,editor,final = launch('pause',2)
    paused = wait(editor,'checkpoint')
    assert paused['checkpoint']['history'][-1]['reason']=='planned' and paused['unread']
    assert wait(final,'queued')['specialist']['checkpoints']
    accepted = wait(first,'done')
    restart(abrupt=True)
    assert wait(editor,'checkpoint')==paused and not calls('pause','WORK')
    assert next(p for p in ok('jobs.profiles') if p['role']=='Editor')['active']==1
    args = resume(paused,'Mention opening')
    for invalid in [dict(at=True),dict(at=2**62),dict(background=1),dict(note='я'*1025),
                    {'class':'private'},dict(grants=[]),dict(revision=0),ref(accepted)]:
        request('jobs.resume',args|invalid,True)
    assert wait(editor,'checkpoint')==paused
    due = int(time.time())+5
    ok('jobs.resume',**dict(args,at=due))
    assert request('jobs.resume',args,True)=='stale_review'
    restart()
    assert wait(final,'done')['answer']=='Complete'
    assert wait(first,'done')==accepted and calls('pause','WORK')==1
    assert wait(editor,'done')['checkpoint']['history'][0]['note']=='Mention opening'
    assert opened[0]>=due
    _,editor,final = launch('automatic')
    wait(final,'done')
    assert wait(editor,'done')['approach']=='Use weekday' and calls('automatic','REPLAN')==1
    for mode in ('manual','inject'):
        _,editor,final = launch(mode)
        paused = wait(editor,'checkpoint')
        assert paused['checkpoint']['history'][-1]['reason']==('revision_failed' if mode=='manual' else 'invalid_plan')
        assert calls(mode,'REPLAN')==1 and not paused.get('answer')
        if mode=='manual':
            request('jobs.resume',resume(paused),True)
            ok('jobs.resume',**resume(paused,'Use Monday'))
            wait(final,'done')
            assert calls(mode,'WORK')==calls(mode,'REPLAN')==1
        else:
            ok('jobs.stop_plan',**ref(paused))
            wait(final,'cancelled');wait(editor,'cancelled')
            request('jobs.resume',resume(paused,'Use Monday'),True)
    _,editor,final = launch('limit')
    for count in range(1,4):
        paused = wait(editor,'checkpoint')
        assert len(paused['checkpoint']['history'])==count
        ok('jobs.resume',**resume(paused,'Still incomplete'))
    assert wait(editor,'failed')['error']=='revision_failed'
    wait(final,'blocked')
    assert calls('limit','REPLAN')==0 and calls('limit','REVISE')==4
    assert ok('ctl.summary')['usage']['inference']['used']==start+23*len(seen)
    first,editor,final = launch('crash')
    try:
        assert held.wait(10)
        restart(abrupt=True)
    finally:
        release.set()
    paused = wait(editor,'checkpoint')
    assert paused['checkpoint']['history'][-1]['reason']=='agent_interrupted'
    assert calls('crash','WORK')==1
    ok('jobs.resume',**resume(paused,'Use Monday'))
    wait(final,'done')
    assert calls('crash','WORK')==2 and seen.count(('WORK','Research','crash'))==1
    print('R27: scheduled resume, constrained automatic replan, owner correction, stop and crash recovery OK')
