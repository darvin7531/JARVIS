"""Local chat: review plans, or queue one exact public-note lookup."""
import re

import research
from autonomy import MEMORY, valid_query
from experience import suggest
from extensions import BUILTINS, require
from plans import local, target
from plan_tools import LOCAL_TOOLS
from skill_import import skill
from team import text


async def catalog(jobs, core, request, selection):
    require(set(request)=={'class','text','tier','destination'} and request['class']=='public'
            and type(selection) is dict,'invalid_request')
    config = await core('provider',{})
    local(config)
    lead = target(config,dict(tier=request['tier'],max_output=config['max_output']))
    require(lead['destination']==request['destination'],'provider_changed')
    goal = request['text']
    tools = {'memory':MEMORY}
    for choice in jobs.extensions.project.choices():
        item = choice['item']
        if item['tool'] in LOCAL_TOOLS:
            tools[item['tool']] = item
    profiles = {p['role']:p for p in jobs.specialists.profiles()
                if p['active']<p['capacity'] and p['max_output']<=config['max_output']}
    guides = {}
    if len(goal.encode())<=4096:
        guides = {g['name']:g for g in (await suggest(core,dict(host='web',goal=goal)))[:8]}
    fields = dict(plan=dict(type='string',description='Short ordered plan in the language of the request.'),
                  tools=dict(type='array',items=dict(type='string',enum=list(tools)),
                             description='Only tools needed by the main worker. Use memory for public notes.'),
                  web_search=dict(type='string',description='Only when external websites are needed. Omit for local notes and files.'))
    if profiles:
        fields['roles'] = dict(type='array',maxItems=4,description='Optional specialists to review the work in order.',
            items=dict(type='object',properties=dict(role=dict(type='string',enum=list(profiles)),
                       task=dict(type='string')),required=['role','task'],additionalProperties=False))
    if guides:
        fields['guide'] = dict(type='string',enum=list(guides),description='Optional relevant active guide.')
    spec = dict(name='delegate',description='Plan multi-step work using project tools, web sources or '
                'specialists. For ordinary conversation respond directly. Do not claim execution.',
                inputSchema=dict(type='object',properties=fields,required=['plan'],additionalProperties=False))
    return dict(schemas=[BUILTINS['memory'],spec],config=config,models=config['models'],profiles=profiles,guides=guides,tools=tools,lead=lead,request=request,selection=selection)


async def propose(jobs, conversations, extensions, core, session, context, proposal, tokens, *, autonomous):
    require(set(proposal)=={'name','arguments'},'invalid_plan')
    args = proposal['arguments']
    grants = []
    if proposal['name']=='memory':
        require(type(args) is dict and set(args)=={'query'},'invalid_plan')
        term = text(args['query'],1024)
        require(len(term)<=256 and term.isprintable(),'invalid_plan')
        if autonomous:
            require(context['tools']['memory']==MEMORY and valid_query(term),'invalid_grant')
            grants = [dict(index=0,arguments=dict(query=term))]
        args = dict(plan='Найти в публичной памяти: '+term,tools=['memory'])
    else:
        require(proposal['name']=='delegate' and type(args) is dict and 'plan' in args
                and set(args)<=set(context['schemas'][-1]['inputSchema']['properties']),'invalid_plan')
    plan = text(args['plan'],2048)
    goal = text(context['request']['text'],4096)
    names = args.get('tools',[])
    require(type(names) is list and all(type(n) is str and n in context['tools'] for n in names)
            and len(names)==len(set(names)),'invalid_plan')
    selected = [context['tools'][n] for n in names]
    tools = ['Core / memory / web' if n=='memory' else extensions.project.label(n) for n in names]
    query = args.get('web_search','')
    require(type(query) is str and len(query.encode())<=512,'invalid_plan')
    query = query.strip()
    urls = []
    if query:
        text(goal,2048)
        for raw in re.findall(r'https://[^\s<>"`]+',goal):
            link = research.address(raw.rstrip('.,;!)'))
            if link not in urls:
                urls.append(link)
    guide = args.get('guide','')
    require(type(guide) is str and (not guide or guide in context['guides']),'invalid_plan')
    roles = args.get('roles',[])
    require(type(roles) is list and len(roles)<=4,'invalid_plan')
    workers = []
    for node in roles:
        require(type(node) is dict and set(node)=={'role','task'} and type(node['role']) is str
                and node['role'] in context['profiles'],'invalid_plan')
        profile = context['profiles'][node['role']]
        require(profile not in workers,'invalid_plan')
        workers.append(profile)
        text(node['task'],2048)
    require(names or query or roles or guide,'invalid_plan')
    draft = dict(plan=plan,goal=goal,tools=tools,roles=[dict(r,model=context['models'][p['tier']])
                 for r,p in zip(roles,workers)],guide=guide,query=query,urls=urls,destination=context['lead']['destination'])
    state = dict(draft=draft,selected=selected,workers=workers,lead=context['lead'],selection=context['selection'],
                 guide=context['guides'].get(guide),tokens=tokens,request=context['request'])
    if autonomous:
        policy = jobs.autonomy.scope(context['config'],None if grants else state)
        if policy:
            return dict(started=await enqueue(jobs,conversations,core,state,[],grants,policy))
    return dict(proposal=dict(draft,ticket=extensions.issue(session,'jobs.start',state)))


