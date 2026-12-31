"""Disposable gateway: persisted scope, automatic handoff, bounded work and revocation."""
import json
import threading

from playwright.sync_api import expect
from r29_chat import call, MEMORY, GOAL

TEAM = 'Поручи аналитикам проверить дату по публичным заметкам Atlas'
HOLD = 'Дождись проверки Atlas'
LIMIT = 'Сверь две записи Atlas'
PAUSE = 'Проверь вывод с уточнением Atlas'
held = threading.Event()
release = threading.Event()


def respond(request):
    messages = request['messages']
    prompt = messages[0]['content']
    if prompt in (TEAM, HOLD, LIMIT, PAUSE):
        plan = dict(plan='Найти дату и проверить вывод',tools=['memory'])
        if prompt in (TEAM, PAUSE):
            plan['roles']=[dict(role='Аналитик',task='Проверить дату')]
        return call('delegate',plan)
    if not any(goal in prompt for goal in (TEAM, HOLD, LIMIT, PAUSE)):
        return None
    stage = prompt.split('Task: ')[-1].split(':')[0]
    body = json.loads(prompt.split('\n')[-1])
    goal = body['goal']
    if stage=='WORK' and body['role']=='JARVIS':
        if goal==HOLD:
            held.set()
            assert release.wait(25)
        if len(messages)==1:
            return call('memory',dict(query='Atlas'))
        assert '12 мая' in messages[-1]['content']
        if goal==LIMIT:
            return call('memory',dict(query='открытие'))
        answer='Atlas: 12 мая [1]'
    elif stage=='WORK':
        assert 'tools' not in request and body['role']=='Аналитик' and '12 мая' in str(body['inputs'])
        answer='12 мая'
    elif stage=='CHECK':
        reject=body['role']=='Аналитик' and 'проверено' not in body['answer']
        answer=json.dumps(dict(accept=not reject,feedback='Уточните источник' if reject else ''))
    elif stage=='REVISE':
        assert 'tools' not in request
        answer='12 мая, проверено' if 'guidance' in body or (goal==TEAM and 'approach' in body) else '12 мая'
    elif stage=='REPLAN':
        assert 'tools' not in request
        answer=json.dumps(dict(approach='Сопоставить с результатом JARVIS'))
    else:
        assert stage=='JOIN' and 'проверено' in str(body['inputs'])
        answer='Проверено аналитиком: открытие 12 мая [1].'
    return {'content':answer},'stop'


def exercise(ok,post,wait,base,restart):
    initial=ok('autonomy.get')
    assert initial['mode']=='standard' and not initial['stale'] and initial['current']['base_url']==base
    dest=dict(kind='local',model='lead',base_url=base)
    def ask(goal,**extra):
        data={'text':goal,'class':'public','tier':'t2','destination':dest,'assistant':True,'autonomous':True,
              'session':dict(id=None,revision=0,context=False)}
        result=post('chat',**(data|extra))
        assert result.ok,result.status
        return json.loads(result.text().splitlines()[-1])['ok']
    def configure(mode,**extra):
        current=ok('autonomy.get')
        data=dict(revision=current['revision'],mode=mode,reads=[],limit=1,replan=False,
                  specialists=False,current=current['current'])
        return ok('autonomy.save',**(data|extra))
    spec=dict(revision=initial['revision'],mode='independent',reads=[],limit=1,
              specialists=True,replan=True,current=initial['current'])
    for patch in (dict(limit=0),dict(limit=True),dict(limit=9),dict(revision=False),dict(current=None),
                  dict(reads=['terminal_run']),dict(specialists=1),dict(grants=[]),dict(replan=1),dict(mode='other')):
        assert not post('autonomy.save',**(spec|patch)).ok
    assert ok('autonomy.get')==initial
    configure('review')
    assert 'proposal' in ask(MEMORY)
    assert not post('autonomy.save',**spec).ok
    configure('independent')
    assert 'proposal' in ask(TEAM)
    assert 'proposal' in ask(GOAL)
    config=configure('independent',specialists=True,replan=True)
    models=config['current']['models']
    provider=ok('provider')
    def replace_names(names):
        ok('save_provider',kind='local',base_url=base,models=names,limit=provider['limit'],
           max_output=provider['max_output'],allow_public=True)
    replace_names(dict(models,t1='new'))
    assert ok('autonomy.get')['stale'] and 'proposal' in ask(TEAM)
    assert not post('autonomy.save',**dict(spec,revision=config['revision'])).ok
    replace_names(models)
    restart()
    assert ok('autonomy.get')==config
    used=ok('ctl.summary')['usage']['tool']['used']
    def job(key,status):
        return wait(dict(id=key),status)
    chain=ask(TEAM)['started']
    first,analyst,last=chain['ids']
    job(last,'done')
    assert job(first,'done')['events'][0]['auto'] and job(analyst,'done')['replanned']
    assert 'Проверено аналитиком' in ok('session.open',id=chain['session']['id'])['turns'][0]['reply']
    assert ok('ctl.summary')['usage']['tool']['used']==used+1
    capped=ask(LIMIT)['started']
    row=job(capped['ids'][0],'review')
    assert [event['auto'] for event in row['events']]==[True,False]
    assert ok('ctl.summary')['usage']['tool']['used']==used+2
    configure('standard')
    assert not post('jobs.approve',id=row['id'],revision=row['revision']).ok
    assert 'jobs' not in ok('session.open',id=capped['session']['id'])['turns'][0]
    configure('independent',specialists=True)
    pending=ask(HOLD)['started']
    assert held.wait(10)
    try:
        configure('review')
    finally:
        release.set()
    job(pending['ids'][0],'cancelled')
    assert ok('ctl.summary')['usage']['tool']['used']==used+2
    configure('standard')
    print('R32: persistence, team and replan, limit, stale decision and in-flight revocation OK')


def in_chat(page,ok):
    seen=[]
    def record(req):
        if req.url.endswith('/api') and req.method=='POST':
            seen.append(req.post_data_json['op'])
    page.on('request',record)
    before=ok('ctl.summary')['usage']['tool']['used']
    page.fill('#draft',PAUSE)
    page.click('#send')
    page.wait_for_selector('.assistant-monitor #job-note',timeout=30000)
    assert not page.locator('.assistant-proposal').count()
    assert {'jobs.start','jobs.approve','jobs.share','jobs.resume'}.isdisjoint(seen)
    page.reload()
    page.wait_for_selector('.assistant-monitor #job-note')
    expect(page.locator('.assistant-monitor')).to_contain_text('Уточните источник')
    expect(page.locator('#draft')).to_be_hidden()
    page.fill('#job-note','Сверь с заметкой и укажи проверенную дату.')
    page.check('#job-resume-consent')
    page.screenshot(path='target/r32-question.png')
    page.get_by_role('button',name='Продолжить шаг',exact=True).click()
    expect(page.locator('.thread .reply .bubble').last).to_contain_text('Проверено аналитиком',timeout=30000)
    expect(page.locator('#send')).to_be_enabled()
    expect(page.locator('#draft')).to_be_visible()
    assert seen.count('jobs.resume')==1 and {'jobs.start','jobs.approve','jobs.share'}.isdisjoint(seen)
    assert ok('ctl.summary')['usage']['tool']['used']==before+1
    page.screenshot(path='target/r32-done.png')
    print('R32: failed revision asks in the original chat after reload, answer saved without repeat read')
