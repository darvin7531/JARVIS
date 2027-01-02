"""Telegram is a private transport for the existing saved-cloud queue, not a second agent."""
import asyncio
import json
import secrets
import time
from typing import NamedTuple

import cloud_chat
import chat_news
import web_discovery as web
import focus
import search_context
import price_watch
import owner_commands as commands
from extensions import require
from owner import atomic
from panel_delivery import PanelDelivery
import telegram_feedback as feedback
import telegram_thread as thread
import telegram_api as api
import telegram_delivery as delivery
from telegram_pair import Pairing, private_text


class SearchPrompt(NamedTuple):
    expires: float
    offset: int
    city_scope: tuple | None
    text: str
    selection: dict
    lookup: tuple | None
    message_id: int
    body: str
    price: tuple | None = None


class Telegram:
    def __init__(self,state,sessions,jobs,core):
        self.sessions, self.jobs, self.core = sessions, jobs, core
        self.db = sessions.db
        self.file = state/'telegram-token.json'
        self.search_review = None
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
        thread.init(self.db)
        self.panel = PanelDelivery(self)
        row = self.db.execute('SELECT settings FROM telegram_channel').fetchone()
        self.settings = json.loads(row[0]) if row else dict(revision=secrets.token_urlsafe(18),
            bot=None,linked=None,destination=None,notices=False)
        for key in ('tasks','notice_text','task_text','replies','feedback'):
            self.settings.setdefault(key,False)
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
                    deliveries=delivery.history(self.db) if link else [],
                    linked=dict(user=link['user'],name=link['name']) if link else None,
                    enabled=bool(s['destination']),notices=s['notices'],current=current,
                    tasks=s['tasks'],ready=ready,error=self.error,replies=s['replies'],
                    notice_text=s['notice_text'],task_text=s['task_text'],feedback=s['feedback'])

    def change(self,**changes):
        old = self.settings
        new = dict(old,**changes,revision=secrets.token_urlsafe(18))
        reset = new['linked']!=old['linked'] or new['destination']!=old['destination']
        ids = []
        with self.db:
            if reset:
                self.db.execute('DELETE FROM search_context WHERE channel=1')
                price_watch.pause_telegram(self.db)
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
                self.db.execute('DELETE FROM telegram_attempts')
                self.db.execute('UPDATE telegram_channel SET room=NULL')
            if new['notices']!=old['notices'] or (new['notice_text'] and not old['notice_text']):
                self.db.execute('UPDATE telegram_channel SET marker=?',(delivery.notice_marker(self.db),))
            if new['tasks']!=old['tasks'] or (new['task_text'] and not old['task_text']):
                self.db.execute('UPDATE telegram_channel SET task_marker=?',(delivery.task_marker(self.db),))
            if reset or any(new[k]!=old[k] for k in ('replies','notices','tasks','notice_text','task_text','feedback')):
                thread.clear(self.db)
        self.panel.offer = None
        self.search_review = None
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
                        destination=None,notices=False,tasks=False,replies=False,notice_text=False,task_text=False,feedback=False)
            if op=='telegram.disconnect':
                self.token = None
                self.file.unlink(missing_ok=True)
            return self.status()
        if op=='telegram.save':
            tasks = data.get('tasks',s['tasks'])
            options = {k:data.get(k,False) for k in ('notice_text','task_text','replies','feedback')}
            require(s['linked'] and self.token and fields-{'tasks',*options}=={'enabled','notices','current'}
                    and all(type(value) is bool for value in (data['enabled'],data['notices'],tasks,*options.values()))
                    and (not options['notice_text'] or data['notices'])
                    and (not options['task_text'] or tasks)
                    and (not options['feedback'] or options['notice_text'])
                    and (not options['replies'] or data['enabled']),'invalid_request')
            # Revocation must not depend on network permission or a healthy provider.
            if (not data['enabled'] and (not data['notices'] or s['notices']) and (not tasks or s['tasks'])
                    and all(not value or s[k] for k,value in options.items())):
                self.change(destination=None,notices=data['notices'],tasks=tasks,**options)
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
            self.change(destination=dest,notices=data['notices'],tasks=tasks,since=since,**options)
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
        quote = None
        prompt_reply = False
        review = self.search_review
        if review and (review.expires < time.monotonic() or review.offset != channel['offset']):
            review = None
        if (link and (s['replies'] or s['feedback']) and isinstance(message,dict) and 'reply_to_message' in message
                and isinstance(message.get('from'),dict) and message['from'].get('id')==link['user']
                and isinstance(message.get('chat'),dict) and message['chat'].get('id')==link['chat']):
            target = thread.target_message(message,s['bot']['id']) if s['replies'] and review else None
            if target and target[1:]==(review.message_id,review.body.encode()):
                source,prompt_reply = target[0],True
            else:
                answer = thread.reply(self.db,message,s['bot']['id'])
                if answer:
                    source,quote = answer[:3],answer[3]
        if not link and source and self.token:
            self.pair.claim(message)
        choice = feedback.action(source[2]) if quote else None
        if (not source or not link or source[:2]!=(link['user'],link['chat'])
                or (not choice and (not s['destination'] or (quote and not s['replies'])))
                or source[2].lstrip().startswith('/') or type(message.get('date')) is not int
                or message['date']<s['since'] or self.db.execute(
                    'SELECT 1 FROM telegram_jobs WHERE bot=? AND update_id=? LIMIT 1',
                    (s['bot']['id'],uid)).fetchone()):
            with self.db:
                advance()
            return
        if choice:
            # Never reinterpret a refused local command as a paid question.
            if not s['feedback']:
                with self.db:
                    advance()
                return
            require(await self.core('panel.online',{}),'local_only')
            if s is not self.settings or self.channel()['offset']>uid:
                return
            ids = thread.notice_ids(self.db,message,s['bot']['id'])
            if not ids:
                with self.db:
                    advance()
                return
            try:
                mid = message['reply_to_message']['message_id']
                text = feedback.apply(self.jobs.watches,mid,ids,choice,advance)
            except ValueError:
                with self.db:
                    advance()
                text = feedback.REVIEW
            await api.send(self.token,link['chat'],text)
            return
        room = channel['room']
        data = dict(text=source[2],tier='t2',selected=cloud_chat.public_tools(self.db),background=True,
                    destination=s['destination'],revision=self.jobs.autonomy.saved['revision'],
                    session=dict(id=room,revision=self.sessions.get(room)['revision'] if room else 0,context=False))
        data['class'] = 'public'

        def bind(chat):
            require(s is self.settings and self.channel()['room']==room,'stale_review')
            if chat!=room:
                title='Telegram'
                if room:
                    self.sessions.get(room,data['session']['revision'])
                    row=self.db.execute('SELECT part FROM chat_parts WHERE chat=?',(room,)).fetchone()
                    number=(row[0] if row else 1)+1
                    self.db.execute('INSERT INTO chat_parts VALUES(?,?,?)',(chat,room,number))
                    title=f'Telegram · часть {number}'
                self.db.execute('UPDATE chats SET title=? WHERE id=?',(title,chat))
                self.db.execute('UPDATE telegram_channel SET room=?',(chat,))

        def commit(chat,seq):
            require(self.channel()['offset']<=uid,'stale_review')
            bind(chat)
            self.db.execute("""INSERT INTO telegram_jobs(job,bot,update_id)
                SELECT value,?,? FROM chat_work w,json_each(w.jobs) WHERE w.chat=? AND w.seq=?""",
                (s['bot']['id'],uid,chat,seq))
            delivery.track(self.db,chat,seq)
            advance()

        async def checked(op,args):
            require(s is self.settings,'stale_review')
            result = await self.core(op,args)
            require(s is self.settings,'stale_review')
            return result

        try:
            require(await checked('panel.online',{}),'local_only')
            text=source[2].strip()
            if review and (review is not self.search_review or review.expires < time.monotonic()):
                review=None
            self.search_review=None
            confirm=not quote and text.casefold()=='подтверждаю поиск'
            selection=data['session']
            if review and review.selection!=selection:review=None
            kind,value=(None,None) if quote or confirm else commands.route(text,self.sessions,selection,channel=1,
                follow=review.city_scope if review else None,confirming=bool(review and review.lookup))
            price_confirm=text.casefold()==price_watch.CONFIRM.casefold()
            if not quote and (kind=='price_watch' or price_confirm or (review and review.price and
                    text.casefold() in ('да','ок','подтверждаю','нет','отмена','не надо'))):
                approved=None
                if price_confirm and review and review.price:
                    config=await checked('provider',{})
                    require(self.status(config)['ready'] and review.expires>=time.monotonic(),'stale_review')
                    result=price_watch.apply(self.jobs,self.sessions,review.price,config,commit)
                    if 'session' in result:return
                    answer=result['reply']
                elif kind=='price_watch':
                    approved=price_watch.review(self.jobs,self.sessions,selection,text,1)
                    answer=price_watch.MISSING
                    if approved:
                        answer=price_watch.preview(approved[2])
                        if not s['notices']:answer+='\nУведомления Telegram выключены. Результат будет в панели.'
                        answer+=f'\nДля запуска напишите «{price_watch.CONFIRM}».'
                else:answer='Наблюдение не включено. Повторите поручение, чтобы получить новое подтверждение.'
                require(self.channel()['offset']<=uid,'stale_review')
                with self.db:advance()
                mid=await api.send(self.token,link['chat'],answer)
                if approved and s is self.settings and self.channel()['offset']==uid+1:
                    self.search_review=SearchPrompt(time.monotonic()+300,uid+1,None,text,selection,None,mid,answer,approved)
                return
            if prompt_reply and (not review or (not kind and not confirm)):
                kind,value='reply','Поиск не запущен. Повторите запрос отдельным сообщением.'
                confirm=False
            if kind=='comparison':
                search_context.save_comparison(self.sessions,selection,text,value,commit)
                return
            if kind or confirm:
                pending=None
                prompt=review.text if review and (confirm or kind=='retry') else text
                # Local replies still require an enabled, paired channel and Core networking.
                if kind not in ('transform','reply','limits','tasks','queue'):
                    config = await checked('provider',{})
                    require(self.status(config)['ready'],'stale_review')
                require(self.channel()['offset']<=uid,'stale_review')
                if kind not in ('search','retry') and not confirm:search_context.clear(self.db,selection,1)
                if kind!='news' or value[0] in ('news','sources','filtered','saved','refresh'):
                    # No chat transcript, tool output or quote goes to a model for a headline lookup.
                    def claim():
                        require(s is self.settings and self.channel()['offset']<=uid,'stale_review')
                        with self.db:
                            advance()
                    if kind=='reply':
                        answer=value
                    elif kind=='retry':
                        answer=review.body
                        pending=(review.expires,None,review.lookup)
                    elif kind=='limits':
                        answer=await commands.limits(checked)
                    elif kind in ('queue','tasks'):
                        answer='Задачи и очередь доступны в личной панели JARVIS.'
                    elif kind=='transform':
                        answer = commands.run([value[0]],value[1])
                        if len(answer)>4000:answer='Результат слишком большой для Telegram. Повторите в панели.'
                    elif kind in ('search','city') or confirm:
                        lookup=review.lookup if confirm and review and review.expires>=time.monotonic() else None
                        if confirm:
                            answer='Запрос устарел. Повторите поиск.'
                        else:
                            query=value
                            _,city,host=query
                            if city and host=='wttr.in' and (kind=='city' or web.FORECAST.search(query[0])):
                                answer='Для wttr.in укажите город и текущую погоду одним сообщением.'
                            elif city and host=='wttr.in':
                                lookup=('weather',city,None)
                            elif city and not host and not focus.get(self.db)['endpoint']:
                                answer='Для разовой проверки отправьте «Погода в Казани через wttr.in» со своим городом. Сайт получит название города.'
                            else:
                                answer,lookup=web.preview(self.db,query)
                                if city=='' or (lookup and (kind=='city' or not web.automatic(self.db,query[0]))):
                                    pending=(time.monotonic()+300,commands.city_scope(query) if city=='' else None,lookup)
                                    if lookup:answer+=' Для разового доступа ответьте «Подтверждаю поиск».'
                                    lookup=None
                        if lookup:
                            commands.queue_lookup(self.jobs,self.sessions,selection,prompt,lookup,checked,
                                                  on_turn=commit,automatic=not confirm and lookup[0]=='search')
                            return
                    else:
                        answer = await chat_news.respond(value,self.jobs,checked,config,claim=claim)
                    if s is self.settings and await checked('panel.online',{}):
                        if self.channel()['offset']<=uid:
                            claim()
                        mid=await api.send(self.token,link['chat'],answer)
                        if pending and s is self.settings and self.channel()['offset']==uid+1:
                            expires,scope,lookup=pending
                            self.search_review=SearchPrompt(expires,uid+1,scope,prompt,selection,lookup,mid,answer)
                    return
                answer = await chat_news.respond(value,self.jobs,checked,config)
                local = dict(data,destination=dict(model='JARVIS'))
                save = self.sessions.begin(local,data['session'],telegram=True)
                save(answer,0,on_turn=commit,plain=False)
                return
            await cloud_chat.enqueue(self.jobs,self.sessions,checked,data,on_turn=commit,quote=quote)
        except ValueError as exc:
            if s is not self.settings or self.channel()['offset']>uid:
                return
            if str(exc)=='segment_pending':
                # Leave this update and the rest of the batch unacknowledged until the last turn settles.
                self.search_review=review
                return False
            if str(exc) in ('local_only','core_unavailable'):
                raise
            with self.db:
                advance()
            text = ('Общее хранилище чатов заполнено. Освободите место в панели и повторите вопрос.'
                    if str(exc)=='sessions_full' else
                    'Дождитесь завершения предыдущего задания в JARVIS.' if str(exc)=='busy' else
                    'Запрос не принят. Проверьте настройки и очередь в JARVIS.')
            if await self.core('panel.online',{}) and s is self.settings:
                await api.send(self.token,link['chat'],text)

    async def send_saved(self,key,text):
        outcome='unknown'
        try:
            mid=await api.send(self.token,self.settings['linked']['chat'],text)
            outcome='accepted'
            return mid
        except ValueError as exc:
            if str(exc) in ('telegram_rejected','telegram_token'):outcome='rejected'
            raise
        finally:
            if outcome!='unknown':
                with self.db:
                    self.db.execute('UPDATE telegram_attempts SET status=? WHERE id=?',(outcome,key))

    async def flush(self):
        s = self.settings
        if not s['linked']:
            return
        pending = s['destination'] and self.db.execute('SELECT 1 FROM telegram_outbox LIMIT 1').fetchone()
        if not pending and (self.panel.active() or not self.panel.pending()):
            return
        require(await self.core('panel.online',{}),'local_only')
        if s is not self.settings:
            return
        notices = []
        with self.db:
            item = delivery.claim(self.db) if pending else None
            if not item and not self.panel.active():
                item = self.panel.next(included=notices if s['feedback'] else None)
        if item:
            key,text=item
            revision = feedback.revision(self.db,notices) if notices else None
            # Do not let a quoted page become model input through a Telegram reply.
            private=self.db.execute("""SELECT 1 FROM telegram_attempts JOIN turns USING(chat,seq)
                WHERE id=? AND model='JARVIS / web_search' """,(key,)).fetchone()
            message_id = await self.send_saved(key,text)
            if not private and s is self.settings and (s['replies'] or notices):
                with self.db:
                    thread.remember(self.db,message_id,text,notices=notices,revision=revision)

    async def loop(self,poll):
        delay = 1
        while True:
            try:
                if poll:
                    require(await self.core('panel.online',{}),'local_only')
                    updates = await api.updates(self.token,self.channel()['offset'])
                    for update in updates:
                        if await self.receive(update) is False:
                            await asyncio.sleep(2)
                            break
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
