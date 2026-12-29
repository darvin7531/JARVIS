"""Owner policy for saved chats. Only the gateway may bind a job to a revision."""
import json

from extensions import require
from project_tools import READS
from sessions import deliver


DEFAULT = dict(revision=0,mode='standard',specialists=False,replan=False,limit=3,
               reads=[],binding=None,project=None)
MEMORY = dict(builtin='memory',host='web')


def destination(config):
    if config['configured'] and config['kind']=='local' and config['allow_public'] and not config['blocked']:
        return dict(base_url=config['base_url'],models=config['models'])


def valid_query(term):
    return (term.isprintable() and '*' not in term and len(term.encode())<=256
            and any(c.isalnum() for c in term))


def permits(policy, item):
    return item==MEMORY or (item.get('project')==policy['project'] and item.get('tool') in policy['reads'])


def automatic_read(policy, item, args, events):
    if not permits(policy,item) or sum(e['auto'] for e in events)>=policy['limit']:
        return False
    if item==MEMORY or item.get('tool')=='file_search':
        return valid_query(args['query'])
    return True  # Project.review and the isolated worker enforce paths and operation schemas.


class Autonomy:
    def __init__(self,db,project):
        self.db = db
        self.project = project
        db.execute('CREATE TABLE IF NOT EXISTS chat_policy (id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL)')
        row = db.execute('SELECT settings FROM chat_policy WHERE id=1').fetchone()
        self.saved = json.loads(row[0]) if row else DEFAULT

    def stale(self,config):
        p = self.saved
        return p['mode']=='independent' and (p['binding']!=destination(config) or
                bool(p['reads'] and p['project']!=self.project.policy['revision']))

    def describe(self,config):
        available = sorted(c['item']['tool'] for c in self.project.choices() if c['item']['tool'] in READS)
        public = {k:v for k,v in self.saved.items() if k!='project'}
        return dict(public,current=destination(config),available=available,stale=self.stale(config))

    def save(self,data,config,jobs):
        require(set(data)=={'revision','mode','specialists','limit','reads','replan','current'}
                and type(data['revision']) is int and data['mode'] in ('standard','review','independent')
                and type(data['specialists']) is bool and type(data['replan']) is bool
                and type(data['limit']) is int and 1<=data['limit']<=8,'invalid_request')
        info = self.describe(config)
        require(data['revision']==info['revision'] and data['current']==info['current'],'stale_review')
        reads = data['reads']
        independent = data['mode']=='independent'
        require(type(reads) is list and all(type(name) is str and name in info['available'] for name in reads)
                and len(set(reads))==len(reads),'invalid_grant')
        require(info['current'] is not None if independent else
                not (reads or data['specialists'] or data['replan']),'invalid_grant')
        new = dict(data,revision=info['revision']+1,project=self.project.policy['revision'] if reads else None)
        binding = new.pop('current')
        new['binding'] = binding if independent else None
        if dict(new,revision=info['revision'])==self.saved:
            return info
        # Revocation and queue changes commit together. In-flight model calls settle once.
        with self.db:
            self.db.execute('INSERT OR REPLACE INTO chat_policy VALUES (1,?)',(json.dumps(new),))
            ids = [row[0] for row in self.db.execute("""
                SELECT job FROM assignments JOIN agent_jobs ON job=id
                WHERE json_extract(metadata,'$.autonomy') IS NOT NULL
                AND status IN ('queued','running','review','share','checkpoint')""")]
            for key in ids:
                self.db.execute("""UPDATE agent_jobs SET status='cancelled',revision=revision+1,
                    updated=unixepoch(),unread=1 WHERE id=? AND status!='running'""",(key,))
                self.db.execute("UPDATE agent_jobs SET phase='stopping' WHERE id=? AND status='running'",(key,))
                deliver(self.db,key)
        self.saved = new
        if jobs.current in ids and jobs.runner and jobs.runner.state:
            # Do not interrupt an admitted read; settle it without a further model call.
            jobs.runner.state['stopping'] = True
        jobs.wake.set()
        return self.describe(config)

    def scope(self,config,plan):
        p = self.saved
        if p['mode']=='review' or self.stale(config):
            return None
        if plan is not None:
            draft = plan['draft']
            if (p['mode']!='independent' or draft['query'] or draft['guide']
                    or (plan['workers'] and not p['specialists'])
                    or not all(permits(p,item) for item in plan['selected'])):
                return None
        return p

    def check(self,meta,config):
        require(meta['autonomy']==self.saved['revision'] and not self.stale(config),'stale_review')
        return self.saved
