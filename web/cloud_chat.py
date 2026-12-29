"""One public, interactive cloud turn. No durable runner or implicit history."""
from extensions import require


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
