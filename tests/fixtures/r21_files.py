"""Run from the one-off panel container against an empty project volume."""
import asyncio
import sys

sys.path.insert(0, '/opt/web')
from project_bridge import project


async def denied(tool, **args):
    try:
        await project(tool, args)
    except ValueError as exc:
        assert str(exc) == 'project_failed'
        return
    raise AssertionError('unexpected success: ' + tool)


async def main():
    path = {'path': 'src/hello.txt'}
    text = 'Привет.*\r\naaa\r\n'
    assert await project('git_log', {}) == 'No commits'
    assert await project('git_status', {}) == 'clean'
    assert await project('git_diff', {}) == 'No changes'
    await denied('git_commit', message='empty')
    for name in ('', '.', '..', '../out', '/etc/passwd', 'a//b', './b', 'a/../b', r'a\b',
                 '.git/config', '.r21.bundle', 'a/.gitattributes', '.env', 'x/.env.local',
                 'key.pem', 'id_rsa', 'Credentials.json', 'a/' * 8 + 'b'):
        await denied('file_create', path=name, text='x')
    await denied('file_create', **path, text='a\x00b')
    await denied('file_read', path='/proc/1/environ')
    await denied('file_search', query=' ')
    await denied('git_status', args=['--help'])
    await denied('file_create', path='wrong', text=42)
    await denied('file_create', path='wrong', text='x', mode=1)
    assert await project('file_list', {'path': '.'}) == ''
    await project('file_create', dict(path, text=text))
    await denied('file_create', **path, text='overwrite')
    await denied('file_create', path='src/hello.txt/child', text='nested')
    assert await project('file_list', {'path': '.'}) == 'src/'
    assert await project('file_list', {'path': 'src'}) == 'hello.txt'
    assert await project('file_search', {'query': 'т.*'}) == 'src/hello.txt:1'
    assert await project('file_search', {'query': 'П.*'}) == ''
    for old in ('', ' ', 'missing', 'aa'):
        await denied('file_edit', **path, old=old, new='wrong')
    assert await project('file_read', path) == text
    assert 'src/hello.txt' in await project('git_status', {})
    assert '+Привет.*' in await project('git_diff', {})
    await denied('git_commit', message=' ')
    await denied('git_commit', message='one\ntwo')
    await denied('git_commit', message='one', remote='origin')
    assert await project('git_log', {}) == 'No commits'
    await project('git_commit', {'message': '--amend'})
    await denied('git_commit', message='unchanged')
    await denied('file_read', path='.r21.bundle')
    assert await project('file_list', {'path': '.'}) == 'src/'
    assert await project('file_search', {'query': '--amend'}) == ''
    assert await project('git_status', {}) == 'clean'
    await project('file_edit', dict(path, old='Привет.*', new='Hello'))
    assert await project('file_read', path) == 'Hello\r\naaa\r\n'
    await project('file_create', {'path': 'notes.txt', 'text': 'Hello'})
    assert await project('file_search', {'query': 'Hello'}) == 'notes.txt:1\nsrc/hello.txt:1'
    diff = await project('git_diff', {})
    assert '-Привет.*' in diff and '+Hello' in diff and 'notes.txt' in diff
    await project('git_commit', {'message': 'Второй снимок'})
    log = (await project('git_log', {})).splitlines()
    assert len(log) == 2 and 'Второй снимок' in log[0] and '--amend' in log[1]
    assert await project('git_diff', {}) == 'No changes'
    await project('file_create', {'path': 'limit.txt', 'text': 'x' + 'я' * 16383})
    await denied('file_edit', path='limit.txt', old='x', new='юю')
    assert (await project('file_read', {'path': 'limit.txt'})).startswith('x')
    await project('file_create', {'path': 'limit2.txt', 'text': 'я' * 16384})
    await denied('git_diff')
    assert 'limit2.txt' in await project('git_status', {})
    await project('file_edit', {'path': 'limit2.txt', 'old': 'я' * 16384, 'new': ''})
    assert await project('file_read', {'path': 'limit2.txt'}) == ''
    print('R21 files: scoped UTF-8 edits, literal search, Git snapshots and refusal paths OK')


asyncio.run(main())
