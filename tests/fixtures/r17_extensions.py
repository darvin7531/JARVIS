"""No live network or owner credentials. Test gateway authorization independent of protocol fixtures."""
import asyncio
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import extensions as x


async def denied(fn):
    try:
        await fn
    except (ValueError, KeyError):
        return
    raise AssertionError('operation unexpectedly succeeded')


async def test(state):
    enabled, budget = True, 2
    async def core(op, data):
        nonlocal budget
        if op=='panel.online':
            return enabled
        assert op=='panel.charge'
        budget -= 1
        return budget >= 0

    session = 'one'
    service = x.Extensions(state,'https://panel.example.org')
    async def run(op, **data):
        return await service.handle(core,session,op,data)

    server = dict(name='example',transport='http',url='https://tools.example.org/mcp',auth='bearer',key='test-token')
    schema = dict(name='echo',description='Echo text',inputSchema={'type':'object'})
    calls=[]
    async def remote(url,transport,headers,call=None):
        assert headers=={'Authorization':'Bearer test-token'}
        if call is None:
            return [schema]
        calls.append(call)
        return 'untrusted text'
    with patch('extensions.remote',side_effect=remote):
        preview=await run('ext.prepare',**server)
        assert not calls and 'test-token' not in str(preview)
        await denied(run('ext.install',ticket=preview['ticket'],allow=['shell']))
        preview=await run('ext.prepare',**server)
        install=dict(ticket=preview['ticket'],allow=['echo'])
        await run('ext.install',**install)
        await denied(run('ext.install',**install))
        listed=await run('ext.list')
        assert 'test-token' not in str(listed)
        srv=listed['servers'][0]
        identity={'name':'example','revision':srv['revision']}
        data=dict(**identity,tool='echo',arguments={'message':'one'})
        first=await run('ext.propose',**data)
        await run('ext.disable',**identity)
        await denied(run('ext.execute',ticket=first['ticket']))
        await denied(run('ext.propose',**data))
        v=(await run('ext.list'))['servers'][0]
        await run('ext.enable',name='example',revision=v['revision'])
        identity['revision']=(await run('ext.list'))['servers'][0]['revision']
        data.update(identity)
        ticket=(await run('ext.propose',**data))['ticket']
        assert not calls
        await denied(run('ext.execute',ticket=ticket,arguments={}))
        second=await run('ext.propose',**data)
        assert await run('ext.execute',ticket=second['ticket'])=='untrusted text'
        await denied(run('ext.execute',ticket=second['ticket']))
        assert len(calls)==1 and budget==1
        ticket=(await run('ext.propose',**data))['ticket']
        session='two'
        await denied(run('ext.execute',ticket=ticket))
        enabled=False
        await denied(run('ext.prepare',**server))
        await denied(run('ext.execute',ticket=(await run('ext.propose',**data))['ticket']))
        assert len(calls)==1
        enabled=True
        update=await run('ext.prepare',**identity)
        await run('ext.install',ticket=update['ticket'],allow=['echo'])
        for op in ('ext.rollback','ext.remove'):
            current=(await run('ext.list'))['servers'][0]
            await run(op,name='example',revision=current['revision'])
        assert not (await run('ext.list'))['servers']
        assert 'test-token' not in (state/'extensions.json').read_text()
    # Refresh must survive declining an update: the old refresh token can be single-use.
    oauth = dict(name='account',url='https://tools.example.org/mcp',transport='http',auth='oauth',
                 enabled=True,tools=[schema],credential={'access_token':'before'})
    service.save('account',oauth)
    rev=service.servers['account']['revision']
    updated={'access_token':'after','refresh_token':'rotated'}
    with patch('mcp_oauth.access',return_value=('after',updated)), patch('extensions.remote',return_value=[schema]):
        review=await run('ext.prepare',name='account',revision=rev)
        assert 'rotated' not in str(review)
        loaded=x.Extensions(state,'https://panel.example.org')
        assert loaded.servers['account']['credential']==updated
    policy = await run('ext.policy',revision='',allow=['github_runs','github_issue','ssh_read'],
                       repo='lab/demo',node='lab-node')
    registry = await run('ext.list')
    assert all(not entry['auto'] for entry in registry['project'])
    reloaded = x.Extensions(state,'https://panel.example.org')
    assert reloaded.project.policy['revision']==policy['revision']
    project = dict(project=policy['revision'])
    for tool, invalid in [('github_runs',{'repo':'other/demo'}),('github_issue',{'number':True}),
                          ('ssh_read',{'capability':'shell'}),('ssh_read',{'id':'other','capability':'heartbeat'})]:
        await denied(run('ext.propose',**project,tool=tool,arguments=invalid))
    enabled=False
    before=budget
    for tool, target, args in [('github_runs','lab/demo',{}),('ssh_read','lab-node',{'capability':'heartbeat'})]:
        proposal=await run('ext.propose',**project,tool=tool,arguments=args)
        assert target in proposal['label']
        await denied(run('ext.execute',ticket=proposal['ticket']))
        assert budget==before
    enabled=True
    source='https://github.com/example/server'
    with patch('packages.fetch',return_value=b'print(1)') as fetch, patch('extensions.stdio',return_value=[schema]) as worker:
        source_review=await run('ext.prepare',name='lab',url=source,transport='stdio')
        assert not worker.called and fetch.await_count==1
        review=await run('ext.inspect',ticket=source_review['ticket'])
        assert worker.await_count==1 and fetch.await_count==1
        assert worker.await_args.args[0]['files']['server.py']=='print(1)'
        await run('ext.install',ticket=review['ticket'],allow=['echo'])
        assert fetch.await_count==1


with tempfile.TemporaryDirectory() as path:
    asyncio.run(test(Path(path)))
