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
    subprocess.run([cli, 'secret', 'init', '--store', store], check=True)
    for ref, token in tokens.items():
        subprocess.run([cli, 'secret', 'provision', '--store', store, '--ref', ref],
                       input=token, check=True)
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

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            calls.append(self.path == path and self.headers.get('Authorization') == auth)
            self.send_response(200)
            body = replies.pop(0)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def probe(expected, mode='https', **changes):
        inventory.write_text(json.dumps(plan | changes))
        result = subprocess.run([cli, 'diagnose', mode, inventory, store, '5000'],
                                capture_output=True, timeout=8)
        assert all(value not in result.stdout + result.stderr for value in tokens.values())
        assert b'private-response' not in result.stdout + result.stderr
        if expected == 'PASS':
            assert result.returncode == 0, (json.loads(result.stderr)['error'], len(calls))
            assert json.loads(result.stdout) == {'verdict': 'PASS'}
        else:
            assert result.returncode and not result.stdout and json.loads(result.stderr)['error'] == expected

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
        finally:
            server.shutdown()
            thread.join()
