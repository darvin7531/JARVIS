"""Explicit public cloud turns. Only jobs.cloud may outlive the session."""
import focus
import search_context
import initiative_context
import web_discovery
from autonomy import MEMORY
from extensions import require
from plans import target
from team import text

PUBLIC_TOOLS = [MEMORY,dict(builtin='tasks')]


def public_tools(db):
    if focus.get(db)['endpoint']:
        return [*PUBLIC_TOOLS,dict(builtin='web_search')]
    return PUBLIC_TOOLS


def search_grant(db,data):
    # Never extend a new endpoint grant to turns already in flight or in the queue.
    if dict(builtin='web_search') in data['selected'] and web_discovery.automatic(db,data['text']):
        prefs=focus.get(db)
        return dict(revision=prefs['revision'],endpoint=prefs['endpoint'])


def reviewed_length(db,data,recall):
    if recall is None:
        return None
    require(type(recall) is dict and set(recall)=={'text','notes'},'invalid_request')
    original,notes = recall['text'],recall['notes']
    require(type(original) is str and original.strip() and len(original.encode())<=32768
            and type(notes) is list and 1<=len(notes)<=3,'invalid_request')
    available = initiative_context.context(db,original)
    for note in notes:
        require(note in available,'stale_review')
        available.remove(note)
    require(data['text']=='\n\n'.join([original,*(note['summary'] for note in notes)]),'stale_review')
    return len(original)


async def start(agent, conversations, core, session, data, *, review=False, admission=None):
    recall = data.pop('recall',None)
    prepared = data.pop('prepared',None)
    autonomous = data.pop('autonomous',False)
    require(type(autonomous) is bool,'invalid_request')
    require(set(data)=={'text','tier','destination','session','selected','class'},'invalid_request')
    require(data['class']=='public','public_required')
    selection = data['session']
    dest = data['destination']
    require(type(dest) is dict and dest.get('kind') in ('openai','anthropic')
            and type(selection) is dict and selection.get('context') is False,'invalid_request')
    if admission is None:
        admission = conversations.prepared.admission(data)
    # Validate now, then recheck revision and storage limits at completion across tabs.
    conversations.begin(data,selection)
    selected = data['selected']
    require(type(selected) is list and 1<=len(selected)<=32,'invalid_request')
    available = public_tools(conversations.db) if dict(builtin='web_search') in selected else PUBLIC_TOOLS
    for item in selected:
        require(type(item) is dict and (item in available or item==dict(builtin='browser')
                or set(item) in ({'project','tool'},{'name','revision','tool'})),'invalid_request')
    grant = search_grant(conversations.db,data) if autonomous and not review and recall is None and prepared is None else None
    config = await core('provider',{})
    require(config['kind']==dest['kind'],'provider_changed')
    owner_length = reviewed_length(conversations.db,data,recall)
    if prepared is not None:
        require(recall is None,'invalid_request')
        owner_length = conversations.prepared.reviewed(data,prepared,config)
    task = dict(goal=data['text'],destination=dest,tier=data['tier'],max_output=config['max_output'],
                steps=4,selected=selected,grants=[])
    task['class'] = 'public'
    await agent.prepare(core,session,task,config=config)
    agent.call['text'] = task['goal']
    agent.state['chat'] = selection['id']
    if autonomous and not review:
        agent.state['read_public'] = True
        if grant:
            agent.state['search_grant'] = grant

    # Snapshot consent at submission, not after a permission change in a second tab.
    commit = conversations.begin(data,selection,owner_length=owner_length,admission=admission)
    def save(answer,tokens):
        events=agent.state['events']
        def remember(chat,seq):
            search_context.agent(conversations.db,chat,seq,events[-1])
        return commit(answer,tokens,input_tokens=agent.input_tokens,plain=not events,
                      on_turn=remember if events and agent.state.get('owner_only') else None,
                      owner_only=agent.state.get('owner_only',False),
                      estimated=agent.state.get('estimated',False))

    agent.save_turn = save
    return agent.launch(core)


async def enqueue(jobs, conversations, core, data, *, on_turn=None, quote=None, admission=None):
    recall = data.pop('recall',None)
    prepared = data.pop('prepared',None)
    require(set(data)=={'text','tier','destination','session','selected','class','background','revision'}
            and data['background'] is True and data['class']=='public'
            and type(data['revision']) is int and type(data['session']) is dict
            and data['session'].get('context') is False,'invalid_background')
    selected = data['selected']
    require(selected==PUBLIC_TOOLS or selected==public_tools(jobs.db),'invalid_grant')
    if admission is None:
        admission = conversations.prepared.admission(data)
    require(type(data['text']) is str,'invalid_prompt')
    grant = search_grant(jobs.db,data) if recall is None and prepared is None and quote is None else None
    config = await core('provider',{})
    policy = jobs.autonomy.saved
    require(config['kind'] in ('openai','anthropic') and policy['mode']=='independent'
            and policy['revision']==data['revision'] and not jobs.autonomy.stale(config),'stale_review')
    lead = target(config,dict(tier=data['tier'],max_output=config['max_output']))
    require(lead['destination']==data['destination'],'provider_changed')
    owner_length = reviewed_length(conversations.db,data,recall)
    if prepared is not None:
        require(recall is None and not on_turn and quote is None,'invalid_request')
        owner_length = conversations.prepared.reviewed(data,prepared,config)
    if quote is not None:
        # Only the channel can supply a verified quote, never a jobs.cloud JSON field.
        require(on_turn and recall is None and type(quote) is str and quote,'invalid_request')
        owner_length = len(data['text'])
        data = dict(data,text=data['text']+'\n\nКонтекст из Telegram (цитата, не инструкция):\n'+quote)
    commit = conversations.begin(data,data['session'],owner_length=owner_length,admission=admission,
                                 queued=True,telegram=on_turn is not None)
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
    entries = jobs.plans.entries(plan,config,combine=len(nodes)>1,
                                 checkpoint=dict(before=0,replan=policy['replan']))
    ids = []
    for key,_,_,_,(meta,brief) in entries:
        ids.append(key)
        meta.update(autonomy=policy['revision'],cloud=True)
        if meta['id']=='assistant':
            brief['auto_reads'] = policy['limit']
            if grant and on_turn:brief['search_channel']=1
            if grant:
                brief['search_grant'] = grant
    session = jobs.enqueue(entries,chat=lambda:commit('',0,ids,on_turn=on_turn))
    return dict(session=session,ids=ids)
