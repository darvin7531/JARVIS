"""Import reviewed public guides into R08; never fetch or run companion files."""
import hashlib
import json
import re
from urllib.parse import urlsplit

from mcp_remote import fetch, validate_url

LIMIT = 64 * 1024


def _source(url):
    url = validate_url(url)
    site = urlsplit(url)
    if site.netloc != 'github.com':
        return url
    parts = site.path.strip('/').split('/')
    if len(parts) < 2 or any(p in ('', '.', '..') for p in parts):
        raise ValueError('invalid_skill_url')
    owner, repo, *path = parts
    if not path:
        path = ['HEAD', 'SKILL.md']
    elif path[0] == 'tree' and len(path) >= 2:
        path = path[1:] + ['SKILL.md']
    elif path[0] in ('blob', 'raw') and len(path) >= 3:
        path = path[1:]
    else:
        raise ValueError('invalid_skill_url')
    return f'https://raw.githubusercontent.com/{owner}/{repo.removesuffix(".git")}/' + '/'.join(path)


def _unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError('duplicate_skill_field')
    return obj


def _bundle(content, fmt, name):
    if (not isinstance(content, str) or not content.strip() or '\0' in content
            or len(content.encode()) > LIMIT or fmt not in ('md', 'json')):
        raise ValueError('invalid_skill')
    if fmt == 'json':
        try:
            obj = json.loads(content, object_pairs_hook=_unique)
        except (ValueError, RecursionError):
            raise ValueError('invalid_skill_json') from None
        if (not isinstance(obj, dict) or set(obj) - {'SKILL.md', 'plugin', 'references'}
                or obj.get('plugin') not in ('read', 'recall')
                or not isinstance(obj.get('references', []), list)
                or not all(isinstance(s, str) for s in obj.get('references', []))):
            raise ValueError('invalid_skill_bundle')
        doc = obj.get('SKILL.md')
        bundle = content
    else:
        doc = content
        if not doc.startswith('---\n'):
            if not isinstance(name, str) or not re.fullmatch('[a-z0-9-]{1,64}', name):
                raise ValueError('skill_name_required')
            doc = f'---\nname: {name}\ndescription: {name}\n---\n' + content
        bundle = json.dumps({'SKILL.md': doc, 'plugin': 'read'}, ensure_ascii=False)
    match = isinstance(doc, str) and re.match(r'---\nname: ([a-z0-9-]{1,64})\ndescription: ([^\n]{1,1024})\n---\n', doc)
    if not match or not doc[match.end():].strip() or '\0' in doc:
        raise ValueError('invalid_skill_document')
    name, description = match.groups()
    if (name.strip('-') != name or '--' in name or not description.strip()
            or re.search(r'[\x00-\x1f\x7f-\x9f]', description)):
        raise ValueError('invalid_skill_metadata')
    # Reject guides Core could store but never return as a complete instruction view.
    view = {'untrusted': True, 'digest': '0' * 64, 'SKILL.md': doc, 'references': []}
    if len(json.dumps(view, ensure_ascii=False, separators=(',', ':')).encode()) > 8192:
        raise ValueError('skill_too_large')
    return bundle, name, description


async def skill(core, op, data):
    host = data.get('host')
    if not isinstance(host, str) or not re.fullmatch('[A-Za-z0-9_-]{1,123}', host) or host == '--project':
        raise ValueError('invalid_skill_host')
    scope = {'host': host}
    if op == 'skill.discover':
        rows = await core('ctl.skill.discover', scope)
        return [{k: row[k] for k in ('name', 'digest', 'description')} for row in rows]
    if op == 'skill.instructions':
        view = await core('ctl.skill.instructions', dict(scope, digest=data.get('digest')))
        return view['SKILL.md']
    if op == 'skill.learn':
        return scope | await core('ctl.skill.learn', scope)
    if op not in ('skill.preview', 'skill.install'):
        raise ValueError('invalid_skill_operation')

    content, fmt = data.get('content'), data.get('format')
    source = 'inline'
    if op == 'skill.preview' and data.get('url'):
        if content:
            raise ValueError('ambiguous_skill_source')
        source = _source(data['url'])
        try:
            content = (await fetch(source, LIMIT)).decode()
        except UnicodeDecodeError:
            raise ValueError('invalid_skill_encoding') from None
        if source.lower().endswith('.json'):
            fmt = 'json'
    if fmt is None:
        fmt = 'json' if isinstance(content, str) and content.lstrip().startswith('{') else 'md'
    bundle, name, description = _bundle(content, fmt, data.get('name'))
    digest = hashlib.sha256(content.encode()).hexdigest()
    if op == 'skill.preview':
        return dict(scope, content=content, format=fmt, name=name, source=source,
                    digest=digest, description=description)

    # The gateway consumes a one-use ticket and passes its original preview, never a new URL.
    if digest != data.get('digest') or name != data.get('name') or description != data.get('description'):
        raise ValueError('skill_preview_changed')
    await core('ctl.register', scope)
    draft = await core('ctl.skill.import', dict(scope, bundle=bundle))
    tested = await core('ctl.skill.test', dict(scope, digest=draft['digest']))
    return scope | draft | tested
