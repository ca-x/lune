"""Run the adapter against two fresh loopback-only qBittorrent profiles, or serve them for UI tests."""
import argparse
import base64
from contextlib import ExitStack
import hashlib
from http.cookiejar import CookieJar
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from urllib.error import URLError
from urllib.parse import urlencode
from urllib.request import build_opener, HTTPCookieProcessor, ProxyHandler


def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def create(root, nox, stack):
    web, peer = port(), port()
    profile = root / 'qBittorrent' / 'config'
    profile.mkdir(parents=True)
    secret = secrets.token_urlsafe(24)
    salt = secrets.token_bytes(16)
    digest = hashlib.pbkdf2_hmac('sha512', secret.encode(), salt, 100000)
    encoded = ':'.join(base64.b64encode(x).decode() for x in (salt, digest))
    (profile / 'qBittorrent.conf').write_text(rf'''[LegalNotice]
Accepted=true
[Preferences]
WebUI\Address=127.0.0.1
WebUI\LocalHostAuth=true
WebUI\AuthSubnetWhitelistEnabled=false
WebUI\Username=admin
WebUI\Password_PBKDF2="@ByteArray({encoded})"
WebUI\UseUPnP=false
Connection\UPnP=false
[BitTorrent]
Session\DefaultSavePath={root}/downloads
Session\AddTorrentStopped=true
Session\DHTEnabled=false
Session\LSDEnabled=false
Session\PeXEnabled=false
Session\InterfaceAddress=127.0.0.1
Session\Interface=lo
[Network]
PortForwardingEnabled=false
''')
    daemon = subprocess.Popen([nox, f'--profile={root}', f'--webui-port={web}',
                               f'--torrenting-port={peer}'], stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              env={**os.environ, 'HOME': str(root)}, cwd=root)
    stack.callback(stop, daemon)
    endpoint = f'http://127.0.0.1:{web}'
    http = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()))
    connection = {'endpoint': endpoint, 'username': 'admin', 'password': secret}
    for _ in range(100):
        if daemon.poll() is not None:
            raise RuntimeError('qBittorrent exited during startup')
        try:
            with http.open(f'{endpoint}/api/v2/auth/login',
                           urlencode({'username': 'admin', 'password': secret}).encode(), timeout=2) as res:
                assert res.status == 204 or (res.status == 200 and res.read().strip() == b'Ok.')
            break
        except ConnectionError:
            time.sleep(.1)
        except URLError as err:
            if not isinstance(err.reason, ConnectionRefusedError):
                raise
            time.sleep(.1)
    else:
        raise RuntimeError('qBittorrent startup deadline expired')
    with http.open(endpoint + '/api/v2/app/preferences', timeout=2) as response:
        prefs = json.load(response)
        assert all(prefs[key] is False for key in ('dht', 'pex', 'lsd', 'upnp'))
        assert prefs['current_interface_address'] == '127.0.0.1'
    return connection, http


def magnet():
    # Infohash for our own one-piece payload. The magnet contains no tracker or external source.
    payload = secrets.token_bytes(32)
    info = (b'd6:lengthi32e4:name8:lune.txt12:piece lengthi16384e6:pieces20:'
            + hashlib.sha1(payload).digest() + b'e')
    return 'magnet:?xt=urn:btih:' + hashlib.sha1(info).hexdigest()


def tasks(target):
    connection, client = target
    with client.open(connection['endpoint'] + '/api/v2/torrents/info', timeout=2) as res:
        return [item['hash'] for item in json.load(res)]


def call(adapter, request, expected):
    result = subprocess.run([adapter], input=json.dumps(request).encode(), capture_output=True, timeout=20)
    assert result.returncode == (0 if expected in ('connected', 'submitted') else 1)
    assert json.loads(result.stdout) == {'status': expected} and not result.stderr


