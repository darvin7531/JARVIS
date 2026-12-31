"""One fresh Kitesurf per document. Run only inside the networkless browser sandbox."""
import asyncio
import base64
import os
from pathlib import Path
import socket
import sys

import aiohttp
from aiohttp import web

sys.path.insert(0, str(Path(__file__).resolve().parent))
from web_browser import LIMIT, SOCKET

ENGINE = 'http://127.0.0.1:8787'
busy = asyncio.Lock()


async def snapshot(ws, url, html):
    # The gateway fetched precisely one pinned document. Never follow a page request.
    sent = 0
    delivered = False

    async def send(method, **params):
        nonlocal sent
        sent += 1
        await ws.send_json(dict(id=sent, method=method, params=params))
        return sent

    async def wait(reply, load=False):
        nonlocal delivered
        result = idle = None
        while result is None or (load and idle != result.get('loaderId')):
            msg = await ws.receive_json()
            if 'error' in msg:
                raise ValueError('CDP command failed')
            if msg.get('id') == reply:
                result = msg['result']
                if load and (result.get('errorText') or not result.get('loaderId')):
                    raise ValueError('navigation failed')
            if msg.get('method') == 'Page.lifecycleEvent' and delivered:
                if msg['params']['name'] == 'networkIdle':
                    idle = msg['params']['loaderId']
            if msg.get('method') != 'Fetch.requestPaused':
                continue
            req = msg['params']
            if (not delivered and req['request']['url']==url and req['request']['method']=='GET'
                    and req['resourceType']=='Document'):
                delivered = True
                await send('Fetch.fulfillRequest', requestId=req['requestId'], responseCode=200,
                           responseHeaders=[dict(name='Content-Type', value='text/html; charset=utf-8')],
                           body=base64.b64encode(html.encode()).decode('ascii'))
            else:
                await send('Fetch.failRequest', requestId=req['requestId'], errorReason='BlockedByClient')
        return result

    await wait(await send('Page.enable'))
    await wait(await send('Fetch.enable'))
    await wait(await send('Page.navigate', url=url), load=True)
    view = await wait(await send('Runtime.evaluate', returnByValue=True,
                                expression='[location.href, document.documentElement.outerHTML]'))
    actual, markup = view['result']['value']
    if actual != url or not markup or len(markup.encode()) > LIMIT:
        raise ValueError('invalid document')
    return markup


async def render(request):
    if busy.locked():
        raise web.HTTPServiceUnavailable()
    async with busy:
        try:
            async with asyncio.timeout(15):
                data = await request.json()
                if len(data['html'].encode()) > LIMIT:
                    raise ValueError('oversize')
                proc = await asyncio.create_subprocess_exec('/opt/kitesurf/entrypoint.sh',
                    cwd='/opt/kitesurf', env={'PATH':'/usr/bin:/bin', 'KITESURF_HOST':'127.0.0.1',
                        'KITESURF_NATIVE_EVAL':'', 'KITESURF_VERSION':'2026.12.7'},
                    stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.DEVNULL)
                try:
                    async with aiohttp.ClientSession() as session:
                        while proc.returncode is None:
                            try:
                                async with session.get(ENGINE+'/health') as check:
                                    check.raise_for_status()
                                break
                            except aiohttp.ClientConnectorError:
                                await asyncio.sleep(.05)
                        else:
                            raise ValueError('engine unavailable')
                        async with session.ws_connect(ENGINE+'/devtools/page/kitesurf') as ws:
                            html = await snapshot(ws, data['url'], data['html'])
                            return web.Response(text=html, content_type='text/html')
                finally:
                    if proc.returncode is None:
                        proc.kill()
                    await proc.wait()
        except (OSError, aiohttp.ClientError, KeyError, TypeError, ValueError, AttributeError):
            raise web.HTTPBadGateway() from None


if __name__ == '__main__':
    if sys.argv[1:] == ['health']:
        with socket.socket(socket.AF_UNIX) as probe:
            probe.connect(str(SOCKET))
    else:
        os.umask(0o077)
        app = web.Application(client_max_size=6*LIMIT+8192)
        app.router.add_post('/render', render)
        web.run_app(app, path=str(SOCKET), access_log=None, print=None, shutdown_timeout=2)
