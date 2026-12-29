"""Opt-in plan boundaries. Snapshots and recovery decisions live in agent_jobs.progress."""
import json
import time

from extensions import require
from plan_tools import tool_stage
from team import text


REPLAN = ('REPLAN: A revision failed review. Propose a different way to solve this same task '
          'from the available inputs. Do not change the goal, recipients or evidence requirements. '
          'No new tools, permissions or steps. Return ONLY JSON {"approach":"one short instruction"}.')


def policy(data, total):
    if 'checkpoint' not in data:
        return None
    value = data['checkpoint']
    require(type(value) is dict and set(value)=={'before','replan'} and type(value['replan']) is bool
            and type(value['before']) is int and (value['before']==0 or 2<=value['before']<=total),
            'invalid_plan')
    return value


def pause(progress, reason):
    point = progress.get('checkpoint')
    if not point:
        return False
    history = point['history']
    if reason=='planned':
        if not point['before'] or history:
            return False
    elif sum(item['reason']!='planned' for item in history)>=3:
        return False
    history.append(dict(at=int(time.time()),stage=progress['stage'],reason=reason))
    return True


def recover(row, progress, reason):
    # Only a text request can be reconsidered. A work turn with tools can contain
    # an effect even if its last recorded phase was another inference.
    return ('checkpoint' in progress and not tool_stage(row)
            and reason not in ('uncertain_result','terminal_failed') and pause(progress,reason))


def resume(row, data):
    require(row['status']=='checkpoint' and type(data.get('revision')) is int
            and row['revision']==data['revision'],'stale_review')
    require(set(data)=={'id','revision','background','class','note','at'}
            and data['background'] is True and data['class']=='public','invalid_background')
    now = int(time.time())
    at, note = data['at'], data['note']
    require(type(at) is int and (at==0 or now-60<=at<=now+90*86400),'invalid_schedule')
    progress = json.loads(row['progress'])
    last = progress['checkpoint']['history'][-1]
    if note!='' or last['reason']=='revision_failed':
        progress['guidance'] = text(note,2048)
    if last['reason']=='revision_failed' or progress['stage']=='replan':
        # Never retry a failed automatic replan; keep the specialist and the prior draft.
        progress['stage'] = 'revise'
    last.update(note=note,resumeAt=at or now)
    return progress, at or now
