"""Move whole finished chains out of the working set, keeping job IDs and audit intact."""
from extensions import require


TERMINAL = ('done', 'cancelled', 'failed', 'blocked')
PAGE_SIZE = 24


def reserve(db, count):
    # Admission and chat creation share the same write transaction.
    if not db.in_transaction:
        db.execute('BEGIN IMMEDIATE')
    needed = db.execute('SELECT count(*) FROM agent_jobs WHERE archive=0').fetchone()[0] + count - 64
    if needed<=0:
        return
    linked = {row[0] for row in db.execute('SELECT value FROM chat_work,json_each(jobs)')}
    groups = {}
    for key,status,chain in db.execute("""SELECT id,status,json_extract(metadata,'$.chain') FROM agent_jobs j
            LEFT JOIN assignments ON job=id WHERE archive=0 ORDER BY j.rowid"""):
        groups.setdefault(chain or key,[]).append((key,status))
    page = db.execute('SELECT max(archive) FROM agent_jobs').fetchone()[0] or 1
    used = db.execute('SELECT count(*) FROM agent_jobs WHERE archive=?',(page,)).fetchone()[0]
    for group in groups.values():
        if any(status not in TERMINAL or key in linked for key,status in group):
            continue
        if used+len(group)>PAGE_SIZE:
            page += 1
            used = 0
        db.executemany('UPDATE agent_jobs SET archive=? WHERE id=?',[(page,key) for key,_ in group])
        used += len(group)
        needed -= len(group)
        if needed<=0:
            return
    raise ValueError('queue_full')


def archive(db, rows, data):
    page = data.get('page',0)
    require(set(data)<={'page'} and type(page) is int and 0<=page<2**63,'invalid_request')
    if not page:
        page = db.execute('SELECT max(archive) FROM agent_jobs WHERE archive>0').fetchone()[0]
    if not page:
        return dict(page=0,older=None,newer=None,items=[])
    older = db.execute('SELECT max(archive) FROM agent_jobs WHERE archive>0 AND archive<?',(page,)).fetchone()[0]
    newer = db.execute('SELECT min(archive) FROM agent_jobs WHERE archive>?',(page,)).fetchone()[0]
    return dict(page=page,older=older,newer=newer,items=rows(page))
