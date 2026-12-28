"""Download source, never install into the panel interpreter or execute a build hook."""
import hashlib
import json
import re
import sys
from urllib.parse import urlsplit

from mcp_remote import fetch, validate_url

LIMIT = 512 * 1024


def _raw(url):
    site = urlsplit(validate_url(url))
    if site.netloc != 'github.com':
        return url
    parts = site.path.strip('/').split('/')
    if len(parts) < 2 or not all(re.fullmatch(r'[A-Za-z0-9._-]+', p) and p not in ('.','..') for p in parts):
        raise ValueError('bad_source')
    root = 'https://raw.githubusercontent.com/' + '/'.join(parts[:2]) + '/'
    if len(parts) == 2:
        return root + 'HEAD/server.py'
    if parts[2] == 'blob' and len(parts) >= 5:
        return root + '/'.join(parts[3:])
    if parts[2] == 'tree' and len(parts) >= 4:
        return root + '/'.join(parts[3:]) + '/server.py'
    raise ValueError('bad_source')


async def package(url):
    source = _raw(url)
    raw = await fetch(source, LIMIT)
    if source.endswith('.json'):
        bundle = json.loads(raw)
    else:
        entry = 'server.js' if source.endswith(('.js','.cjs')) else 'server.py'
        bundle = {'entry':entry,'files':{entry:raw.decode()}}
    if (set(bundle) != {'entry','files'} or bundle['entry'] not in ('server.py','server.js')
            or not isinstance(bundle['files'],dict) or len(bundle['files']) > 48
            or bundle['entry'] not in bundle['files']):
        raise ValueError('bad_package')
    dependencies = set()
    for name, body in bundle['files'].items():
        if (not re.fullmatch(r'[a-zA-Z0-9_.-]{1,128}',name) or name in ('.','..')
                or not isinstance(body,str) or '\x00' in body):
            raise ValueError('bad_package')
        if name.endswith('.py'):
            # Syntax parsing for third-party code belongs in the worker, not the gateway.
            dependencies.update(mod for mod in re.findall(r'(?m)^\s*(?:from|import)\s+(\w+)',body)
                                if mod not in sys.stdlib_module_names and mod+'.py' not in bundle['files'])
        if name.endswith('.js'):
            dependencies.update(re.findall(r"(?:require\(\s*|from\s+)[\"']([^\"']+)",body))
    pinned = json.dumps(bundle,ensure_ascii=False,sort_keys=True,separators=(',',':')).encode()
    if len(pinned) > LIMIT:
        raise ValueError('too_large')
    return bundle, hashlib.sha256(pinned).hexdigest(), sorted(dependencies)
