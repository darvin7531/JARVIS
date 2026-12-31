"""Telegram is a private transport for the existing saved-cloud queue, not a second agent."""
import asyncio
import json
import secrets
import time

import cloud_chat
from extensions import require
from owner import atomic
import telegram_api as api
import telegram_delivery as delivery
from telegram_pair import Pairing, private_text


class Telegram:
    def __init__(self,state,sessions,jobs,core):
        self.sessions, self.jobs, self.core = sessions, jobs, core
        self.db = sessions.db
        self.file = state/'telegram-token.json'
        self.pair = Pairing()
        self.tasks = []
        self.started = False
        self.error = None
        self.db.execute("""CREATE TABLE IF NOT EXISTS telegram_channel(
            id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL, offset INTEGER NOT NULL,
            room TEXT REFERENCES chats(id) ON DELETE SET NULL, marker INTEGER NOT NULL)""")
        if 'task_marker' not in {r[1] for r in self.db.execute('PRAGMA table_info(telegram_channel)')}:
            self.db.execute('ALTER TABLE telegram_channel ADD COLUMN task_marker INTEGER NOT NULL DEFAULT 0')
        self.db.execute("""CREATE TABLE IF NOT EXISTS telegram_jobs(
            job TEXT PRIMARY KEY REFERENCES agent_jobs(id) ON DELETE CASCADE,
            bot INTEGER NOT NULL, update_id INTEGER NOT NULL)""")
        delivery.init(self.db)
        row = self.db.execute('SELECT settings FROM telegram_channel').fetchone()
        self.settings = json.loads(row[0]) if row else dict(revision=secrets.token_urlsafe(18),
            bot=None,linked=None,destination=None,notices=False)
        self.settings.setdefault('tasks',False)
        self.token = None
        if self.settings['bot']:
            try:
                secret = json.loads(self.file.read_bytes())
                if secret['bot']==self.settings['bot']['id']:
                    self.token = secret['token']
            except (OSError,ValueError,TypeError,KeyError):
                pass
            if not self.token:
                self.error = 'telegram_token'

    def status(self,config=None):
        s = self.settings
        current = None
        ready = False
        if config and config.get('kind') in ('openai','anthropic') and config.get('configured'):
            current = dict(kind=config['kind'],base_url=config['base_url'],model=config['models']['t2'])
            policy = self.jobs.autonomy
            ready = bool((not s['destination'] or s['destination']==current) and current['model']
                         and policy.saved['mode']=='independent' and not policy.stale(config)
                         and config['allow_public'] and config['has_key'] and not config['blocked'])
        link = s['linked']
        return dict(bot=s['bot'],revision=s['revision'],candidate=self.pair.candidate(),
                    linked=dict(user=link['user'],name=link['name']) if link else None,
                    enabled=bool(s['destination']),notices=s['notices'],current=current,
                    tasks=s['tasks'],ready=ready,error=self.error)

    def change(self,**changes):
        old = self.settings
        new = dict(old,**changes,revision=secrets.token_urlsafe(18))
        reset = new['linked']!=old['linked'] or new['destination']!=old['destination']
        ids = []
        with self.db:
            if reset:
                ids = [row[0] for row in self.db.execute("""SELECT value FROM chat_work w JOIN telegram_outbox o
                    ON o.chat=w.chat AND o.seq=w.seq, json_each(w.jobs)""")]
                self.jobs.cancel_pending(ids)
                delivery.clear(self.db)
            if old['bot']!=new['bot']:
                self.db.execute('DELETE FROM telegram_channel')
            self.db.execute('INSERT INTO telegram_channel(id,settings,offset,room,marker) VALUES(1,?,0,NULL,?) '
                            'ON CONFLICT(id) DO UPDATE SET settings=excluded.settings',
                            (json.dumps(new),delivery.notice_marker(self.db)))
            if new['linked']!=old['linked']:
                self.db.execute('UPDATE telegram_channel SET room=NULL')
            if new['notices']!=old['notices']:
                self.db.execute('UPDATE telegram_channel SET marker=?',(delivery.notice_marker(self.db),))
            if new['tasks']!=old['tasks']:
                self.db.execute('UPDATE telegram_channel SET task_marker=?',(delivery.task_marker(self.db),))
        self.settings = new
        self.error = None
        if self.jobs.current in ids and self.jobs.runner and self.jobs.runner.state:
            self.jobs.runner.stop()
        if ids:
            self.jobs.wake.set()
        self.restart()

    async def handle(self,op,data,core,authorized=lambda:True):
        s = self.settings
        if op=='telegram.status':
            require(not data,'invalid_request')
            try:
                return self.status(await core('provider',{}))
            except ValueError:
                return self.status()
        require(data.get('revision')==s['revision'],'stale_review')
        fields = set(data)-{'revision'}
        if op in ('telegram.disconnect','telegram.unlink'):
            require(not fields,'invalid_request')
            self.pair.clear()
            self.change(bot=None if op=='telegram.disconnect' else s['bot'],linked=None,
                        destination=None,notices=False,tasks=False)
            if op=='telegram.disconnect':
                self.token = None
                self.file.unlink(missing_ok=True)
            return self.status()
        if op=='telegram.save':
            tasks = data.get('tasks',s['tasks'])
            require(s['linked'] and self.token and fields-{'tasks'}=={'enabled','notices','current'}
                    and type(data['enabled']) is bool and type(data['notices']) is bool
                    and type(tasks) is bool,'invalid_request')
            # Revocation must not depend on network permission or a healthy provider.
            if not data['enabled'] and (not data['notices'] or s['notices']) and (not tasks or s['tasks']):
                self.change(destination=None,notices=data['notices'],tasks=tasks)
                return await self.handle('telegram.status',{},core)
        config = await core('provider',{})
        require(await core('panel.online',{}),'local_only')
        require(s is self.settings and authorized(),'stale_review')
        if op=='telegram.connect':
            require(not s['bot'] and fields=={'token'},'stale_review')
            token = data['token']
            bot = await api.identify(token)
            require(await core('panel.online',{}),'local_only')
            require(s is self.settings and authorized(),'stale_review')
            atomic(self.file,dict(token=token,bot=bot['id']))
            self.token = token
            self.change(bot=bot)
        elif op=='telegram.begin':
            require(self.token and not fields and not s['linked'],'stale_review')
            link = self.pair.begin(s['bot']['username'])
            self.change()
            return dict(self.status(config),link=link)
        elif op=='telegram.confirm':
            require(self.token and not s['linked'] and fields=={'request'},'stale_review')
            self.change(linked=self.pair.confirm(data['request']))
        elif op=='telegram.save':
            status = self.status(config)
            dest = None
            if data['enabled']:
                require(status['ready'] and status['current']==data['current'],'stale_review')
                dest = status['current']
            since = s['since'] if dest and dest==s['destination'] else int(time.time())
            self.change(destination=dest,notices=data['notices'],tasks=tasks,since=since)
        else:
            raise ValueError('invalid_request')
        return self.status(config)

    def channel(self):
        return self.db.execute('SELECT offset,room,marker,task_marker FROM telegram_channel').fetchone()

    async def receive(self,update):
        s = self.settings
        uid = update.get('update_id')
        channel = self.channel()
        if type(uid) is not int or not channel or uid<channel['offset'] or uid>=2**63-1:
            return
        def advance():
            self.db.execute('UPDATE telegram_channel SET offset=?',(uid+1,))
        message = update.get('message')
        link = s['linked']
        source = private_text(message) if isinstance(message,dict) else None
        if not link and source and self.token:
            self.pair.claim(message)
        if (not source or not link or source[:2]!=(link['user'],link['chat']) or not s['destination']
                or source[2].lstrip().startswith('/') or type(message.get('date')) is not int
                or message['date']<s['since'] or self.db.execute(
                    'SELECT 1 FROM telegram_jobs WHERE bot=? AND update_id=? LIMIT 1',
                    (s['bot']['id'],uid)).fetchone()):
            with self.db:
                advance()
            return
        room = channel['room']
        data = dict(text=source[2],tier='t2',selected=cloud_chat.PUBLIC_TOOLS,background=True,
                    destination=s['destination'],revision=self.jobs.autonomy.saved['revision'],
                    session=dict(id=room,revision=self.sessions.get(room)['revision'] if room else 0,context=False))
        data['class'] = 'public'

        def commit(chat,seq):
            require(s is self.settings and self.channel()['offset']<=uid,'stale_review')
            if room is None:
                self.db.execute("UPDATE chats SET title='Telegram' WHERE id=?",(chat,))
                self.db.execute('UPDATE telegram_channel SET room=?',(chat,))
            self.db.execute("""INSERT INTO telegram_jobs(job,bot,update_id)
                SELECT value,?,? FROM chat_work w,json_each(w.jobs) WHERE w.chat=? AND w.seq=?""",
                (s['bot']['id'],uid,chat,seq))
            delivery.track(self.db,chat,seq)
            advance()

        async def checked(op,args):
            result = await self.core(op,args)
            require(s is self.settings,'stale_review')
            return result

        try:
            require(await checked('panel.online',{}),'local_only')
            await cloud_chat.enqueue(self.jobs,self.sessions,checked,data,on_turn=commit)
        except ValueError as exc:
            if s is not self.settings or self.channel()['offset']>uid:
                return
            if str(exc) in ('local_only','core_unavailable'):
                raise
            with self.db:
                advance()
            text = ('Дождитесь завершения предыдущего задания в JARVIS.' if str(exc)=='busy' else
                    'Запрос не принят. Проверьте настройки и очередь в JARVIS.')
            if await self.core('panel.online',{}) and s is self.settings:
                await api.send(self.token,link['chat'],text)

    async def flush(self):
        s = self.settings
        if not s['linked']:
            return
        channel = self.channel()
        marker = delivery.notice_marker(self.db) if s['notices'] else channel['marker']
        pending = s['destination'] and self.db.execute('SELECT 1 FROM telegram_outbox LIMIT 1').fetchone()
        tasks = s['tasks'] and delivery.task_marker(self.db)!=channel['task_marker']
        if not pending and not tasks and marker==channel['marker']:
            return
        require(await self.core('panel.online',{}),'local_only')
        if s is not self.settings:
            return
        with self.db:
            text = delivery.claim(self.db) if pending else None
            if not text and s['notices']:
                marker,notice = delivery.new_notices(self.db,channel['marker'])
                self.db.execute('UPDATE telegram_channel SET marker=?',(marker,))
                if notice:
                    text = 'Новое уведомление в JARVIS. Откройте панель, чтобы посмотреть.'
            if not text and tasks:
                marker,done = delivery.new_tasks(self.db,channel['task_marker'])
                self.db.execute('UPDATE telegram_channel SET task_marker=?',(marker,))
                if done:
                    text = 'Задача выполнена. Результат доступен в панели JARVIS.'
        if text:
            await api.send(self.token,s['linked']['chat'],text)

    async def loop(self,poll):
        delay = 1
        while True:
            try:
                if poll:
                    require(await self.core('panel.online',{}),'local_only')
                    updates = await api.updates(self.token,self.channel()['offset'])
                    for update in updates:
                        await self.receive(update)
                else:
                    await self.flush()
                delay = 1
                await asyncio.sleep(.35 if poll else 1)
            except Exception as exc:
                # Never expose remote diagnostics or the Bot API request path.
                self.error = str(exc) if isinstance(exc,ValueError) and str(exc) in (
                    'telegram_webhook','telegram_token','local_only','telegram_rejected') else 'telegram_unavailable'
                await asyncio.sleep(delay)
                delay = min(delay*2,60)

    def restart(self):
        for task in self.tasks:
            task.cancel()
        self.tasks = []
        if self.started and self.token and self.settings['bot']:
            self.tasks.append(asyncio.create_task(self.loop(True)))
            if self.settings['linked']:
                self.tasks.append(asyncio.create_task(self.loop(False)))

    async def start(self,app):
        self.started = True
        self.restart()

    async def close(self,app):
        self.started = False
        tasks = self.tasks
        self.restart()
        await asyncio.gather(*tasks,return_exceptions=True)
