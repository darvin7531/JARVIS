"""Owner-configured OAuth authorization code flow for a single MCP resource."""
import base64
import hashlib
import json
import re
import secrets
from time import monotonic, time
from urllib.parse import quote_plus, urlencode, urlsplit

from mcp_remote import post, validate_url


def _text(value, limit, required=True):
    if (not isinstance(value, str) or not value.isascii() or not value.isprintable()
            or len(value) > limit or (required and not value.strip())):
        raise ValueError('invalid_oauth_field')
    return value


def begin(endpoint: str, origin: str, settings: dict) -> tuple[str, dict]:
    panel = urlsplit(origin)
    if (not panel.hostname or panel.username is not None or '\\' in origin
            or origin != f'{panel.scheme}://{panel.netloc}'
            or not (panel.scheme == 'https' or (panel.scheme == 'http'
                    and panel.hostname == '127.0.0.1' and panel.port))):
        raise ValueError('invalid_oauth_origin')
    resource = validate_url(endpoint)
    auth_url = validate_url(_text(settings.get('auth_url'), 2048))
    token_url = validate_url(_text(settings.get('token_url'), 2048))
    client_id = _text(settings.get('client_id'), 512)
    secret = _text(settings.get('client_secret', ''), 4096, required=False)
    scope = _text(settings.get('scope', ''), 2048, required=False)
    verifier = secrets.token_urlsafe(48)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip('=')
    state = secrets.token_urlsafe(32)
    redirect = origin + '/oauth/callback'
    params = {'response_type': 'code', 'client_id': client_id, 'redirect_uri': redirect,
              'resource': resource, 'state': state, 'code_challenge': challenge,
              'code_challenge_method': 'S256'}
    if scope:
        params['scope'] = scope
    private = {'state': state, 'deadline': monotonic() + 300, 'verifier': verifier,
               'redirect_uri': redirect, 'endpoint': resource, 'token_url': token_url,
               'client_id': client_id, 'client_secret': secret}
    return auth_url + '?' + urlencode(params), private


async def finish(private: dict, code: str, state: str) -> dict:
    # Consume before the first await: concurrent callbacks cannot redeem the same grant.
    expected = private.pop('state', None)
    if (not expected or not isinstance(state, str) or not state.isascii()
            or not secrets.compare_digest(expected, state) or monotonic() >= private['deadline']):
        raise ValueError('invalid_oauth_state')
    return await _exchange(private, {'grant_type': 'authorization_code', 'code': _text(code, 8192),
                            'redirect_uri': private['redirect_uri'], 'code_verifier': private['verifier']})


async def _exchange(config, fields):
    client_id, secret = config['client_id'], config['client_secret']
    headers = {'Accept': 'application/json'}
    if secret:
        basic = f'{quote_plus(client_id)}:{quote_plus(secret)}'.encode()
        headers['Authorization'] = 'Basic ' + base64.b64encode(basic).decode()
    else:
        fields['client_id'] = client_id
    fields['resource'] = config['endpoint']
    started = int(time())
    try:
        raw = await post(config['token_url'], fields, headers, 65536)
        result = json.loads(raw)
        if (not isinstance(result, dict) or 'error' in result
                or result.get('resource', config['endpoint']) != config['endpoint']
                or not isinstance(result.get('token_type'), str) or result['token_type'].lower() != 'bearer'):
            raise ValueError()
        token = _text(result.get('access_token'), 8192)
        lifetime = result.get('expires_in')
        if (not re.fullmatch(r'[A-Za-z0-9._~+/-]+=*', token)
                or type(lifetime) is not int or not 0 < lifetime < 2**63 or started + lifetime <= time()):
            raise ValueError()
        saved = {k: config[k] for k in ('endpoint', 'token_url', 'client_id', 'client_secret')}
        saved.update(access_token=token, expires_at=started + lifetime)
        if 'refresh_token' in result:
            saved['refresh_token'] = _text(result['refresh_token'], 8192)
        elif 'refresh_token' in config:
            saved['refresh_token'] = config['refresh_token']
        return saved
    except Exception:
        # Never pass provider payloads or request diagnostics to the panel.
        raise ValueError('oauth_exchange_failed') from None


async def access(credential: dict, endpoint: str) -> tuple[str, dict]:
    if credential['endpoint'] != endpoint:
        raise ValueError('oauth_resource_changed')
    remaining = credential['expires_at'] - time()
    if remaining <= 30 and credential.get('refresh_token'):
        credential = await _exchange(credential, {'grant_type': 'refresh_token',
                                                 'refresh_token': credential['refresh_token']})
    elif remaining <= 0:
        raise ValueError('oauth_login_required')
    return credential['access_token'], credential
