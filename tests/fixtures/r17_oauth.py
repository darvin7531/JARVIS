"""Exercise the MCP OAuth client without contacting an authorization server."""
import base64
import hashlib
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch
from urllib.parse import parse_qsl, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
import mcp_oauth as oauth

ENDPOINT = 'https://tools.example.org/mcp'
ORIGIN = 'https://panel.example.org'
SETTINGS = {'auth_url': 'https://login.example.org/authorize',
            'token_url': 'https://login.example.org/token',
            'client_id': 'panel', 'scope': 'read offline_access'}
TOKENS = {'access_token': 'fixture.bearer', 'token_type': 'Bearer', 'expires_in': 600,
          'refresh_token': 'fixture-refresh'}


class OAuth(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.post = self.enterContext(patch.object(oauth, 'post', return_value=json.dumps(TOKENS).encode()))

    async def test_authorize(self):
        url, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
        self.assertEqual(url.split('?')[0], SETTINGS['auth_url'])
        params = dict(parse_qsl(urlsplit(url).query, strict_parsing=True))
        other, _ = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
        self.assertNotIn(params['state'], other)
        self.assertNotIn(params['code_challenge'], other)
        credential = await oauth.finish(private, 'fixture-code', params['state'])
        self.post.assert_awaited_once()
        dest, fields, headers, limit = self.post.await_args.args
        self.assertEqual(dest, SETTINGS['token_url'])
        self.assertNotIn('Authorization', headers)
        self.assertTrue(0 < limit <= 65536)
        verifier = fields.pop('code_verifier')
        self.assertRegex(verifier, r'^[A-Za-z0-9._~-]{43,128}$')
        self.assertNotIn(verifier, url)
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip('=')
        callback = ORIGIN + '/oauth/callback'
        self.assertEqual(params, {'response_type': 'code', 'state': params['state'],
            'resource': ENDPOINT, 'redirect_uri': callback, 'client_id': 'panel',
            'scope': SETTINGS['scope'], 'code_challenge_method': 'S256', 'code_challenge': challenge})
        self.assertEqual(fields, {'grant_type': 'authorization_code', 'code': 'fixture-code',
            'client_id': 'panel', 'redirect_uri': callback, 'resource': ENDPOINT})
        self.assertNotIn(verifier, json.dumps(credential))
        self.assertNotIn('fixture-code', json.dumps(credential))
        self.assertEqual(await oauth.access(credential, ENDPOINT), ('fixture.bearer', credential))
        with self.assertRaises(ValueError):
            await oauth.finish(private, 'fixture-code', params['state'])
        self.post.assert_awaited_once()

    async def test_state_and_expiry_before_exchange(self):
        for state in ('', 'wrong', 'α', None):
            _, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
            with self.assertRaises(ValueError):
                await oauth.finish(private, 'code', state)
        _, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
        with patch.object(oauth, 'monotonic', return_value=float('inf')):
            with self.assertRaises(ValueError):
                await oauth.finish(private, 'code', private['state'])
        self.post.assert_not_awaited()

    async def test_pinned_refresh_and_rotation(self):
        settings = dict(SETTINGS, client_secret='private:fixture+', client_id='test:id')
        url, private = oauth.begin(ENDPOINT, 'http://127.0.0.1:8787', settings)
        self.assertNotIn('private', url)
        settings['token_url'] = 'https://other.example.org/token'
        saved = await oauth.finish(private, 'code', private['state'])
        basic = 'Basic ' + base64.b64encode(b'test%3Aid:private%3Afixture%2B').decode()
        self.assertEqual(self.post.await_args.args[2]['Authorization'], basic)
        self.assertNotIn('client_secret', self.post.await_args.args[1])
        self.post.reset_mock()
        for expiry in (saved['expires_at'], 0):
            with self.assertRaises(ValueError):
                await oauth.access(dict(saved, expires_at=expiry), ENDPOINT + '/other')
        self.post.assert_not_awaited()
        self.post.return_value = json.dumps(dict(TOKENS, access_token='new', refresh_token='rotated',
            token_url=settings['token_url'], id_token='discard-me')).encode()
        bearer, fresh = await oauth.access(dict(saved, expires_at=0), ENDPOINT)
        self.assertEqual(bearer, 'new')
        self.assertNotIn('discard-me', json.dumps(fresh))
        dest, fields, headers, _ = self.post.await_args.args
        self.assertEqual(dest, SETTINGS['token_url'])
        self.assertEqual(headers['Authorization'], basic)
        self.assertEqual(fields, {'grant_type': 'refresh_token', 'refresh_token': 'fixture-refresh',
                                  'resource': ENDPOINT})
        self.post.return_value = b'{"access_token":"last","token_type":"bearer","expires_in":120}'
        _, last = await oauth.access(dict(fresh, expires_at=0), ENDPOINT)
        self.assertEqual(self.post.await_args.args[0], SETTINGS['token_url'])
        self.assertEqual(self.post.await_args.args[1]['refresh_token'], 'rotated')
        self.assertEqual(last['refresh_token'], 'rotated')

    async def test_reject_unsafe_settings(self):
        for bad in ('http://login.example.org/', 'https://127.0.0.1/token',
                    'https://login.example.org/token?next=x', 'https://user@login.example.org/token'):
            for field in ('auth_url', 'token_url'):
                with self.assertRaises(ValueError):
                    oauth.begin(ENDPOINT, ORIGIN, dict(SETTINGS, **{field: bad}))
            with self.assertRaises(ValueError):
                oauth.begin(bad, ORIGIN, SETTINGS)
        for bad in ('http://panel.example.org', ORIGIN + '/path', ORIGIN + '?next=x'):
            with self.assertRaises(ValueError):
                oauth.begin(ENDPOINT, bad, SETTINGS)
        self.post.assert_not_awaited()

    async def test_fail_closed(self):
        for change in ({'token_type': 'MAC'}, {'access_token': 'bad\r\nheader'}, {'expires_in': True},
                       {'expires_in': 0}, {'expires_in': None}, {'expires_in': 10**400}, {'refresh_token': []},
                       {'resource': ENDPOINT + '/other'}, {'error': 'fixture-error'}):
            self.post.return_value = json.dumps(dict(TOKENS, **change)).encode()
            _, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
            with self.assertRaises(ValueError) as failed:
                await oauth.finish(private, 'code', private['state'])
            self.assertNotIn('fixture', str(failed.exception))
        self.post.return_value = b'not-json: fixture-refresh'
        _, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
        with self.assertRaises(ValueError) as failed:
            await oauth.finish(private, 'code', private['state'])
        self.assertNotIn('fixture', str(failed.exception))
        self.post.return_value = b'{"access_token":"short","token_type":"Bearer","expires_in":60}'
        _, private = oauth.begin(ENDPOINT, ORIGIN, SETTINGS)
        saved = await oauth.finish(private, 'code', private['state'])
        self.post.reset_mock()
        with self.assertRaises(ValueError):
            await oauth.access(dict(saved, expires_at=0), ENDPOINT)
        self.post.assert_not_awaited()
        self.post.side_effect = OSError('fixture-refresh')
        with self.assertRaises(ValueError) as failed:
            await oauth.access(dict(saved, expires_at=0, refresh_token='fixture-refresh'), ENDPOINT)
        self.assertNotIn('fixture', str(failed.exception))


if __name__ == '__main__':
    unittest.main()
