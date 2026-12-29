"""Owner-defined specialists. Assignments are immutable snapshots on ordinary R22 jobs."""
import json
import re
import secrets
import time

from extensions import require
from team import TIERS, text, turn


FIELDS = {'role','instructions','tier','max_output','capacity','steps','host'}
REFERENCE = {'id','revision'}


def current(item, ref):
    require(item and type(ref['revision']) is int and ref['revision']==item['revision'], 'stale_review')


class Specialists:
    def __init__(self, db):
        self.db = db
        db.executescript("""
            CREATE TABLE IF NOT EXISTS specialists(
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, settings TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS assignments(
                job TEXT PRIMARY KEY REFERENCES agent_jobs(id) ON DELETE CASCADE,
                specialist TEXT NOT NULL, metadata TEXT NOT NULL, brief TEXT NOT NULL);
        """)

    def profiles(self):
        active = dict(self.db.execute("""SELECT specialist,count(*) FROM assignments
            JOIN agent_jobs ON job=id WHERE status IN ('queued','running','review','share','checkpoint')
            GROUP BY specialist"""))
        return [dict(json.loads(settings),id=key,revision=rev,active=active.get(key,0))
                for key,rev,settings in self.db.execute('SELECT * FROM specialists ORDER BY rowid')]

    def edit(self, data, delete):
        fields = set(data)
        require(fields==REFERENCE if delete else fields in (FIELDS,FIELDS|REFERENCE), 'invalid_profile')
        profiles = self.profiles()
        if 'id' in data:
            profile = next((p for p in profiles if p['id']==data['id']),None)
            current(profile,data)
            require(not profile['active'],'profile_busy')
            key, rev = profile['id'], profile['revision']+1
        else:
            require(len(profiles)<16,'profile_limit')
            key, rev = secrets.token_urlsafe(18), 1
        if delete:
            with self.db:
                self.db.execute('DELETE FROM specialists WHERE id=?',(key,))
            return True
        settings = {k:data[k] for k in FIELDS}
        role = settings['role']
        require(type(role) is str and role.strip() and len(role.encode())<=80 and role.isprintable()
                and type(data['instructions']) is str and data['instructions'].strip()
                and len(data['instructions'].encode())<=2048 and data['tier'] in TIERS
                and type(data['host']) is str and re.fullmatch(r'[a-zA-Z0-9._-]{0,128}',data['host']),
                'invalid_profile')
        for field, limit in [('max_output',32768),('capacity',16),('steps',8)]:
            require(type(data[field]) is int and 1<=data[field]<=limit,'invalid_profile')
        settings['role'] = role.strip()
        require(not any(p['id']!=key and p['role'].casefold()==settings['role'].casefold() for p in profiles),
                'profile_duplicate')
        with self.db:
            self.db.execute("""INSERT INTO specialists VALUES (?,?,?) ON CONFLICT(id) DO UPDATE
                SET revision=excluded.revision,settings=excluded.settings""", (key,rev,json.dumps(settings)))
        return dict(settings,id=key,revision=rev,active=0)

    def prepare(self, data, config, get):
        require(set(data)=={'class','background','goal','source','route'} and data['class']=='public'
                and data['background'] is True,'invalid_background')
        require(config['configured'] and config['kind']=='local' and config['allow_public']
                and not config['blocked'],'invalid_provider')
        goal = text(data['goal'],4096)
        source, route = data['source'], data['route']
        require(type(route) is list and 1<=len(route)<=6,'invalid_route')
        parents = []
        if source is not None:
            require(type(source) is dict and set(source)==REFERENCE|{'text'},'invalid_handoff')
            previous = get(source['id'])
            current(previous,source)
            require(previous['status']=='done','invalid_handoff')
            text(source['text'],8192)
            parents.append(source['id'])
        profiles = {p['id']:p for p in self.profiles()}
        chain, now = secrets.token_urlsafe(18), int(time.time())
        entries = []
        seen = set()
        for position, ref in enumerate(route,1):
            require(type(ref) is dict and set(ref)==REFERENCE|{'destination'} and type(ref['id']) is str
                    and ref['id'] not in seen,'invalid_route')
            seen.add(ref['id'])
            profile = profiles.get(ref['id'])
            current(profile,ref)
            require(profile['active']<profile['capacity'],'profile_full')
            require(profile['max_output']<=config['max_output'],'invalid_profile')
            call = turn(config,profile['tier'],profile['max_output'],goal)
            require(call['destination']==ref['destination'],'provider_changed')
            host = profile['host']
            task = dict(goal=goal,tier=profile['tier'],max_output=profile['max_output'],
                        destination=call['destination'],selected=[dict(builtin='memory',host=host)] if host else [],
                        steps=profile['steps'] if host else 0,grants=[])
            task['class'] = 'public'
            metadata = dict(id=profile['id'],role=profile['role'],chain=chain,position=position,total=len(route))
            brief = dict(instructions=profile['instructions'],source=source if position==1 else None)
            key = secrets.token_urlsafe(18)
            entries.append((key,task,now,parents,(metadata,brief)))
            parents = [key]
        return entries

    def attach(self, key, metadata, brief):
        self.db.execute('INSERT INTO assignments VALUES (?,?,?,?)',
                        (key,metadata['id'],json.dumps(metadata),json.dumps(brief)))

    def details(self, row, get):
        assignment = self.db.execute('SELECT metadata,brief FROM assignments WHERE job=?',(row['id'],)).fetchone()
        if not assignment:
            return {'specialist':None}
        metadata, brief = map(json.loads,assignment)
        if metadata.get('plan'):
            return dict(specialist=metadata,brief=brief)
        if metadata['position']>1:
            previous = get(json.loads(row['parents'])[0])
            if previous['status']=='done':
                brief['source'] = dict(id=previous['id'],revision=previous['revision'],
                                       text=json.loads(previous['progress'])['answer'])
        return dict(specialist=metadata,brief=brief)
