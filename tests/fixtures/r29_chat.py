"""Hosted real chat, local planner, queue and disposable peers only."""
import json

GOAL = 'Сравни даты открытия Atlas в интернете и сверь с заметкой'
PLAN = 'Сопоставить даты и проверить заметку'


def call(name, args):
    tool = dict(index=0,id='work',type='function',function=dict(name=name,arguments=json.dumps(args)))
    return {'tool_calls':[tool]},'tool_calls'


def reply(request):
    messages = request['messages']
    prompt = messages[0]['content']
    names = [entry['function']['name'] for entry in request.get('tools',[])]
    assert 'private-field' not in str(request)
    if names==['memory','delegate']:
        assert len(messages)==1 and prompt in (GOAL,'drift','wrong','direct','guide')
        plan = dict(plan=PLAN,tools=['memory'],roles=[dict(role='Аналитик',task='Разобрать расхождение')],web_search='Atlas')
        if prompt=='wrong':
            plan['grants']=[dict(index=0,arguments={'query':'Atlas'})]
        if prompt=='guide':
            plan['guide']='atlas'
        if prompt=='direct':
            plan = dict(plan='Найти дату',tools=['memory'])
        return call('delegate',plan)
    body = json.loads(prompt.split('\n')[-1])
    stage = prompt.split('Task: ')[-1].split(':')[0]
    if names:
        assert names==['memory'] and stage=='WORK'
        if body['goal']==GOAL:
            assert all(q in str(body['inputs']) for q in ['12 мая','14 мая'])
        if len(messages)==1:
            return call('memory',dict(query='Atlas'))
        assert messages[-1]['role']=='tool' and 'Atlas' in messages[-1]['content']
        answer='По заметке Atlas открытие 12 мая [1]'
    elif stage=='CHECK':
        assert '12 мая' in body['answer']
        answer='{"accept":true,"feedback":""}'
    elif stage=='WORK':
        assert body['role']=='Аналитик' and '12 мая' in str(body['inputs'])
        answer='Расхождение 12 мая и 14 мая.'
    else:
        assert stage=='JOIN' and '12 мая' in str(body['inputs'])
        answer='По заметке Atlas открытие 12 мая.'
    return {'content':answer},'stop'


def exercise(ok,post,wait,base,urls,seen,restart):
    ok('ctl.register',host='web')
    ok('ctl.note.add',host='web',text='Atlas: открытие 12 мая.',public=True)
    spec=dict(role='Аналитик',instructions='Сравни проверенные данные',host='',tier='t2',capacity=1,steps=2,max_output=512)
    profile=ok('jobs.profile.save',**spec)
    dest=dict(kind='local',model='lead',base_url=base)
    data={'text':'drift','class':'public','tier':'t2','destination':dest,'assistant':True,
          'session':dict(id=None,revision=0,context=False)}
    def draft(**patch):
        result=post('chat',**(data|patch))
        assert result.ok,result.status
        return json.loads(result.text().splitlines()[-1])['ok']['proposal']
    def launch(proposal,**patch):
        return {'ticket':proposal['ticket'],'background':True,'class':'public','urls':urls}|patch
    before=len(ok('jobs.list')),len(seen)
    for patch in [{'class':'private'},dict(assistant=1),dict(selected=[]),dict(session=None),dict(tools=[])]:
        assert not post('chat',**(data|patch)).ok
    assert not post('chat',**dict(data,text='wrong')).ok
    plan=draft()
    assert plan['tools']==['Core / memory / web'] and plan['query']=='Atlas'
    for patch in [dict(background=1),dict(grants=[]),dict(selected=[]),{'class':'private'}]:
        assert not post('jobs.start',**launch(plan,**patch)).ok
    ok('jobs.profile.save',**spec,id=profile['id'],revision=profile['revision'])
    assert not post('jobs.start',**launch(plan)).ok
    doc='---\nname: atlas\ndescription: Atlas date lookup\n---\nCross-check the opening day.'
    preview=ok('ext.preview',host='web',content=doc)
    key=dict(host='web',digest=ok('ext.import',ticket=preview['ticket'])['digest'])
    ok('ctl.skill.approve',**key);ok('ctl.skill.activate',**key)
    plan=draft(text='guide')
    assert plan['guide']=='atlas'
    ok('ctl.skill.disable',**key)
    assert not post('jobs.start',**launch(plan)).ok
    assert before==(len(ok('jobs.list')),len(seen)) and not ok('session.list')
    plan = draft(text='direct')
    task=launch(plan,urls=[])
    opened=ok('jobs.start',**task)
    assert not post('jobs.start',**task).ok
    job=wait(dict(id=opened['ids'][0]),'review')
    assert not job['grants'] and len(job['events'])==1
    chat=opened['session']
    assert post('session.delete',id=chat['id'],revision=chat['revision']).json()['error']=='busy'
    assert ok('session.open',id=chat['id'])['turns'][0]['jobs']==opened['ids']
    restart()
    assert ok('session.open',id=chat['id'])['turns'][0]['jobs']==opened['ids']
    assert wait(job,'review')==job
    ok('jobs.reject',id=job['id'],revision=job['revision'])
    wait(dict(id=opened['ids'][-1]),'blocked')
    chat=ok('session.open',id=opened['session']['id'])
    assert 'jobs' not in chat['turns'][0] and 'Atlas:' not in str(chat)
    ok('session.delete',id=chat['id'],revision=chat['revision'])
    print('R29: local chat, forged grants, stale role/skill, one-use approval and rejection OK')
