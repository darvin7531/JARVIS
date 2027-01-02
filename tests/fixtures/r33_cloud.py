"""Cloud-only plans, using the same TLS peer and real gateway as R30."""
import json
from playwright.sync_api import expect
from panel_nav import settings

GOAL = 'Поручи субагенту проверить дату открытия Atlas по публичной заметке'
RESULT = 'Открытие подтверждено: 12 мая [1].'
PLAIN = 'Предложи короткое название для проекта маяка'
TITLE = 'Северный свет'


def respond(body,excerpt,extra=None):
    messages=body['messages']
    prompt=messages[0]['content']
    data=json.loads(prompt.split('\n')[-1])
    stage=prompt.split('Task: ')[-1].split(':')[0]
    goal=data['goal']
    answers=extra or {GOAL:RESULT,PLAIN:TITLE}
    assert goal in answers
    answer=answers[goal]
    if stage=='WORK' and data['role']=='JARVIS':
        assert [t['function']['name'] for t in body['tools']]==['memory','tasks']
        if goal==GOAL:
            if len(messages)==1:
                assert '12 мая' not in str(body)
                call=dict(index=0,id='lookup',type='function',function=dict(name='memory',arguments=json.dumps({'query':'Atlas'})))
                return dict(tool_calls=[call]),'tool_calls'
            assert len(messages)==3 and messages[-1]['content']==excerpt
        else:
            assert 'Atlas' not in str(body) and len(messages)==1
    else:
        assert 'tools' not in body and len(messages)==1
        if stage=='CHECK':
            if goal==GOAL and data['role']=='JARVIS':
                assert data['evidence'][0]['text']==excerpt
            answer=json.dumps(dict(accept=True,feedback=''))
        elif stage=='WORK':
            assert data['role']=='Рецензент' and data['inputs'][0]['answer']==answer
        else:
            assert stage=='JOIN' and len(data['inputs'])==(2 if goal==GOAL else 1)
    return {'content':answer},'stop'


def exercise(page,ok,post,draft,usage,first,restart):
    settings(page,'models')
    page.fill('#t1','')
    page.fill('#t3','')
    assert page.input_value('#t2')==first['destination']['model']
    page.screenshot(path='target/r33-model.png')
    page.click('#save')
    page.wait_for_selector('#draft')
    from_context=ok('autonomy.get')
    assert set(from_context['current']['models'].values())=={first['destination']['model']}
    policy=dict(revision=from_context['revision'],mode='independent',current=from_context['current'],
                reads=[],limit=2,specialists=True,replan=True)
    assert not post('autonomy.save',**dict(policy,reads=['file_read'])).ok
    settings(page)
    page.click('#autonomy')
    form=page.locator('.autonomy-form')
    expect(form).to_contain_text('cloud.example')
    form.get_by_role('radio',name='Самостоятельный').check()
    form.get_by_role('checkbox',name='Рецензент').check()
    form.get_by_role('checkbox',name='Пересмотреть план').check()
    form.get_by_role('button',name='Сохранить').click()
    expect(form).to_contain_text('Сохранено')
    page.screenshot(path='target/r33-cloud.png')
    page.click('#settings-close')
    config=ok('autonomy.get')
    assert config['mode']=='independent' and config['binding']==policy['current'] and not config['stale']
    req=dict(first,text=GOAL,background=True,revision=config['revision'])
    del req['autonomous']
    for patch in (dict(background=1),dict(background=False),dict(revision=True),dict(revision=config['revision']-1),
                  dict(selected=[dict(builtin='memory',host='other')]),dict(selected=[dict(builtin='start')]),
                  dict(session=dict(id=None,revision=0,context=True)),dict(grants=[]),dict(history=[]),
                  dict(destination=dict(req['destination'],model='other')),{'class':'private'}):
        assert not post('jobs.cloud',**(req|patch)).ok
    usage(4,1)
    draft(GOAL)
    expect(page.locator('#cloud-confirm')).to_contain_text('в фоне')
    page.keyboard.press('Escape')
    usage(4,1)
    page.press('#draft','Enter')
    page.click('#chat-public')
    page.wait_for_selector('.assistant-monitor #agent-result')
    usage(5,2)
    current=ok('session.list')[0]
    turn=ok('session.open',id=current['id'])['turns'][-1]
    assert len(turn['jobs'])==3
    worker=ok('jobs.open',id=turn['jobs'][0])
    assert worker['status']=='share' and worker['events'][0]['auto']
    page.goto('about:blank')
    restart()
    usage(5,2)
    page.goto('http://127.0.0.1:18170')
    page.wait_for_selector('.assistant-monitor #agent-result')
    page.set_viewport_size(dict(width=390,height=844))
    page.fill('#agent-result','Открытие Atlas — 12 мая.')
    page.check('#agent-public')
    page.screenshot(path='target/r33-share.png',full_page=True)
    page.get_by_role('button',name='Передать и продолжить').click()
    expect(page.locator('.thread .reply .bubble').last).to_have_text(RESULT,timeout=30000)
    assert not post('jobs.share',id=worker['id'],revision=worker['revision'],text='replay',**{'class':'public'}).ok
    usage(10,2)
    completed=ok('session.open',id=current['id'])['turns'][-1]
    assert completed['reply']==RESULT and completed['tokens']==6*23 and 'jobs' not in completed
    page.set_viewport_size(dict(width=1360,height=920))
    ok('autonomy.save',**dict(policy,revision=config['revision'],specialists=False))
    assert not post('jobs.cloud',**req).ok
    draft(PLAIN)
    page.click('#chat-public')
    expect(page.locator('.thread .reply .bubble').last).to_have_text(TITLE,timeout=30000)
    usage(11,2)
    plain=ok('session.open',id=current['id'])['turns'][-1]
    assert plain['tokens']==23 and plain['reply']==TITLE and 'jobs' not in plain
    print('Plain web: one metered model request, no extra check or join')
    page.screenshot(path='target/r33-result.png')
    print('R33: one cloud model, background review, restart at disclosure, exact cost and no history or duplicate read OK')
