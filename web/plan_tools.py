"""Owner-scoped plan tools. The planner sees neither selections nor grant arguments."""
import json

from agent import encoded, permissions
from extensions import require
from project_tools import READS


LOCAL_TOOLS = READS | {'file_create','file_edit','git_commit','terminal_run'}


def access(ref, profile, extensions):
    selected, grants = ref.get('selected',[]), ref.get('grants',[])
    require(type(selected) is list,'invalid_grant')
    for item in selected:
        require(type(item) is dict and (
            (profile['host'] and item==dict(builtin='memory',host=profile['host'])) or
            (set(item)=={'project','tool'} and type(item['tool']) is str and item['tool'] in LOCAL_TOOLS)
        ),'invalid_grant')
    if selected:
        extensions.catalog(selected)
    permissions(grants,selected,True)
    for grant in grants:
        item, args = selected[grant['index']], grant['arguments']
        if 'project' in item:
            extensions.project.review(item,args)
        else:
            require(set(args)=={'query'} and type(args['query']) is str and 0<len(args['query'])<=256,
                    'invalid_grant')
    scope = dict(selected=selected,grants=grants,steps=profile['steps'] if selected else 0)
    require(len(encoded(scope))<=65536,'too_large')
    return scope


def tool_stage(row):
    # Only the initial work stage may dispatch. Revisions reuse evidence, never effects.
    return json.loads(row['progress']).get('stage')=='work' and bool(json.loads(row['task'])['selected'])


def evidence(events):
    return [dict(index=i,name=e['name'],text=e['shared']) for i,e in enumerate(events,1)
            if 'shared' in e and 'error' not in e]


def verify_terminal(state):
    # Terminal calls always pause before sharing. Inspect the worker receipt, not the edited excerpt.
    if state['status']=='share' and state['events'][-1]['name']=='terminal_run':
        event = state['events'][-1]
        receipt = json.loads(event['result'])
        if receipt['status']!='exited' or receipt['exit']!=0:
            event.update(status='failed',error='terminal_failed')
            state.update(status='failed',error='terminal_failed')
