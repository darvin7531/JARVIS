"""One private workspace per installation; policy is not a tool execution grant."""
import json
import re
import secrets

from mcp_remote import fetch
from owner import atomic
from project_bridge import SOCKET, project

GITHUB = 'https://api.github.com'
READS = {'file_list', 'file_read', 'file_search', 'git_status', 'git_diff', 'git_log'}
TOOLS = {
    'file_list': ('List a project folder. Use . for the root.', 'path'),
    'file_read': ('Read a project text file by relative path.', 'path'),
    'file_search': ('Find literal text in this project.', 'query'),
    'file_create': ('Create a new UTF-8 project file without overwriting.', 'path text'),
    'file_edit': ('Replace exactly one occurrence of old with new in a text file.', 'path old new'),
    'git_status': ('Show local project Git status.', ''),
    'git_diff': ('Show the project diff.', ''),
    'git_log': ('Show local project history.', ''),
    'git_commit': ('Commit all project changes locally. No push.', 'message'),
    'terminal_run': ('Run read-only offline source. Runtime: python, node or sh (builtins only).', 'runtime source'),
    'process_start': ('Start a bounded read-only offline job. Runtime: python, node or sh.', 'runtime source'),
    'process_list': ('List project jobs in this worker.', ''),
    'process_output': ('Read the captured output of a project job by ID.', 'id'),
    'process_stop': ('Stop a running project job by ID.', 'id'),
    'github_runs': ('List recent Actions runs of the approved public repository.', ''),
    'github_pulls': ('List open pull requests of the approved public repository.', ''),
    'github_issue': ('Read an issue or PR by number in the approved public repository.', 'number'),
    'ssh_read': ('Read heartbeat or memory_available_kib on the enrolled SSH node.', 'capability'),
}


def remote(tool):
    return tool.startswith('github_') or tool == 'ssh_read'


def check(valid, error='invalid_project'):
    if not valid:
        raise ValueError(error)


async def github(repo, tool, args):
    path = {'github_runs': 'actions/runs', 'github_pulls': 'pulls', 'github_issue': 'issues'}[tool]
    if tool == 'github_issue':
        path += '/' + str(args['number'])
    raw = await fetch(f'{GITHUB}/repos/{repo}/{path}', 2 * 1024 * 1024,
                      {'Accept':'application/vnd.github+json', 'User-Agent':'JARVIS-project'})
    data = json.loads(raw)
    if tool == 'github_runs':
        rows = data['workflow_runs']
        keys = ('id','name','head_branch','status','conclusion','html_url')
    else:
        rows = [data] if tool == 'github_issue' else data
        keys = ('number','title','state','html_url')
    results = [{k: row[k] for k in keys if k in row} for row in rows[:10]]
    if tool == 'github_issue':
        results[0]['body'] = (data.get('body') or '')[:8000]
    text = json.dumps(results, ensure_ascii=False, indent=2)
    check(len(text.encode()) <= 65536, 'too_large')
    return text


class Project:
    def __init__(self, state, schema):
        self.path = state / 'project.json'
        self.specs = {name: schema(name, description, **{
            key: 'integer' if key == 'number' else 'string' for key in fields.split()
        }) for name, (description, fields) in TOOLS.items()}
        self.policy = dict(revision='', allow=[], repo='', node='')
        if self.path.exists():
            value = json.loads(self.path.read_bytes())
            self.validate(value)
            self.policy = value

    def validate(self, data):
        check(set(data) == set(self.policy))
        names, repo, node = data['allow'], data['repo'], data['node']
        check(type(names) is list and all(type(n) is str and n in TOOLS for n in names)
              and len(names) == len(set(names)))
        check(type(repo) is str and (not repo or re.fullmatch(r'[a-zA-Z0-9][a-zA-Z0-9-]{0,38}/[a-zA-Z0-9_.-]{1,100}', repo)
              and repo.split('/')[1] not in ('.','..')))
        check(type(node) is str and (not node or re.fullmatch('[a-z][a-z0-9_-]{0,31}', node)))
        check(repo or not any(name.startswith('github_') for name in names))
        check(node or 'ssh_read' not in names)

    def save(self, data):
        self.validate(data)
        check(data['revision'] == self.policy['revision'], 'stale_review')
        updated = dict(data, revision=secrets.token_urlsafe(18))
        atomic(self.path, updated)
        self.policy = updated
        return self.settings()

    def settings(self):
        return dict(self.policy, available=SOCKET.is_socket(), tools=list(self.specs.values()))

    def choices(self):
        return [dict(item=dict(project=self.policy['revision'], tool=name), auto=name in READS,
                     label=self.label(name)) for name in self.policy['allow'] if remote(name) or SOCKET.is_socket()]

    def label(self, name):
        if name == 'ssh_read':
            return 'SSH / ' + self.policy['node'] + ' / ' + name
        if name.startswith('github_'):
            return 'GitHub / ' + self.policy['repo'] + ' / ' + name
        return 'Проект / ' + name

    def spec(self, item):
        check(set(item) == {'project','tool'} and item['project'] == self.policy['revision'], 'stale_review')
        name = item['tool']
        check(name in self.policy['allow'], 'disabled')
        check(remote(name) or SOCKET.is_socket(), 'project_offline')
        return self.specs[name]

    def review(self, item, args):
        fields = self.spec(item)['inputSchema']['properties']
        check(set(args) == set(fields))
        for key, value in args.items():
            if key == 'number':
                check(type(value) is int and 0 < value <= 2147483647)
            else:
                check(type(value) is str and '\x00' not in value)
        if 'runtime' in args:
            check(args['runtime'] in ('python','node','sh') and args['source'].strip())
        if 'capability' in args:
            check(args['capability'] in ('heartbeat','memory_available_kib'))
        return self.label(item['tool'])

    async def execute(self, core, item, args):
        self.review(item, args)
        name = item['tool']
        if name == 'ssh_read':
            value = await core('panel.node', dict(id=self.policy['node'], **args))
            return json.dumps(value, indent=2)
        if name.startswith('github_'):
            return await github(self.policy['repo'], name, args)
        text = await project(name, args)
        # An empty successful lookup must still be a shareable agent observation.
        if not text.strip():
            if name == 'file_search':
                return 'Совпадений нет.'
            if name == 'file_list':
                return 'Папка пуста.'
            if name == 'file_read':
                return json.dumps(text)
        return text
