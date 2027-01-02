"""Read-only previews. The caller owns consent, binding and the two delivery cursors."""
import json

from daily_digest import STATUS
import telegram_delivery as delivery
from mcp_remote import _unique
from research import address
from watch_research import public_text


LIMIT = 3500
NOTICE = 'Новое уведомление в JARVIS. Откройте панель, чтобы посмотреть.'
TASK = 'Задача выполнена. Результат доступен в панели JARVIS.'
DIGEST = 'Сводка · '


def _clip(text,limit):
    return text if len(text)<=limit else text[:limit-1].rstrip()+'…'


def notice(db,marker,details,*,included=None):
    if details is not True:
        latest,found = delivery.new_notices(db,marker)
        return latest,NOTICE if found else None
    latest = delivery.notice_marker(db)
    rows = db.execute('''SELECT n.id,w.created,w.source,t.text,coalesce(w.display,t.reply)
        FROM telegram_notices n JOIN watch_notices w USING(chat,seq) JOIN turns t USING(chat,seq)
        WHERE n.id>? AND n.id<=? AND w.unread=1 AND t.model='JARVIS' AND t.tokens=0
        ORDER BY n.id''',(marker,latest))
    text = ''
    batch = previous = None
    for key,created,source,title,reply in rows:
        group = (created,title.startswith(DIGEST))
        if text and batch!=group:
            return marker,text
        if source in STATUS:
            # Only the constant status is public, never the stored turn or local metadata.
            return (marker,text) if text else (key,'Сводка · '+STATUS[source])
        try:
            # Local reminders and untrusted links never authorize either turn field.
            url = address(source)
        except ValueError:
            return (marker,text) if text else (key,NOTICE)
        topic = public_text(title.removeprefix(DIGEST))
        body = public_text(reply)
        heading = ('\n'+topic if previous!=topic else '') if text else (DIGEST if group[1] else 'Обновление · ')+topic
        prefix = text+heading+'\n• '
        room = LIMIT-len(prefix)-len(url)-1
        # A later item goes whole in the next message. Only clip an oversized first item.
        if text and (not topic or not body or len(body)>room):
            return marker,text
        if not topic or not body or room<min(32,len(body)):
            return key,NOTICE
        text = prefix+_clip(body,room)+'\n'+url
        if included is not None:
            included.append(key)
        marker,batch,previous = key,group,topic
    return latest,text or None


def _object(raw):
    value = json.loads(raw,object_pairs_hook=_unique)
    if type(value) is not dict:
        raise ValueError()
    return value


def _plain(progress):
    return progress.get('events',[])==[] and 'findings' not in progress and 'sources' not in progress


def _answer(db,task,progress,meta,parents):
    if (task.get('class')!='public' or task.get('grants',[])!=[] or 'research' in task
            or not _plain(progress) or progress.get('owner_only')):
        return TASK
    parents = json.loads(parents)
    direct = (meta is not None and meta.get('cloud') is True and meta.get('plan') is True
              and meta.get('id')=='assistant' and meta['total']==1 and 'autonomy' in meta
              and progress.get('stage')=='work' and progress.get('events')==[] and parents==[])
    if not direct and (task.get('selected')!=[] or task.get('steps',0)!=0):
        return TASK
    if meta is not None and not direct:
        if (meta.get('cloud') is not True or meta.get('plan') is not True or meta.get('id')!='coordinator'
                or 'autonomy' not in meta or progress.get('stage','join')!='join'
                or type(parents) is not list or not 1<=len(parents)<=2 or len(parents)+1!=meta['total']):
            return TASK
        # join_checked can fall back to concatenated worker reports, including tool evidence.
        for parent in parents:
            if type(parent) is not str:
                return TASK
            row = db.execute('''SELECT a.progress,s.metadata FROM agent_jobs a JOIN assignments s ON s.job=a.id
                WHERE a.id=? AND a.status='done' AND NOT EXISTS (SELECT 1 FROM telegram_jobs WHERE job=a.id)''',
                (parent,)).fetchone()
            if not row or _object(row[1]).get('chain')!=meta.get('chain') or not _plain(_object(row[0])):
                return TASK
    elif meta is None and (parents!=[] or 'stage' in progress or 'role' in task):
        return TASK
    answer = progress.get('answer')
    if not isinstance(answer,str) or not answer.strip() or '\x00' in answer:
        return TASK
    return _clip('Задача выполнена.\n'+answer.strip(),LIMIT)


def task(db,marker,details,*,included=None):
    latest = delivery.task_marker(db)
    rows = db.execute('''SELECT t.id,a.task,a.progress,a.parents,s.metadata,t.job
        FROM telegram_tasks t JOIN agent_jobs a ON a.id=t.job LEFT JOIN assignments s ON s.job=a.id
        WHERE t.id>? AND t.id<=? AND a.status='done' AND a.unread=1 AND a.error IS NULL
        AND NOT EXISTS (SELECT 1 FROM telegram_jobs g WHERE g.job=a.id)
        ORDER BY t.id''',(marker,latest))
    for key,job,progress,parents,metadata,job_id in rows:
        meta = None
        if metadata is not None:
            try:
                meta = _object(metadata)
                if (type(meta.get('position')) is not int or type(meta.get('total')) is not int
                        or meta['position']!=meta['total'] or not meta.get('chain')):
                    continue
                if 'autonomy' in meta:
                    row = db.execute('SELECT settings FROM chat_policy WHERE id=1').fetchone()
                    if not row or type(meta['autonomy']) is not int or _object(row[0]).get('revision')!=meta['autonomy']:
                        continue
            except (TypeError,ValueError,RecursionError):
                continue
        if included is not None:included.append(job_id)
        if details is not True:
            return latest,TASK
        try:
            return key,_answer(db,_object(job),_object(progress),meta,parents)
        except (TypeError,ValueError,RecursionError):
            return key,TASK
    return latest,None
