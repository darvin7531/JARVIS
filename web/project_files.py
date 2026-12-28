"""One exclusive writer; /project contains public text and our own Git bundle only."""
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile

FIELDS = {
    'file_list': {'path'}, 'file_read': {'path'}, 'file_search': {'query'},
    'file_create': {'path', 'text'}, 'file_edit': {'path', 'old', 'new'},
    'git_status': set(), 'git_diff': set(), 'git_log': set(), 'git_commit': {'message'},
}
BUNDLE = '.r21.bundle'
HISTORY = 4 * 1024 * 1024
FILE = 32 * 1024
TREE = 512 * 1024
ENTRIES = 128
SENSITIVE = re.compile(r'(^|[ ._-])(env|credentials?|secrets?|tokens?|passwords?|passwd|'
                       r'id_(rsa|dsa|ecdsa|ed25519)|pem|key|p12|pfx|keystore)([ ._-]|$)', re.I)


def require(valid):
    if not valid:
        raise ValueError('invalid_project_file')


def parts(path):
    names = path.split('/')
    require(len(path.encode()) <= 240 and len(names) <= 8)
    for name in names:
        require(len(name.encode()) <= 80 and re.fullmatch(r'\w[\w .-]*', name)
                and not name.endswith((' ', '.')) and not SENSITIVE.search(name))
    return names


def scan(root):
    files, dirs = {}, {root}
    size = 0
    require(stat.S_ISDIR(root.lstat().st_mode))
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            info = path.lstat()
            if path == root / BUNDLE:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and 0 < info.st_size <= HISTORY)
                continue
            parts(path.relative_to(root).as_posix())
            if stat.S_ISDIR(info.st_mode):
                dirs.add(path)
                pending.append(path)
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
                size += info.st_size
                require(info.st_size <= FILE and size <= TREE)
                files[path] = path.read_bytes().decode()
                require('\0' not in files[path])
            require(len(files) + len(dirs) <= ENTRIES + 1)
    return files, dirs, size


def save(path, data, create=False):
    with tempfile.TemporaryDirectory(dir=path.parent, prefix='.r21-') as folder:
        temp = Path(folder) / 'new'
        temp.write_bytes(data)
        if create:
            os.link(temp, path)  # Publish only a complete file, never overwrite.
        else:
            os.replace(temp, path)


def snapshot(root, files, tool, message):
    # Never use /project as a Git worktree. Only the worker-created bundle persists.
    bundle = root / BUNDLE
    with tempfile.TemporaryDirectory(dir='/tmp') as folder:
        def git(*args, data=b''):
            return subprocess.run(['/usr/bin/git', '-c', 'core.hooksPath=/dev/null',
                                   '-c', 'core.quotePath=false', '-c', 'gc.auto=0',
                                   '-c', 'user.name=JARVIS',
                                   '-c', 'user.email=project@jarvis.invalid', *args],
                cwd=folder, input=data, capture_output=True, timeout=4, check=True,
                env={'PATH': '/usr/bin', 'LANG': 'C.UTF-8', 'GIT_CONFIG_NOSYSTEM': '1',
                     'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_ATTR_NOSYSTEM': '1',
                     'GIT_ALLOW_PROTOCOL': ''}).stdout.decode()

        git('init', '--template=', '-b', 'main')
        log = ''
        if bundle.exists():
            head = git('bundle', 'unbundle', str(bundle))
            require(re.fullmatch(r'[0-9a-f]{40} refs/heads/main\n', head))
            git('update-ref', 'HEAD', head[:40])
            log = git('log', '--oneline').rstrip()
        if tool == 'git_log':
            return log or 'No commits'
        for path, text in files.items():
            copy = Path(folder) / path.relative_to(root)
            copy.parent.mkdir(parents=True, exist_ok=True)
            copy.write_bytes(text.encode())
        git('add', '-f', '-A')
        if tool == 'git_diff':
            return git('diff', '--cached', '--no-renames', '--no-ext-diff', '--no-textconv') or 'No changes'
        status = git('diff', '--cached', '--no-renames', '--name-status')
        if tool == 'git_status':
            return status or 'clean'
        require(status and len(log.splitlines()) < 12 and len(message.encode()) <= 256
                and message.strip() and message.isprintable())
        git('commit', '--cleanup=verbatim', '-F', '-', data=message.encode() + b'\n')
        export = Path(folder) / '.git' / 'snapshot.bundle'
        git('bundle', 'create', str(export), 'refs/heads/main')
        require(export.stat().st_size <= HISTORY)
        result = git('log', '-1', '--oneline').rstrip()
        content = export.read_bytes()
        save(bundle, content)
        require(bundle.read_bytes()==content)
        return result


def dispatch(root, tool, args):
    require(type(tool) is str and tool in FIELDS and type(args) is dict and set(args) == FIELDS[tool]
            and all(type(v) is str and '\0' not in v and len(v.encode()) <= FILE for v in args.values()))
    files, dirs, size = scan(root)
    if tool.startswith('git_'):
        return snapshot(root, files, tool, args.get('message'))
    if tool == 'file_search':
        query = args['query']
        require(query.strip())
        hits = []
        for path, text in sorted(files.items()):
            index = text.find(query)
            if index != -1:
                line = text.count('\n', 0, index) + 1
                hits.append(f'{path.relative_to(root)}:{line}')
        return '\n'.join(hits)
    name = args['path']
    path = root if tool == 'file_list' and name == '.' else root.joinpath(*parts(name))
    if tool == 'file_list':
        require(path in dirs)
        return '\n'.join(sorted(p.name + ('/' if p in dirs else '')
                                for p in dirs | files.keys() if p != root and p.parent == path))
    if tool == 'file_create':
        require(path not in dirs and path not in files)
        extra = sum(p not in dirs for p in path.parents if p.is_relative_to(root))
        require(len(files) + len(dirs) + extra <= ENTRIES)
        data = args['text'].encode()
    else:
        require(path in files)
        text = files[path]
        if tool == 'file_read':
            return text
        old = args['old']
        index = text.find(old)
        require(old.strip() and index >= 0 and text.find(old, index + 1) == -1)
        data = text.replace(old, args['new'], 1).encode()
        size -= len(text.encode())
    require(len(data) <= FILE and size + len(data) <= TREE)
    path.parent.mkdir(parents=True, exist_ok=True)
    save(path, data, create=tool == 'file_create')
    require(path.read_bytes()==data)
    return name


def operate(root: Path, tool: str, arguments: dict) -> str:
    try:
        result = dispatch(root, tool, arguments)
        require(len(result.encode()) <= 65536)
        return result
    except (OSError, ValueError, subprocess.SubprocessError):
        raise ValueError('invalid_project_file') from None
