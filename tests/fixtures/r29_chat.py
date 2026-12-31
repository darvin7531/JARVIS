"""Hosted real chat, local planner, queue and disposable peers only."""
import json

GOAL = 'Сравни даты открытия Atlas в интернете и сверь с заметкой'
PLAN = 'Сопоставить даты и проверить заметку'
MEMORY = 'Найди в памяти дату открытия Atlas'


def call(name, args):
    tool = dict(index=0,id='work',type='function',function=dict(name=name,arguments=json.dumps(args)))
    return {'tool_calls':[tool]},'tool_calls'


def reply(request):
    messages = request['messages']
    prompt = messages[0]['content']
    names = [entry['function']['name'] for entry in request.get('tools',[])]
    assert 'private-field' not in str(request)
    if names==['memory','delegate']:
        assert len(messages)==1
        if prompt=='hello':
            return {'content':'Привет!'},'stop'
        if prompt in (MEMORY,'changed','forged','wildcard','host'):
            args = dict(query='Atlas*' if prompt=='wildcard' else 'Atlas')
            if prompt=='forged':
                args['grants']=[]
            if prompt=='host':
                args['host']='other'
            return call('memory',args)
        assert prompt in (GOAL,'drift','wrong','direct','guide','override')
        plan = dict(plan=PLAN,tools=['memory'],roles=[dict(role='Аналитик',task='Разобрать расхождение')],web_search='Atlas')
        if prompt=='override':
            plan['autonomous']=True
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
            return call('memory',dict(query='atlas' if body['goal']=='changed' else 'Atlas'))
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
    def chat_turn(**patch):
        result=post('chat',**(data|patch))
        assert result.ok,result.status
        return json.loads(result.text().splitlines()[-1])['ok']
    def draft(**patch):
        return chat_turn(**patch)['proposal']
    def launch(proposal,**patch):
        return {'ticket':proposal['ticket'],'background':True,'class':'public','urls':urls}|patch
    before=len(ok('jobs.list')),len(seen)
    for patch in [{'class':'private'},dict(assistant=1),dict(selected=[]),dict(session=None),dict(tools=[])]:
        assert not post('chat',**(data|patch)).ok
    assert not post('chat',**dict(data,text='wrong')).ok
    auto=dict(data,text=MEMORY,autonomous=True)
    for patch in [dict(autonomous=1),dict(autonomous=False),dict(autonomous=None),dict(grants=[]),
                  dict(session=dict(data['session'],context=1)),dict(session=dict(data['session'],revision=1)),
                  dict(destination=dict(dest,kind='openai')),dict(destination=dict(dest,model='other'))]:
        assert not post('chat',**(auto|patch)).ok
    for key in ('assistant','session'):
        assert not post('chat',**{k:v for k,v in auto.items() if k!=key}).ok
    for prompt in ('wrong','override','forged','wildcard','host'):
        assert not post('chat',**dict(auto,text=prompt)).ok
    plan=draft()
    assert plan['tools']==['Core / memory / web'] and plan['query']=='Atlas'
    for patch in [dict(background=1),dict(grants=[]),dict(autonomous=True),dict(selected=[]),{'class':'private'}]:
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
    assert draft(text=MEMORY)['tools']==['Core / memory / web']
    plan = draft(text='direct',autonomous=True)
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

    greeting=chat_turn(text='hello',autonomous=True)
    assert set(greeting)=={'tokens','input_tokens','session'}
    assert greeting['input_tokens']==14 and greeting['tokens']==23
    meta=greeting['session']
    selection=dict(id=meta['id'],revision=meta['revision'],context=False)
    usage=ok('ctl.summary')['usage']
    result=chat_turn(text=MEMORY,autonomous=True,session=selection)
    assert set(result)=={'tokens','input_tokens','started'}
    assert result['input_tokens']==14 and result['tokens']==23
    started=result['started']
    assert started['session']['id']==meta['id']
    first,last=started['ids']
    worker=wait(dict(id=first),'done')
    final=wait(dict(id=last),'done')
    assert worker['selected']==[dict(builtin='memory',host='web')] and not final['grants']
    assert worker['grants']==[dict(index=0,arguments=dict(query='Atlas'))]
    event,=worker['events']
    assert event['auto'] and event['shared']==event['result']
    note,=json.loads(event['shared'])
    assert note['host']=='web' and note['classification']=='public' and note['text']=='Atlas: открытие 12 мая.'
    chat=ok('session.open',id=meta['id'])
    hello,turn=chat['turns']
    assert hello['reply']=='Привет!' and '12 мая' in turn['reply'] and 'jobs' not in turn
    paid=ok('ctl.summary')['usage']
    assert paid['tool']['used']==usage['tool']['used']+1
    assert paid['inference']['used']==usage['inference']['used']+turn['tokens']
    assert not post('chat',**dict(auto,session=selection)).ok
    changed=chat_turn(text='changed',autonomous=True)['started']
    job=wait(dict(id=changed['ids'][0]),'review')
    event,=job['events']
    assert json.loads(event['arguments'])=={'query':'atlas'} and not event['auto'] and 'result' not in event
    assert ok('ctl.summary')['usage']['tool']==paid['tool'] and len(seen)==before[1]
    ok('jobs.reject',id=job['id'],revision=job['revision'])
    wait(dict(id=changed['ids'][-1]),'blocked')
    for identity in (meta['id'],changed['session']['id']):
        ok('session.delete',id=identity,revision=ok('session.open',id=identity)['revision'])
    print('R31: saved local chat, one automatic public lookup, exact argument drift stopped for review')
