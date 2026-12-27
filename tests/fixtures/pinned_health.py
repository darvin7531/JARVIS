"""One disposable TLS peer; never contact an external host."""
import base64
import hashlib
import http.server
import json
from pathlib import Path
import secrets
import ssl
import subprocess
import tempfile
import threading


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    store = root / 'store'
    inventory = root / 'inventory.json'
    cli = 'target/debug/jarvis'
    tokens = {ref: secrets.token_hex(32).encode() for ref in ('probe', 'other', 'docker', 'pve')}

    def provision(directory, credentials):
        subprocess.run([cli, 'secret', 'init', '--store', directory], check=True)
        for ref, token in credentials.items():
            subprocess.run([cli, 'secret', 'provision', '--store', directory, '--ref', ref],
                           input=token, check=True)

    provision(store, tokens)
    key, cert = root / 'key', root / 'cert'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt',
                    'ec_paramgen_curve:prime256v1', '-nodes', '-subj', '/CN=localhost',
                    '-keyout', key, '-out', cert], check=True)
    public = subprocess.check_output(['openssl', 'pkey', '-in', key, '-pubout', '-outform', 'DER'])
    pin = 'sha256//' + base64.b64encode(hashlib.sha256(public).digest()).decode()
    plan = dict(endpoint='https://127.0.0.1:18443/health', credential_ref='probe', pin=pin)
    calls = []
    path = '/health'
    auth = 'Bearer ' + tokens['probe'].decode()
    replies = [b'ready', b'ready', b'ready', b'private-response']
    status = 200
    release = threading.Event()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            calls.append(self.path == path and self.headers.get('Authorization') == auth)
            self.send_response(status)
            body = replies.pop(0)
            if body is None:
                release.wait(timeout=4)
                return
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def invoke(*args, timeout=8):
        result = subprocess.run([cli, *args], capture_output=True, timeout=timeout)
        assert all(value not in result.stdout + result.stderr for value in tokens.values())
        assert b'private-response' not in result.stdout + result.stderr
        return result

    def probe(expected, mode='https', **changes):
        inventory.write_text(json.dumps(plan | changes))
        result = invoke('diagnose', mode, inventory, store, '5000')
        if expected == 'PASS':
            assert result.returncode == 0, (json.loads(result.stderr)['error'], len(calls))
            assert json.loads(result.stdout) == {'verdict': 'PASS'}
        else:
            assert result.returncode and not result.stdout and json.loads(result.stderr)['error'] == expected

    def sample(expected, *responses, permissions=0o600, **changes):
        target = world / f'{mode}.json'
        target.write_text(json.dumps(plan | changes))
        target.chmod(permissions)
        calls.clear()
        replies[:] = [None if item is None else json.dumps(item).encode() for item in responses]
        release.clear()
        try:
            result = invoke('world', 'sample', world, timeout=2)
        finally:
            release.set()
        assert calls == [True] * len(responses) and not replies, (mode, expected, calls)
        if expected == 'denied':
            assert result.returncode and not result.stdout
        else:
            assert result.returncode == 0, (mode, expected, result.stderr)
            entities = json.loads(result.stdout)['entities']
            assert [(e['id'], e['state']) for e in entities] == [('db', expected)]

    with http.server.HTTPServer(('127.0.0.1', 18443), Handler) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            probe('PASS')
            probe('diagnostic_denied', pin='sha256//' + base64.b64encode(bytes(32)).decode())
            probe('diagnostic_denied', pin=plan['pin'] + ';' + plan['pin'])
            probe('diagnostic_denied', endpoint=plan['endpoint'] + '/other')
            probe('diagnostic_denied', credential_ref='other')
            assert calls == [True, True]
            probe('diagnostic_unverified')
            assert calls == [True] * 4

            container = 'a' * 64
            docker = dict(Id=container, State=dict(Status='running', Running=True),
                          Config=dict(Env=['private-response']))
            pve = dict(data=dict(vmid=901, status='running', uptime=7, name='private-response'))
            for mode, path, good, wrong, changed in [
                ('docker', f'/v1.45/containers/{container}/json', docker,
                 docker | dict(Id='b' * 64), docker | dict(State=dict(Status='exited', Running=False))),
                ('pve', '/api2/json/nodes/lab/lxc/901/status/current', pve,
                 dict(data=pve['data'] | dict(vmid=902)), dict(data=pve['data'] | dict(status='stopped'))),
            ]:
                prefix = 'PVEAPIToken=probe@pve!read=' if mode == 'pve' else 'Bearer '
                auth = prefix + tokens[mode].decode()
                plan.update(endpoint='https://127.0.0.1:18443' + path, credential_ref=mode)
                calls.clear()
                probe('diagnostic_denied', mode, credential_ref='probe')
                probe('diagnostic_denied', mode, endpoint=plan['endpoint'] + '/other')
                assert not calls
                for first, second, verdict in [
                    (good, good, 'PASS'), (wrong, wrong, 'diagnostic_unverified'),
                    (good, changed, 'diagnostic_unverified'),
                ]:
                    if mode == 'pve' and verdict == 'PASS':
                        second = dict(data=good['data'] | dict(uptime=8))
                    replies[:] = [json.dumps(item).encode() for item in (first, second)]
                    probe(verdict, mode)
                    assert not replies
                assert calls == [True] * 6
                replies[:] = [json.dumps(changed).encode()] * 2
                probe('diagnostic_unverified', mode)
                assert not replies and calls == [True] * 8

                world = root / mode
                world.mkdir(mode=0o700)
                entity = dict(id='db', source=dict(kind=mode), ttl_ms=10000)
                config = world / 'world.json'
                config.write_text(json.dumps(dict(entities=[entity])))
                config.chmod(0o600)
                sample('denied')  # No local secret store yet.
                provision(world / 'secrets', {mode: tokens[mode]})
                sample('denied', permissions=0o644)
                sample('denied', permissions=0o700)
                sample('denied', endpoint=plan['endpoint'] + '/other')
                sample('denied', credential_ref='other')
                sample('denied', pin=pin + ';' + pin)
                sample('up', good, good)
                sample('down', changed, changed)
                sample('unknown', changed, good)
                sample('unknown', wrong, wrong)
                if mode == 'docker':
                    wrong_down = changed | dict(Id='b' * 64)
                    ambiguous = docker | dict(State=dict(Status='exited', Running=True))
                    malformed = docker | dict(State=[False, 'exited'])
                else:
                    wrong_down = dict(data=dict(vmid=902, status='stopped'))
                    ambiguous = dict(data=dict(vmid=901, status='paused'))
                    malformed = dict(data=[901, 'stopped'])
                for invalid in (wrong_down, ambiguous, malformed):
                    sample('unknown', invalid, invalid)
                status = 503
                sample('unknown', changed, changed)
                status = 200
                sample('unknown', pin='sha256//' + base64.b64encode(bytes(32)).decode())
                sample('unknown', changed, None)  # No response to the confirming GET.
        finally:
            server.shutdown()
            thread.join()