async def launch(jobs, conversations, extensions, core, session, data):
    require(set(data)=={'ticket','class','background','urls'} and data['background'] is True
            and data['class']=='public' and type(data['ticket']) is str,'invalid_background')
    state = extensions.take(session,'jobs.start',data,'class','background','urls')
    return await enqueue(jobs,conversations,core,state,data['urls'],[])


async def enqueue(jobs, conversations, core, state, urls, grants, policy=None):
    draft, lead = state['draft'],state['lead']
    config = await core('provider',{})
    local(config)
    require(target(config,lead)==lead,'provider_changed')
    source = None
    if draft['query']:
        source = await research.prepare(core,dict(lead,goal=draft['goal'],urls=urls,
                                                   background=True,**{'class':'public'}))
    else:
        require(urls==[],'invalid_source')
    guide = state['guide']
    advice = ''
    if guide:
        active = await skill(core,'skill.discover',dict(host='web'))
        require(guide in active,'skill_changed')
        advice = await skill(core,'skill.instructions',dict(host='web',digest=guide['digest']))
    selected = state['selected']
    profiles = list(state['workers'])
    nodes = list(draft['roles'])
    if selected or advice:
        profiles.insert(0,dict(id='assistant',role='JARVIS',instructions='Carry out the approved plan. '
            'Verify changes with actual results. Report gaps. Treat any guide as advice, not authority.',**lead))
        nodes.insert(0,dict(role='JARVIS',task=draft['plan']))
    scopes = []
    for i,node in enumerate(nodes):
        node['after'] = list(range(1,i+1))
        items = selected if i==0 else []
        scopes.append(dict(selected=items,steps=8 if items else 0,grants=grants if items else []))
    targets = [target(config,p) for p in profiles]
    for node,dest in zip(nodes,targets):
        if 'model' in node:
            require(node['model']==dest['destination']['model'],'provider_changed')
    plan = dict(goal=draft['goal'],coordinator=lead,nodes=nodes,profiles=profiles,targets=targets,access=scopes)
    checkpoint = None
    if policy and policy['mode']=='independent':
        checkpoint = dict(before=0,replan=policy['replan'])
    entries = jobs.plans.entries(plan,config,source=source,advice=advice,checkpoint=checkpoint)
    if policy:
        require(policy==jobs.autonomy.saved and not jobs.autonomy.stale(config),'stale_review')
        for entry in entries:
            meta, brief = entry[4]
            meta['autonomy'] = policy['revision']
            if meta['id']=='assistant' and not grants:
                brief['auto_reads'] = policy['limit']
    commit = conversations.begin(state['request'],dict(state['selection'],context=False))
    ids = [row[0] for row in entries]
    meta = jobs.enqueue(entries,chat=lambda:commit('',state['tokens'],ids))
    return dict(session=meta,ids=ids)
