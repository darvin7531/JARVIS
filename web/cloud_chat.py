"""Explicit public cloud turns. Only jobs.cloud may outlive the session."""
from autonomy import MEMORY
from extensions import require
from plans import target
from team import text


async def start(agent, conversations, core, session, data, *, review=False):
    autonomous = data.pop('autonomous',False)
    require(type(autonomous) is bool,'invalid_request')
    require(set(data)=={'text','tier','destination','session','selected','class'},'invalid_request')
    require(data['class']=='public','public_required')
    selection = data['session']
    dest = data['destination']
    require(type(dest) is dict and dest.get('kind') in ('openai','anthropic')
            and type(selection) is dict and selection.get('context') is False,'invalid_request')
    # Validate now, then recheck revision and storage limits at completion across tabs.
    conversations.begin(data,selection)
    selected = data['selected']
    require(type(selected) is list and 1<=len(selected)<=32,'invalid_request')
    for item in selected:
        require(type(item) is dict and (item in (dict(builtin='memory',host='web'),dict(builtin='tasks'))
                or set(item) in ({'project','tool'},{'name','revision','tool'})),'invalid_request')
    config = await core('provider',{})
    require(config['kind']==dest['kind'],'provider_changed')
    task = dict(goal=data['text'],destination=dest,tier=data['tier'],max_output=config['max_output'],
                steps=4,selected=selected,grants=[])
    task['class'] = 'public'
    await agent.prepare(core,session,task,config=config)
    agent.call['text'] = task['goal']
    agent.state['chat'] = selection['id']
    if autonomous and not review:
        agent.state['read_public'] = True

    def save(answer,tokens):
        return conversations.begin(data,selection)(answer,tokens)

    agent.save_turn = save
    return agent.launch(core)


async def enqueue(jobs, conversations, core, data):
    require(set(data)=={'text','tier','destination','session','selected','class','background','revision'}
            and data['background'] is True and data['class']=='public'
            and type(data['revision']) is int and type(data['session']) is dict
            and data['session'].get('context') is False,'invalid_background')
    selected = [MEMORY,dict(builtin='tasks')]
    require(data['selected']==selected,'invalid_grant')
    config = await core('provider',{})
    policy = jobs.autonomy.saved
    require(config['kind'] in ('openai','anthropic') and policy['mode']=='independent'
            and policy['revision']==data['revision'] and not jobs.autonomy.stale(config),'stale_review')
    lead = target(config,dict(tier=data['tier'],max_output=config['max_output']))
    require(lead['destination']==data['destination'],'provider_changed')
    commit = conversations.begin(data,data['session'])
    # All roles use the same disclosed model. Never import local profiles or their instructions.
    workers = [dict(id='assistant',role='JARVIS',instructions='Plan and solve the public request. '
                    'Use tools only if needed. If using evidence, cite the matching [n].',**lead)]
    nodes = [dict(task='Solve the request and verify any claims.',after=[])]
    access = [dict(selected=selected,grants=[],steps=policy['limit'])]
    if policy['specialists']:
        workers.append(dict(id='cloud_reviewer',role='Рецензент',instructions='Audit only the supplied answer. '
                            'Flag unsupported claims and preserve citations. No tools.',**lead))
        nodes.append(dict(task='Check the answer against the request.',after=[1]))
        access.append(dict(selected=[],grants=[],steps=0))
    plan = dict(goal=text(data['text'],4096),coordinator=lead,nodes=nodes,profiles=workers,
                targets=[lead]*len(nodes),access=access)
    entries = jobs.plans.entries(plan,config,checkpoint=dict(before=0,replan=policy['replan']))
    ids = []
    for key,_,_,_,(meta,brief) in entries:
        ids.append(key)
        meta.update(autonomy=policy['revision'],cloud=True)
        if meta['id']=='assistant':
            brief['auto_reads'] = policy['limit']
    session = jobs.enqueue(entries,chat=lambda:commit('',0,ids))
    return dict(session=session,ids=ids)
