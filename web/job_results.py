"""Panel-only views of tool output. The original lives solely in agent_jobs.progress."""
import json

from extensions import require
from job_archive import TERMINAL
from specialists import REFERENCE, current


def _extract(event):
    # Work on the decoded response only. Auto-reads often shared the entire result.
    large = {}
    for key in ('result','shared'):
        value = event.get(key)
        if isinstance(value,str) and (len(value)>4096 or len(value.encode())>4096):
            large[key] = event.pop(key)
    if 'result' in large and large['result']==large.get('shared'):
        return dict(both=large['result'])
    return large


def preview(progress):
    for event in progress.get('events',[]):
        large = _extract(event)
        if large:
            event['archived'] = {key:dict(text=value[:256],size=len(value)) for key,value in large.items()}


def result(row,data):
    require(set(data)==REFERENCE|{'index'} and type(data['index']) is int,'invalid_request')
    require(row['status'] in TERMINAL,'stale_review')
    current(row,data)
    events = json.loads(row['progress']).get('events',[])
    index = data['index']
    require(0<=index<len(events),'invalid_request')
    large = _extract(events[index])
    require(large,'stale_review')
    return large
