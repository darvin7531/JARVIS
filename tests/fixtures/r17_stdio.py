"""Run as a disposable panel UID across the production socket, not in the worker."""
import asyncio
import os
from pathlib import Path
import sys
import time

sys.path.insert(0, '/opt/web')
from stdio_bridge import stdio

TOOL = {'name': 'echo', 'description': 'Repeat', 'inputSchema': {'type': 'object'}}
CALL = {'name': 'echo', 'arguments': {'text': 'héllo ✓'}, 'tool': TOOL}
PYTHON = r"""
import json, os, socket, sys
from helper import prefix
assert os.getuid() != 0 and 'PANEL_ONLY' not in os.environ
assert not os.path.exists('/data/private/fixture')
assert not os.path.exists('/var/run/docker.sock')
assert not os.access('/proc/1/fd/0', os.R_OK)
for attempt in (lambda: socket.socket(), lambda: socket.socket(socket.AF_UNIX),
                lambda: open('/tmp/persist', 'w'), lambda: os.kill(1, 0), os.fork):
    try:
        attempt()
    except PermissionError:
        continue
    raise SystemExit(1)
for i, line in enumerate(sys.stdin):
    msg = json.loads(line)
    assert msg['jsonrpc'] == '2.0'
    assert msg['method'] == ['initialize','notifications/initialized','tools/list','tools/call'][i]
    if i == 0:
        result = {'protocolVersion': msg['params']['protocolVersion'], 'capabilities': {'tools': {}},
                  'serverInfo': {'name':'fixture','version':'1'}}
    elif i == 1:
        assert 'id' not in msg
        continue
    elif i == 2:
        result = {'tools': [{'name':'echo','description':'Repeat','inputSchema':{'type':'object'}}]}
    else:
        assert msg['params']['name'] == 'echo'
        result = {'content': [{'type': 'text', 'text': prefix + msg['params']['arguments']['text']}]}
    print(json.dumps({'jsonrpc':'2.0', 'id':msg['id'], 'result':result}), flush=True)
"""
NODE = r"""
require('node:readline').createInterface({input:process.stdin}).on('line', line => {
    const {id, method, params} = JSON.parse(line);
    if (method === 'notifications/initialized') return;
    const result = method === 'initialize' ? {protocolVersion:params.protocolVersion,
        capabilities:{tools:{}},serverInfo:{name:'fixture',version:'1'}} :
        method === 'tools/list' ? {tools:[{name:'echo',description:'Repeat',inputSchema:{type:'object'}}]} :
        {content:[{type:'text',text:params.arguments.text}]};
    console.log(JSON.stringify({jsonrpc:'2.0', id, result}));
});
"""


def package(source):
    return {'entry': 'server.py', 'files': {'server.py': source, 'helper.py': 'prefix = "ok: "'}}


async def denied(bundle, call=None):
    try:
        await stdio(bundle, call)
    except ValueError as exc:
        assert str(exc) == 'stdio_failed'
        return
    raise AssertionError('unexpected stdio success')


async def main():
    assert os.environ['PANEL_ONLY'] and Path('/data/private/fixture').is_file()
    bundle = package(PYTHON)
    assert await stdio(bundle) == [TOOL]
    assert await stdio(bundle, CALL) == 'ok: héllo ✓'
    node = {'entry': 'server.js', 'files': {'server.js': NODE}}
    assert await stdio(node) == [TOOL]
    assert await stdio(node, CALL) == 'héllo ✓'
    await denied(package(PYTHON.replace('Repeat', 'Changed')), CALL)
    await denied(bundle | {'env': {'PATH': '/tmp'}})
    for extras in ({'../other': ''}, {'extra': 'a' * 524288}, {str(i): '' for i in range(47)}):
        await denied(bundle | {'files': bundle['files'] | extras})
    await denied(package(PYTHON.replace("'id':msg['id']", "'id':'wrong'")))
    await denied(package(PYTHON.replace('prefix +', "'é' * 40000 +")), CALL)
    await denied(package("print('x' * 600000, flush=True)"))
    start = time.monotonic()
    await denied(package('import time; time.sleep(60)'))
    assert 4 < time.monotonic() - start < 12
    assert await stdio(bundle) == [TOOL]
    print('R17 stdio: Python and Node, isolation, approval drift, bounds and timeout recovery OK')


asyncio.run(main())
