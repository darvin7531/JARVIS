"""Exercise the web adapter, panel-api and verified R08 reads in a disposable store."""
import asyncio
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'web'))
from skill_import import skill

HOST = {'host': 'web'}
DOC = '---\nname: operations\ndescription: Check state\n---\nRead twice.\n```sh\ntouch executed\n```\n'


async def denied(call):
    try:
        await call
    except ValueError:
        return
    raise AssertionError('unexpected success')


async def exercise(lab):
    root = lab / 'core'

    def run(*args, stdin='', check=True):
        return subprocess.run([REPO / 'target/debug/jarvis', *args], cwd=lab, input=stdin,
                              text=True, capture_output=True, timeout=10, check=check)

    async def core(op, data):
        proc = run('panel-api', root, lab / 'secrets', stdin=json.dumps(dict(op=op, data=data)), check=False)
        reply = json.loads(proc.stdout)
        if proc.returncode:
            raise ValueError(reply['error'])
        return reply['ok']

    run('setup', root)
    with patch('skill_import.fetch', return_value=DOC.encode()) as fetch:
        for path, target in [('a/b', 'a/b/HEAD/SKILL.md'), ('a/b/tree/dev/sub', 'a/b/dev/sub/SKILL.md'),
                             ('a/b/blob/main/SKILL.md', 'a/b/main/SKILL.md')]:
            preview = await skill(core, 'skill.preview', dict(HOST, url='https://github.com/' + path))
            assert fetch.await_args.args[0] == 'https://raw.githubusercontent.com/' + target
        assert preview['content'] == DOC and preview['description'] == 'Check state'
        await denied(core('ctl.host', HOST))
        await denied(skill(core, 'skill.install', dict(preview, content=DOC + 'changed')))
        await denied(core('ctl.host', HOST))
        installed = await skill(core, 'skill.install', preview)
        assert fetch.await_count == 3 and installed['state'] == 'tested'
    key = dict(HOST, digest=installed['digest'])
    assert (await core('ctl.skill.show', key))['SKILL.md'] == DOC
    assert await skill(core, 'skill.discover', HOST) == []
    await denied(skill(core, 'skill.instructions', key))
    await denied(core('ctl.skill.activate', key))
    await core('ctl.skill.approve', key)
    await core('ctl.skill.activate', key)
    assert await skill(core, 'skill.instructions', key) == DOC
    assert await skill(core, 'skill.discover', HOST) == [dict(name='operations', description='Check state', digest=key['digest'])]
    await core('ctl.register', {'host': 'other'})
    await denied(skill(core, 'skill.instructions', dict(key, host='other')))

    native = {'plugin': 'recall', 'SKILL.md': DOC.replace('operations', 'lookup'), 'references': ['inventory']}
    for bundle in [dict(native, plugin='shell'), dict(native, learning={}), dict(native, scripts=['run'])]:
        await denied(skill(core, 'skill.preview', dict(HOST, format='json', content=json.dumps(bundle))))
    for invalid in ['https://github.com/a/b?token=hidden', 'http://github.com/a/b', 'https://127.0.0.1/x']:
        await denied(skill(core, 'skill.preview', dict(HOST, url=invalid)))
    for text, fmt in [(json.dumps(native), 'json'), ('Review the result.\n', 'md')]:
        preview = await skill(core, 'skill.preview', dict(HOST, format=fmt, content=text, name='review'))
        assert preview['content'] == text
        saved = await skill(core, 'skill.install', preview)
        bundle = await core('ctl.skill.show', dict(HOST, digest=saved['digest']))
        assert bundle == native if fmt == 'json' else bundle['SKILL.md'].endswith(text)
    assert not (lab / 'executed').exists() and not (root / 'panel-skill.json').exists()

    # Seed only the public resource. The broker and independent readback produce both episodes.
    with sqlite3.connect(root / 'jarvis.sqlite3') as db:
        db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/web','ready','public')")
    db.close()
    await core('ctl.budget', dict(kind='tool', expected=0, limit=4, offline=True))
    for task in ('first', 'second'):
        await denied(skill(core, 'skill.learn', HOST))
        base = dict(store=str(root), task=task, revision=1, expires_unix=int(time.time()) + 300)
        owner = dict(base, approval=task, read_approval=task + '-verify', resource='mock/web',
                     data_class='public', permitted_text='', expected='ready', mode='observe',
                     context='Check public state.', max_steps=2)
        path = lab / 'owner.json'
        path.write_text(json.dumps(owner))
        (root / 'worker.json').write_text(json.dumps(dict(store=str(root), owners=[
            dict(owner=str(path), config=str(root / 'models.json'))])))
        plan = await core('ctl.plan', dict(id=task, revision=1))
        await core('ctl.create', dict(id=task, title=task, plan=plan))
        request = dict(tool='read', action='read', resource='mock/web', data_class='public', arguments={'text': ''})
        for approval in [task, task + '-verify']:
            grant = lab / 'grant.json'
            grant.write_text(json.dumps(dict(base, approval=approval, request=request)))
            run('agent', 'approve', '--input', grant, stdin='approve\n')
        report = run('memory', 'run', root, 'web', key['digest'], path)
        assert json.loads(report.stdout)['status'] == 'verified'
    proposal = await skill(core, 'skill.learn', HOST)
    assert proposal['state'] == 'draft' and len(proposal['episodes']) == 2
    assert proposal['name'] == 'verify-host' and 'ready' not in proposal['diff']['after']
    await denied(skill(core, 'skill.instructions', dict(HOST, digest=proposal['digest'])))
    await core('ctl.skill.disable', key)
    await denied(skill(core, 'skill.instructions', key))
    assert not (lab / 'executed').exists()


os.umask(0o077)
with tempfile.TemporaryDirectory() as directory:
    asyncio.run(exercise(Path(directory).resolve()))
