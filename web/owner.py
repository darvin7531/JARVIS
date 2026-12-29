"""One owner, private state; authentication material stays outside Core backups."""
import asyncio
import base64
import collections
import hashlib
import hmac
import json
import os
import secrets
import tempfile
import time

import pyotp
from aiohttp import web


def atomic(path, value):
    fd, tmp = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, 'w') as f:
            json.dump(value, f)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)


def derive(password, salt):
    return hashlib.scrypt(password.encode(), salt=bytes.fromhex(salt), n=65536, r=8,
                          p=1, maxmem=96 * 1024**2).hex()


def fail(code='denied', status=403):
    return web.json_response({'error': code}, status=status)


class Owner:
    def __init__(self, state, secure):
        self.file = state / 'owner.json'
        self.invite = state / 'invite'
        self.secure = secure
        self.cookie = '__Host-jarvis' if secure else 'jarvis-local'
        self.profile = json.loads(self.file.read_bytes()) if self.file.exists() else None
        if not self.profile and not self.invite.is_file():
            raise SystemExit('Missing owner; run init once.')
        self.lock = asyncio.Lock()
        self.token = None
        self.pending = None
        self.failures = collections.deque()
        self.counter = -1

    def authorized(self, request):
        supplied = request.cookies.get(self.cookie, '')
        now = time.monotonic()
        return (self.token is not None and supplied.isascii() and hmac.compare_digest(self.token, supplied)
                and now < self.until and now - self.seen < 1800)

    def info(self, request):
        active = self.authorized(request)
        return {'setup': not self.profile, 'active': active,
                'twofactor': bool(active and self.profile.get('totp'))}

    def verify_code(self, secret, code):
        if not isinstance(code, str) or not code.isascii() or len(code) != 6:
            return False
        now = int(time.time())
        if now // 30 <= self.counter or not pyotp.TOTP(secret).verify(code, for_time=now):
            return False
        self.counter = now // 30
        return True

    def issue(self):
        self.pending = None
        self.token = secrets.token_urlsafe(32)
        self.seen = time.monotonic()
        self.until = self.seen + 43200
        result = web.json_response({'ok': {'active': True, 'twofactor': bool(self.profile.get('totp'))}})
        result.set_cookie(self.cookie, self.token, httponly=True, secure=self.secure,
                          path='/', samesite='Strict', max_age=43200)
        self.failures.clear()
        return result

    async def account(self, request, op, data):
        if self.lock.locked():
            return fail('busy', 429)
        async with self.lock:
            if op not in ('setup', 'login') and not self.authorized(request):
                return fail('login_required', 401)
            if op == 'logout':
                self.token = self.pending = None
                result = web.json_response({'ok': True})
                result.del_cookie(self.cookie, path='/')
                return result
            now = time.monotonic()
            while self.failures and now - self.failures[0] > 60:
                self.failures.popleft()
            if len(self.failures) >= 6:
                return fail('rate_limited', 429)
            self.failures.append(now)
            password = data.get('password')
            if not isinstance(password, str) or not 12 <= len(password) <= 256:
                return fail('password_length', 400)
            if op == 'setup' and not self.profile:
                invite = data.get('invite')
                if not isinstance(invite, str) or not invite.isascii() or not hmac.compare_digest(
                        invite, self.invite.read_text().strip()):
                    return fail()
                salt = secrets.token_hex(16)
                profile = {'salt': salt, 'hash': await asyncio.to_thread(derive, password, salt)}
                atomic(self.file, profile)
                self.profile = profile
                self.invite.unlink()
                return self.issue()
            if not self.profile or op == 'setup':
                return fail()
            digest = await asyncio.to_thread(derive, password, self.profile['salt'])
            if not hmac.compare_digest(digest, self.profile['hash']):
                return fail()
            totp = self.profile.get('totp')
            if totp and not self.verify_code(totp, data.get('code')):
                return fail()
            if op == 'login':
                return self.issue()
            if op == 'otp.begin' and not totp:
                self.pending = (base64.b32encode(secrets.token_bytes(20)).decode(), now + 300)
                return web.json_response({'ok': {'seed': self.pending[0]}})
            updated = self.profile.copy()
            if op == 'otp.enable' and not totp and self.pending and now < self.pending[1]:
                if not self.verify_code(self.pending[0], data.get('code')):
                    return fail()
                updated['totp'] = self.pending[0]
            elif op == 'otp.disable' and totp:
                updated.pop('totp')
            elif op == 'password':
                new = data.get('new')
                if not isinstance(new, str) or not 12 <= len(new) <= 256:
                    return fail('password_length', 400)
                updated['salt'] = secrets.token_hex(16)
                updated['hash'] = await asyncio.to_thread(derive, new, updated['salt'])
            else:
                return fail()
            atomic(self.file, updated)
            self.profile = updated
            return self.issue()
