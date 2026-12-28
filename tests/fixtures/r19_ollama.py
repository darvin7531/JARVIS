"""One public fact only available via the real Core memory tool, on a hosted runner."""
import asyncio
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
from agent import Agent
from extensions import Extensions


async def exercise(state):
    binary = 'target/debug/jarvis'
    root = state / 'core'
    subprocess.run([binary, 'setup', root], check=True)

    async def core(op, data):
        proc = await asyncio.create_subprocess_exec(binary, 'panel-api', root, state/'secrets',
            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        payload = json.dumps(dict(op=op, data=data)).encode()
        out, _ = await proc.communicate(payload)
        response = json.loads(out)
        assert proc.returncode == 0, (op, response.get('error'))
        if op == 'panel.batch':
            print('R19 local model:', response['ok'])
        return response['ok']

    name = 'jarvis-smoke:latest'
    url = 'http://127.0.0.1:11434/v1'
    await core('save_provider', dict(kind='local', base_url=url, max_output=256, limit=100000,
        models=dict.fromkeys(('t1','t2','t3'), name), allow_public=True))
    await core('ctl.budget', dict(kind='tool', expected=0, limit=1, offline=True))
    await core('ctl.register', dict(host='lab'))
    await core('ctl.note.add', dict(host='lab', text='Atlas launch code is 74623.', public=True))
    agent = Agent(Extensions(state, 'http://127.0.0.1:8787'))
    task = dict(goal='Call memory with query "Atlas". What is the Atlas launch code? '
                     'Answer with the number from the tool followed by the citation [1].',
                steps=1, tier='t2', destination=dict(kind='local',base_url=url,model=name),
                max_output=256, selected=[dict(builtin='memory',host='lab')],
                grants=[dict(index=0,arguments=dict(query='Atlas'))])
    task['class'] = 'public'
    run = await agent.handle(core, 'hosted', 'agent.start', task)
    await agent.worker
    assert run['status']=='done' and '74623' in run['answer'] and '[1]' in run['answer'], run
    assert len(run['events'])==1 and '74623' in run['events'][0]['shared']
    usage = (await core('ctl.summary', {}))['usage']
    assert usage['tool']['used']==1 and usage['inference']['used']==run['tokens']>0
    print('R19: local model selected memory, cited the stored fact and settled all turns')


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as directory:
    asyncio.run(asyncio.wait_for(exercise(Path(directory)), 220))
