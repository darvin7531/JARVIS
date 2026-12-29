"""Hosted: distill an owner-edited retrospective into the existing Core skill lifecycle."""
import json


LESSON = 'Check release dates before publication. Compare the final copy with the source.'


def reflect(data):
    assert len(data['messages'])==1 and 'tools' not in data
    prompt = data['messages'][0]['content']
    context = json.loads(prompt.split('\n')[-1])
    assert context in (dict(status='done',text='approved summary'),dict(status='failed',text='approved error'))
    assert all(value not in prompt for value in ('private-note','fix date','corrected','second branch','782'))
    return LESSON


def exercise(ok, request, wait, ref, restart, base, done, failed, log):
    snapshot = ok('jobs.evidence',**ref(done))
    assert 'Author' in snapshot['summary'] and 'fix date' in snapshot['summary']
    assert all(s not in snapshot['summary'] for s in ('private-note','corrected','first version'))
    assert 'revision_failed' in ok('jobs.evidence',**ref(failed))['summary']
    assert request('jobs.evidence',dict(ref(done),revision=1),True)=='stale_review'
    data = ref(done)|{k:base[k] for k in ('tier','destination','class','max_output')}|dict(text='approved summary')
    before = ok('ctl.summary')['usage']['inference']['used']
    for invalid in [dict(revision=1),dict(text='  '),dict(text='a'*8193),dict(tools=[]),{'class':'private'},
                    dict(destination=dict(data['destination'],kind='openai'))]:
        request('jobs.reflect',data|invalid,True)
    assert ok('ctl.summary')['usage']['inference']['used']==before
    draft = ok('jobs.reflect',**data)
    assert draft==dict(tokens=23,body=LESSON)
    assert ok('jobs.reflect',**(data|ref(failed)|dict(text='approved error')))==draft
    assert ok('ctl.summary')['usage']['inference']['used']==before+46
    host = dict(host='web')
    query = dict(host,goal='Release announcement')
    assert not ok('jobs.suggest',**query)
    def install(name, description, body):
        content = f'---\nname: {name}\ndescription: {description}\n---\n{body}'
        preview = ok('ext.preview',**host,content=content)
        entry = ok('ext.import',ticket=preview['ticket'])
        key = dict(host,digest=entry['digest'])
        assert not any(item['digest']==key['digest'] for item in ok('jobs.suggest',**query))
        ok('ctl.skill.approve',**key)
        ok('ctl.skill.activate',**key)
        return dict(key,text=content)
    guide = install('release-dates','Release date checks',draft['body'])
    install('unrelated','Gardening tips','DO NOT SEND')
    restart()
    choices = ok('jobs.suggest',**query)
    assert choices[0]['digest']==guide['digest'] and all('text' not in s for s in choices)
    size = len(log)
    for invalid in [dict(guide,text='changed'),dict(guide,host='other'),dict(guide,grant=True)]:
        request('jobs.plan',dict(base,guide=invalid),True)
    assert len(log)==size
    plan = ok('jobs.plan',**dict(base,guide=guide))
    assert log[-1][1]['guide']==guide['text'] and 'DO NOT SEND' not in str(log[-1])
    rows = ok('jobs.launch',**{'ticket':plan['ticket'],'background':True,'class':'public'})
    wait(rows[-1],'done')
    assert all('guide' not in body and LESSON not in str(body) for _,body in log[size+1:])
    ok('jobs.plan',**base)
    assert 'guide' not in log[-1][1]
    install('release-dates','Release date checks','Updated guidance')
    assert request('jobs.plan',dict(base,guide=guide),True)=='skill_changed'
    print('R25: redacted success and failure, review, persistence, scoped discovery and opt-in reuse OK')