def start_lune(binary, adapter, root, stack, targets):
    # The optional end-to-end mode uses the repository's existing Lune HTTP fixture.
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'scripts'))
    from smoke import Lune
    app = Lune(root, binary.resolve())
    sibling = app.binary.with_name(adapter.name)
    shutil.copy2(adapter, sibling)
    stack.callback(app.stop)
    app.start()
    app.login().close()
    api = app.client.json
    query = '?expectedUser=' + app.owner
    base = '/api/qbittorrent/instances'
    api('/api/plugins' + query, method='PUT', data={'id': 'qbittorrent', 'enabled': True})
    assert api(base + query) == {'instances': []}
    connection = targets[0][0]
    assert api(base + '/test' + query, method='POST', data=connection) == {'ok': True}
    for draft, error in [({**connection, 'password': 'wrong'}, 'qbt_auth_rejected'),
                         ({**connection, 'endpoint': f'http://127.0.0.1:{port()}'}, 'qbt_unreachable')]:
        assert api(base + '/test' + query, method='POST', data=draft, status=502) == {'error': error}
    assert api(base + query) == {'instances': []}
    with socket.socket() as stalled:
        stalled.bind(('127.0.0.1', 0))
        stalled.listen(1)
        draft = {**connection, 'endpoint': f'http://127.0.0.1:{stalled.getsockname()[1]}'}
        assert api(base + '/test' + query, method='POST', data=draft, status=504) == {'error': 'qbt_timeout'}
    saved = []
    for label, (conn, _) in zip(('Alpha', 'Beta'), targets):
        row = api(base + query, method='POST', data={**conn, 'name': label}, status=201)
        saved.append(row)
        edit = base + '/' + row['id'] + '/test' + query
        assert api(edit, method='POST', data={'revision': row['revision']}) == {'ok': True}
        assert api(edit, method='POST', data={'revision': row['revision'], 'password': 'wrong'}, status=502) == {'error': 'qbt_auth_rejected'}
    assert api(base + query)['instances'] == saved
    discovery = '/api/downloads/providers' + query
    def choices():
        return next((p['instances'] for p in api(discovery)['providers'] if p['id'] == 'qbittorrent'), [])
    assert choices() == [{k: row[k] for k in ('id', 'name')} for row in saved]
    hidden = sibling.with_suffix('.disabled')
    sibling.rename(hidden)
    try:
        assert choices() == []
        assert api(base + '/test' + query, method='POST', data=connection, status=503) == {'error':'qbt_adapter_unavailable'}
    finally:
        hidden.rename(sibling)
    assert all(tasks(target) == [] for target in targets)
    return app, saved


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--nox', default='qbittorrent-nox')
    parser.add_argument('--adapter', type=Path, default=Path(__file__).resolve().parents[1] / 'target/debug/lune-qbittorrent')
    parser.add_argument('--lune', type=Path, help='also verify through the Lune HTTP routes and serve its /downloads page')
    parser.add_argument('--serve', action='store_true', help='leave two empty daemons running for 1 hour; print private fixture JSON path')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='lune-qbt-browser-') as tmp, ExitStack() as stack:
        root = Path(tmp)
        targets = [create(root / name, args.nox, stack) for name in ('alpha', 'beta')]
        magnets = [magnet(), magnet()]
        assert all(tasks(target) == [] for target in targets)
        for connection, _ in targets:
            call(args.adapter, {**connection, 'operation': 'probe'}, 'connected')
        call(args.adapter, {**targets[0][0], 'password': 'incorrect', 'operation': 'probe'}, 'login_failed')
        call(args.adapter, {**targets[0][0], 'endpoint': f'http://127.0.0.1:{port()}', 'operation': 'probe'}, 'unavailable')
        assert all(tasks(target) == [] for target in targets)
        if args.lune:
            app, saved = start_lune(args.lune, args.adapter, root, stack, targets)
        if args.serve:
            data = {'instances': [target[0] for target in targets], 'magnets': magnets}
            if args.lune:
                data['lune'] = {'page': app.client.origin + '/downloads', 'username': app.owner, 'password': app.secret}
            info = root / 'fixture.json'
            info.touch(mode=0o600)
            info.write_text(json.dumps(data, indent=2))
            print(f'Fixture ready: {info}', flush=True)
            time.sleep(3600)
            return
        for i, target in enumerate(targets):
            if args.lune:
                response = app.client.json('/api/downloads/tasks?expectedUser=' + app.owner, method='POST', data={
                    'provider': 'qbittorrent', 'instance': saved[i]['id'], 'magnet': magnets[i], 'origin': 'direct'})
                assert response == {'status': 'submitted'}
            else:
                call(args.adapter, {**target[0], 'operation': 'submit', 'magnet': magnets[i]}, 'submitted')
            for _ in range(30):
                if tasks(target) == [magnets[i].split(':')[-1]]:
                    break
                time.sleep(.1)
            assert tasks(target) == [magnets[i].split(':')[-1]]
            if i == 0:
                assert tasks(targets[1]) == []
        assert tasks(targets[0]) != tasks(targets[1])
        print('PASS two authenticated probes, bad credentials, unreachable host, two isolated magnet submissions')


if __name__ == '__main__':
    signal.signal(signal.SIGTERM, lambda *_: exit(0))
    main()
