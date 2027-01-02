"""JARVIS single-owner gateway. Run behind HTTPS or through a loopback tunnel."""
import argparse
import asyncio
import fcntl
import json
import logging
import os
from pathlib import Path
import resource
import secrets
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import time
from urllib.parse import urlsplit

from aiohttp import web

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from owner import Owner, fail
import speech
import assistant
import cloud_chat
import guide
import history_pages
from extensions import Extensions, require
from team import Team
from agent import Agent
from sessions import Sessions
from telegram import Telegram
from jobs import Jobs, READ_ONLY

ENV = {'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8'}
MAX = 2_100_000
HEADERS = {
    'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer',
    'X-Content-Type-Options': 'nosniff', 'X-Frame-Options': 'DENY',
    'Permissions-Policy': 'camera=(),geolocation=(),microphone=(self)',
    'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; "
        "connect-src 'self'; media-src blob:; img-src 'self' data:; base-uri 'none'; "
        "form-action 'none'; frame-ancestors 'none'",
}


def private(path):
    st = path.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o077:
        raise SystemExit('Use a private state directory (0700) owned by this account.')


def cpu():
    with open('/proc/stat') as f:
        fields = list(map(int, f.readline().split()[1:9]))
    return sum(fields), sum(fields[3:5])


async def metrics(root):
    total, idle = cpu()
    disk = shutil.disk_usage(root)
    with open('/proc/meminfo') as f:
        mem = {p[0][:-1]: int(p[1]) * 1024 for p in map(str.split, f)}
    # The daemon may live in the network-isolated sibling container.
    proc = await asyncio.create_subprocess_exec(binary, 'client', '--socket', root / 'daemon.sock', 'ping',
        env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        active = await asyncio.wait_for(proc.wait(), 2) == 0
    except TimeoutError:
        proc.kill()
        await proc.wait()
        active = False
    await asyncio.sleep(.2)
    end, rest = cpu()
    return {'cpu': round(100 * (1 - (rest - idle) / max(1, end - total)), 1),
            'memory': [mem['MemTotal'] - mem['MemAvailable'], mem['MemTotal']],
            'disk': [disk.used, disk.total], 'daemon': active}


async def background_core(op, data):
    if op not in ('provider','panel.batch','panel.charge','panel.online','panel.node','ctl.notes','ctl.tasks','ctl.inbox'):
        raise ValueError('invalid_background')
    response = await invoke(None, op, data)
    result = json.loads(response.body)
    if 'error' in result:
        raise ValueError(result['error'])
    return result['ok']


async def invoke(request, op, data, review=None, save=None):
    payload = json.dumps({'op': op, 'data': data}, ensure_ascii=False).encode()
    if len(payload) > MAX:
        return fail('too_large', 413)
    proc = await asyncio.create_subprocess_exec(binary, 'panel-api', root, vault, cwd=state,
        env=ENV, start_new_session=True, limit=6_000_000, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    stream = None
    chunks = []
    try:
        async with asyncio.timeout(90):
            proc.stdin.write(payload)
            await proc.stdin.drain()
            proc.stdin.close()
            while True:
                line = await proc.stdout.readline()
                if not line:
                    raise ValueError()
                result = json.loads(line)
                if request is not None and not owner.authorized(request):
                    raise PermissionError()
                if 'delta' in result and op == 'chat':
                    if save:
                        chunks.append(result['delta'])
                    if stream is None:
                        stream = web.StreamResponse(headers={'Content-Type': 'application/x-ndjson'})
                        await stream.prepare(request)
                    await stream.write(line)
                    continue
                status = await proc.wait()
                if status != 0 and 'error' not in result:
                    raise ValueError()
                # Pending is workspace-wide. Check once per failed wave and keep successful turns.
                failures = []
                if op in ('chat', 'panel.batch'):
                    replies = result['ok'] if op == 'panel.batch' and 'ok' in result else [result]
                    failures = [r for r in replies if r.get('error') in ('budget_exhausted', 'provider_failed')]
                elif op == 'panel.charge' and result.get('ok') is False:
                    failures = [result]
                if failures:
                    health = json.loads((await invoke(request, 'ctl.system', {})).body)
                    if health.get('ok', {}).get('pending'):
                        for failure in failures:
                            failure.pop('ok', None)
                            failure['error'] = 'usage_pending'
                if review and 'proposal' in result.get('ok', {}):
                    proposal = result['ok'].pop('proposal')
                    result['ok'].update(await review(proposal,result['ok']['tokens']))
                elif save and 'ok' in result and chunks and not status:
                    # Persist only complete, accounted text. Proposals and partial deltas are not history.
                    reply = ''.join(chunks)
                    if reply.strip():
                        try:
                            result['ok']['session'] = save(reply,result['ok']['tokens'],
                                input_tokens=result['ok'].get('input_tokens'),estimated=result['ok'].get('estimated',False))
                        except (sqlite3.Error, ValueError, OSError):
                            result['ok']['unsaved'] = True
                if stream is None:
                    return web.json_response(result, status=400 if 'error' in result else 200)
                await stream.write((json.dumps(result)+'\n').encode())
                return stream
    except (TimeoutError, OSError, ValueError, PermissionError):
        if stream is None:
            return fail('core_unavailable', 502)
        await stream.write(b'{"error":"stream_interrupted"}\n')
        return stream
    finally:
        if proc.returncode is None:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            await proc.wait()


async def api(request):
    if (request.headers.get('Origin') != origin or request.headers.get('X-Panel') != '1'
            or request.content_type != 'application/json' or request.headers.get('Content-Encoding')):
        return fail()
    try:
        body = await request.json()
        if type(body) is not dict or set(body) - {'op', 'data'}:
            return fail('invalid_request', 400)
        op, data = body.get('op'), body.get('data', {})
        if type(op) is not str or type(data) is not dict:
            return fail('invalid_request', 400)
    except (ValueError, RecursionError):
        return fail('invalid_request', 400)
    if op in ('login', 'setup', 'logout', 'password', 'otp.begin', 'otp.enable', 'otp.disable'):
        session_id = owner.token
        response = await owner.account(request, op, data)
        if session_id != owner.token:
            telegram.pair.clear()
            telegram.panel.clear()
            jobs.plans.preview = None
            agent.forget()
            if team.active():
                team.stop()
            else:
                team.forget()
        return response
    if not owner.authorized(request):
        return fail('login_required', 401)
    # A heartbeat never refreshes the owner's login or enters the Core gate.
    if op in ('panel.presence','panel.received'):
        try:
            return web.json_response({'ok':telegram.panel.handle(op,data)})
        except ValueError:
            return fail('invalid_request',400)
        except sqlite3.Error:
            return fail('session_storage',503)
    if op not in READ_ONLY and op not in ('session.seen','session.list','session.open','session.page','session.prepare','agent.status'):
        owner.seen = time.monotonic()
    if op.startswith('telegram.'):
        session_id = owner.token
        def authorized():
            return owner.token==session_id and owner.authorized(request)
        try:
            result = await telegram.handle(op,data,background_core,authorized)
            if not authorized():
                return fail('login_required',401)
            return web.json_response({'ok':result})
        except (ValueError,OSError,sqlite3.Error,TypeError) as error:
            allowed = {'telegram_token','telegram_webhook','telegram_unavailable','telegram_rejected',
                       'invalid_request','stale_review','local_only'}
            return fail(str(error) if str(error) in allowed else 'telegram_unavailable',409)
    if op in ('speech.status','speech.install'):
        installing = op == 'speech.install'
        if installing and data != {'accept': 'parakeet-silero-supertonic3'}:
            return fail('installation_unavailable', 409)
        ready = not downloads.locked() and not os.path.lexists(root / 'models') and all(
            (root / 'bin' / name).is_file() for name in ('jarvis-listen','jarvis-speak'))
        try:
            allowed = ready and (await background_core('panel.online', {})) is True
        except (OSError, ValueError, KeyError):
            return fail('core_unavailable', 503)
        if not owner.authorized(request):
            return fail('login_required', 401)
        if not installing:
            return web.json_response({'ok': {'installing': downloads.locked(), 'available': allowed}})
        if not ready or downloads.locked():
            return fail('installation_unavailable', 409)
        if not allowed:
            return fail('local_only')
        async with downloads:
            try:
                await asyncio.to_thread(speech.install, root)
            except (OSError, KeyError, ValueError, subprocess.SubprocessError):
                return fail('installation_failed', 409)
            return web.json_response({'ok': True})
    if op == 'metrics':
        return web.json_response({'ok': await metrics(root)})
    if op in ('watch.pause','watch.delete','watch.decline','watch.context'):
        try:
            return web.json_response({'ok':jobs.watches.handle(op,data)})
        except sqlite3.Error:
            return fail('session_storage',503)
        except ValueError:
            return fail('stale_review',409)
    if op in READ_ONLY:
        try:
            result = await jobs.handle(op,data,None)
            if op=='watch.badge' and telegram.settings['notices']:
                # Keep the unread count; panel delivery already owns the notification.
                for item in result['pending'] if data else result:
                    item['routed'] = True
            return web.json_response({'ok':result})
        except ValueError:
            return fail('stale_review',409)
    if op in ('session.prepare','session.prepare.save'):
        # Revocation must work offline, even if a model call is still settling.
        try:
            config = None
            if op=='session.prepare' and 'refresh' in data:
                require(data.pop('refresh') is True,'invalid_request')
                result = conversations.prepared.describe(data,None,refresh=True)
                result.pop('target')
                return web.json_response({'ok':result})
            if op=='session.prepare' or data.get('enabled') is True:
                try:
                    config = await background_core('provider',{})
                except (ValueError,OSError):
                    pass
                if not owner.authorized(request):
                    return fail('login_required',401)
            method = conversations.prepared.describe if op=='session.prepare' else conversations.prepared.change
            return web.json_response({'ok':method(data,config)})
        except sqlite3.Error:
            return fail('session_storage',503)
        except ValueError as exc:
            return fail('session_stale' if str(exc)=='session_stale' else 'stale_review',409)
    # Snapshot reads and notice acknowledgements never enter Core or yield to a writer.
    if op in ('session.list','session.open','session.seen','session.page'):
        try:
            result = history_pages.page(conversations,data) if op=='session.page' else conversations.handle(op,data)
            if (op=='session.open' or op=='session.page' and not data.get('before')) and result['turns']:
                jobs.watches.relate(result['turns'][-1],data['id'])
            return web.json_response({'ok':result})
        except sqlite3.Error:
            return fail('session_storage',503)
        except ValueError as exc:
            return fail('session_stale' if str(exc)=='session_stale' else 'invalid_request',409)
    # Admission is symmetric: a foreground request must not race a metered watch.
    # Cloud jobs are queued, so those can still be submitted while a watch is active.
    admission = None
    if op in ('chat','agent.chat','jobs.cloud'):
        try:
            admission = conversations.prepared.admission(data)
        except sqlite3.Error:
            return fail('session_storage',503)
    if jobs.preparing and op in ('chat','guide.ask','guide.module','agent.chat','agent.start','agent.approve','agent.share','team.start',
                                 'jobs.approve','jobs.share'):
        # The ledger admits one wave. Let the owner submit while an older wave settles.
        jobs.owner_waiting = True
        await asyncio.shield(jobs.preparing)
        if not owner.authorized(request):
            return fail('login_required',401)
    if jobs.watches.busy() and op in (
            'chat','agent.start','agent.chat','agent.approve','agent.share','jobs.approve','jobs.share',
            'jobs.plan','jobs.reflect','jobs.search','jobs.suggest','team.start','team.plan','team.send','team.join',
            'team.execute','ext.execute','save_provider','ctl.budget','ctl.backup','guide.ask','guide.module','guide.lookup','guide.apply'):
        return fail('busy',429)
    if jobs.active() and op not in ('guide.local','guide.lookup','jobs.cloud','jobs.add','jobs.assign','jobs.profile.save','jobs.profile.delete',
                                    'jobs.ack','jobs.cancel','jobs.resume','jobs.stop_plan','jobs.delete','jobs.reject',
                                    'provider','agent.status','team.status','ctl.summary','ext.list','ext.catalog',
                                    'autonomy.get','autonomy.save'):
        return fail('busy',429)
    if agent.active() and op not in ('agent.status','agent.cancel','provider','team.status'):
        return fail('busy', 429)
    if gate.locked() or (team.active() and op in ('chat','guide.ask','guide.module', 'save_provider', 'ctl.budget', 'ctl.backup',
                                                  'agent.start', 'agent.chat', 'agent.approve', 'agent.share',
                                                  'jobs.approve','jobs.share','jobs.plan','jobs.reflect','jobs.search','jobs.cloud')):
        return fail('busy', 429)
    if op.startswith('panel.') or op == 'ctl.skill.import' or (op == 'chat' and ('tools' in data or 'history' in data)):
        return fail('invalid_request',400)
    async with gate:
        async def core(operation, arguments):
            if owner.token!=session_id or not owner.authorized(request):
                raise ValueError('login_required')
            response = await invoke(request,operation,arguments)
            if not owner.authorized(request):
                raise ValueError('login_required')
            result = json.loads(response.body)
            if 'error' in result:
                raise ValueError(result['error'])
            return result['ok']

        session_id = owner.token
        try:
            if op.startswith('guide.'):
                if op=='guide.local' and not data.get('session'):
                    return fail('invalid_request',400)
                result = await guide.handle(op,data,jobs,telegram,extensions,core,session_id)
                if not owner.authorized(request) or owner.token!=session_id:
                    return fail('login_required',401)
                return web.json_response({'ok':result})
            if op in ('chat','agent.chat','jobs.cloud') and 'direct_send' in data:
                # A second tab may have restored confirmation since the draft was submitted.
                require('recall' not in data and 'prepared' not in data and data.pop('direct_send') is True
                        and (await core('provider',{})).get('direct_send') is True,
                        'stale_review')
                if op=='chat':
                    require(not {'assistant','selected','autonomous'}.intersection(data),'invalid_grant')
                else:
                    require(data.get('selected') in (cloud_chat.PUBLIC_TOOLS,cloud_chat.public_tools(jobs.db)),'invalid_grant')
            if op in ('autonomy.get','autonomy.save'):
                config = await core('provider',{})
                if op=='autonomy.get':
                    require(not data,'invalid_request')
                    policy=jobs.autonomy.describe(config)
                    if cloud_chat.public_tools(jobs.db)!=cloud_chat.PUBLIC_TOOLS:
                        policy['web_search']=True
                    return web.json_response({'ok':policy})
                result = jobs.autonomy.save(data,config,jobs)
                if result['mode']=='review' and agent.state:
                    agent.state.pop('read_public',None)
                return web.json_response({'ok':result})
            if op.startswith(('jobs.','watch.')):
                if op=='jobs.cloud':
                    result = await cloud_chat.enqueue(jobs,conversations,core,data,admission=admission)
                elif op=='jobs.start':
                    result = await assistant.launch(jobs,conversations,extensions,core,session_id,data)
                else:
                    result = await jobs.handle(op,data,core,session_id)
                if not owner.authorized(request):
                    return fail('login_required',401)
                return web.json_response({'ok':result})
            if op.startswith('session.'):
                return web.json_response({'ok': conversations.handle(op, data)})
            if op.startswith(('team.', 'agent.')):
                runner = agent if op.startswith('agent.') else team
                if op=='agent.chat':
                    result = await cloud_chat.start(agent,conversations,core,session_id,data,admission=admission,
                                                    review=jobs.autonomy.saved['mode']=='review')
                else:
                    result = await runner.handle(core, session_id, op, data)
                if not owner.authorized(request):
                    return fail('login_required', 401)
                return web.json_response({'ok': result})
            if op.startswith('ext.'):
                async with asyncio.timeout(70):
                    result = await extensions.handle(core,session_id,op,data)
                if not owner.authorized(request):
                    return fail('login_required',401)
                return web.json_response({'ok':result})
            save = None
            if op=='chat' and ('assistant' in data or 'autonomous' in data):
                require(data.pop('assistant',None) is True and 'session' in data,'invalid_request')
                autonomous = 'autonomous' in data
                require(not autonomous or data.pop('autonomous') is True,'invalid_request')
                selection = data.pop('session')
                request_data = data.copy()
                save = conversations.begin(data,selection,admission=admission)
                context = await assistant.catalog(jobs,core,request_data,selection)
                data['tools'] = context['schemas']

                async def delegate(proposal, tokens):
                    return await assistant.propose(jobs,conversations,extensions,core,session_id,
                                                   context,proposal,tokens,autonomous=autonomous)

                return await invoke(request,op,data,delegate,save)
            if op == 'chat' and 'session' in data:
                selection = data.pop('session')
                save = conversations.begin(data,selection,admission=admission)
            if op=='chat' and 'selected' in data:
                catalog = extensions.catalog(data.pop('selected'))
                data['tools'] = [spec for spec,_ in catalog.values()]

                async def review(proposal, tokens):
                    item = catalog[proposal['name']][1]
                    return dict(proposal=await extensions.propose(core,session_id,item,proposal['arguments']))

                return await invoke(request,op,data,review,save)
            response = await invoke(request,op,data,save=save)
            if op=='ctl.rules.resume' and response.status==200:
                jobs.watches.resume_checks()
            return response
        except sqlite3.Error:
            return fail('session_storage', 503)
        except Exception as error:
            # Never include peer diagnostics, requests or passwords in a response or log.
            allowed = {'watch_paused','watch_limit','invalid_source','search_failed','invalid_profile','profile_busy','profile_full','profile_duplicate','invalid_route',
                       'invalid_handoff','profile_limit','queue_full','invalid_schedule','invalid_dependency','job_referenced',
                       'invalid_background','session_stale','sessions_full','invalid_plan','team_exists','busy','team_failed','skill_changed',
                       'invalid_grant','agent_exists','invalid_request','agent_expired',
                       'public_required','provider_changed','budget_exhausted','usage_pending','usage_estimated','invalid_provider',
                       'provider_failed','invalid_prompt','restore_pending','core_unavailable',
                       'offline_required','tool_budget','local_only','stale_review','invalid_extension',
                       'no_tools','too_large','remote_failed','oauth_exchange_failed','disabled',
                       'invalid_skill_metadata','skill_too_large','oauth_login_required','registry_full',
                       'bad_package','invalid_skill_host','invalid_skill_encoding','bad_source','project_unknown','project_failed',
                       'project_offline','invalid_project','node_denied','node_busy','node_offline','node_timeout'}
            code = str(error) if isinstance(error,ValueError) else ''
            return fail(code if code in allowed else 'extension_failed',409)


@web.middleware
async def host(request, handler):
    if request.headers.get('Host') != url.netloc:
        return fail()
    return await handler(request)


async def headers(request, response):
    response.headers.update(HEADERS)


async def health(request):
    return web.Response(status=200 if jobs.health()['healthy'] else 503)


async def session(request):
    return web.json_response(owner.info(request))


def static(name):
    async def serve(request):
        return web.FileResponse(HERE / name)
    return serve


def run():
    app = web.Application(client_max_size=MAX, middlewares=[host])
    app.on_response_prepare.append(headers)
    app.on_cleanup.append(team.close)
    app.on_cleanup.append(agent.close)
    app.on_startup.append(jobs.start)
    app.on_startup.append(telegram.start)
    app.on_cleanup.append(telegram.close)
    app.on_cleanup.append(jobs.close)
    app.on_cleanup.append(conversations.close)
    app.router.add_post('/api', api)
    app.router.add_get('/session', session)
    app.router.add_get('/health', health)
    app.router.add_get('/', static('index.html'))
    app.router.add_get('/oauth/callback', static('oauth.html'))
    for name in ['app.js', 'guide.js', 'prepared.js', 'telegram.js', 'controls.js', 'voice.js', 'extensions.js', 'oauth.js', 'style.css',
                 'team.js', 'team.css', 'agent.js', 'agent.css', 'sessions.js', 'sessions.css', 'navigation.js', 'navigation.css',
                 'autonomy.js', 'autonomy.css', 'watch.js', 'watch.css', 'notices.js', 'notices.css',
                 'project.js', 'project.css', 'jobs.js', 'jobs.css', 'specialists.js', 'specialists.css',
                 'plans.js', 'plans.css', 'experience.js', 'research.js', 'research.css', 'assistant.js', 'assistant.css', 'cloud_chat.js']:
        app.router.add_get('/' + name, static(name))
    web.run_app(app, host='0.0.0.0' if args.container else '127.0.0.1',
                port=8787 if args.container or secure else url.port,
                access_log=None, print=None, shutdown_timeout=5)


if __name__ == '__main__':
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    logging.disable(logging.CRITICAL)
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=['init', 'serve'])
    parser.add_argument('--state', type=Path, required=True)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--origin', default='http://127.0.0.1:8787')
    parser.add_argument('--container', action='store_true')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    state = args.state.absolute()
    origin = args.origin
    url = urlsplit(origin)
    secure = url.scheme == 'https'
    if (not url.hostname or url.username is not None or origin != f'{url.scheme}://{url.netloc}'
            or not secure and not (url.scheme == 'http' and url.hostname == '127.0.0.1' and url.port)):
        raise SystemExit('Use an exact HTTPS origin or http://127.0.0.1:PORT without a trailing slash.')
    if args.action == 'init':
        state.mkdir(mode=0o700, exist_ok=True)
    private(state)
    root, vault = state / 'core', state / 'secrets'
    lock = (state / 'panel.lock').open('a')
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    if args.action == 'init':
        if any((state / name).exists() for name in ['core', 'secrets', 'owner.json', 'invite']):
            raise SystemExit('State already exists; initialization requires a new directory.')
        subprocess.run([binary, 'secret', 'init', '--store', vault], check=True, env=ENV)
        subprocess.run([binary, 'setup', root, '--panel-public'], check=True, env=ENV)
        if args.container:
            for name in ('bin', 'lib', 'share'):
                shutil.copytree(Path('/opt/speech') / name, root / name)
        with (state / 'invite').open('x') as out:
            out.write(secrets.token_urlsafe(24) + '\n')
        print('Read the one-time registration code privately from', state / 'invite')
    else:
        private(root)
        private(vault)
        extensions = Extensions(state,origin)
        team = Team(extensions)
        agent = Agent(extensions)
        conversations = Sessions(state)
        owner = Owner(state, secure)
        downloads = asyncio.Lock()
        gate = asyncio.Lock()
        jobs = Jobs(conversations.db, extensions, background_core,
                    lambda: owner.profile and not (gate.locked() or agent.active() or team.active()))
        telegram = Telegram(state,conversations,jobs,background_core)
        jobs.prepared = conversations.prepared
        conversations.changed = jobs.wake.set
        run()
