"""Exercise the real project worker over the production panel socket."""
import asyncio
import json
import sys
import time

sys.path.insert(0, '/opt/web')
from project_bridge import SOCKET, project

ISOLATION = r"""
import fcntl, os, socket, sys
assert os.getuid() == 10001 and os.getcwd() == '/project'
assert set(os.environ) == {'LANG', 'PATH'}
assert not os.path.exists('/var/run/docker.sock')
assert not os.path.exists('/data/private/fixture')
assert not os.access('/proc/1/fd/0', os.R_OK)
assert not [fd for fd in os.listdir('/proc/self/fd') if int(fd) > 2 and os.path.exists('/proc/self/fd/' + fd)]
for attempt in (socket.socket, lambda: socket.socket(socket.AF_UNIX), os.fork,
                lambda: os.kill(1, 0), lambda: open('/proc/1/mem', 'rb'),
                lambda: fcntl.fcntl(1, fcntl.F_SETOWN, 1),
                lambda: open('/project/.r21-denied', 'x'), lambda: open('/tmp/r21-denied', 'w')):
    try:
        attempt()
    except PermissionError:
        continue
    raise SystemExit(1)
print('offline ✓', file=sys.stderr)
"""


async def call(tool, **args):
    return json.loads(await project(tool, args))


async def denied(tool, **args):
    try:
        await project(tool, args)
    except ValueError as exc:
        assert str(exc) == 'project_failed'
        return
    raise AssertionError('unexpected project success')


async def observe(job, status, output):
    async with asyncio.timeout(5):
        while True:
            value = await call('process_output', id=job)
            if value['status'] != 'running' or (status == 'running' and value['output'] == output):
                assert value['status'] == status and value['output'] == output
                return value
            await asyncio.sleep(.05)


async def main():
    assert SOCKET.stat().st_mode & 0o777 == 0o600
    reader, writer = await asyncio.open_unix_connection(SOCKET)
    try:
        writer.write(b'{"tool":"file_list","tool":"process_list","arguments":{}}\n')
        async with asyncio.timeout(3):
            assert json.loads(await reader.readline()) == {'error': 'project_failed'}
    finally:
        writer.close()
    for runtime, source, output in [('python', ISOLATION, 'offline ✓\n'),
                                    ('node', 'console.log(process.cwd())', '/project\n'),
                                    ('sh', 'printf shell; exit 7', 'shell')]:
        result = await call('terminal_run', runtime=runtime, source=source)
        assert result['status'] == 'exited' and result['exit'] == (7 if runtime == 'sh' else 0)
        assert result['output'] == output
    await denied('terminal_run', runtime='exec', source='pwd')
    await denied('process_start', runtime='python', source='print(1)', env={})
    await denied('process_list', id='other')
    await denied('process_stop', id='1')
    await denied('process_output', id=1)
    job = await call('process_start', runtime='python', source="print('finished')")
    assert job['status'] == 'running' and job['id']
    assert (await observe(job['id'], 'exited', 'finished\n'))['exit'] == 0
    sleeper = await call('process_start', runtime='python', source="import time; print('ready'); time.sleep(90)")
    try:
        await observe(sleeper['id'], 'running', 'ready\n')
        rows = await call('process_list')
        assert sleeper in rows and all('output' not in row and 'source' not in row for row in rows)
        await denied('process_start', runtime='sh', source='pwd')
    finally:
        stopped = await call('process_stop', id=sleeper['id'])
    assert stopped['status'] == 'stopped' and stopped['exit'] < 0 and 'output' not in stopped
    await observe(sleeper['id'], 'stopped', 'ready\n')
    overflow = await call('process_start', runtime='python', source="print('x' * 200000)")
    await observe(overflow['id'], 'overflow', 'x' * 8192)
    start = time.monotonic()
    timeout = await call('terminal_run', runtime='python', source='import time; time.sleep(90)')
    assert timeout['status'] == 'timeout' and 4 < time.monotonic() - start < 10
    assert (await call('terminal_run', runtime='sh', source='pwd'))['output'] == '/project\n'
    print('R21 jobs: isolated Python, Node and sh, live output, stop, overflow and timeout recovery OK')


asyncio.run(main())
