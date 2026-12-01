#!/usr/bin/env python3
"""Black-box catalog cache regression using a real Redis-protocol service (stdlib).

    REDIS_URL=redis://127.0.0.1:6379/0 python3 scripts/redis-cache-smoke.py target/debug/lune

KVROCKS_URL is also accepted. REDIS_KEY_PREFIX can supply a base for the two
unique test namespaces. Lune's API drives reads and invalidations; read-only
Redis SCAN/PTTL samples verify physical keys and expiration independently.
"""
import contextlib
import os
from pathlib import Path
import re
import secrets
import select
import signal
import socket
import socketserver
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, unquote, urlsplit

sys.dont_write_bytecode = True
from smoke import CONFIG, FILM_ID, HOST, KEY, TITLE, Client, FixtureHandler, Lune, Upstream, arguments, check

ADMIN = '/api/admin/cache'
KINDS = ('search', 'live', 'vod')


class CountedCMS(FixtureHandler):
    def do_GET(self):
        uri = urlsplit(self.path)
        if uri.path == '/channels.m3u':
            kind = 'live'
        elif 'wd' in parse_qs(uri.query):
            kind = 'search'
        else:
            kind = 'vod'
        with self.server.count_lock:
            self.server.counts[kind] += 1
        super().do_GET()


@contextlib.contextmanager
def upstream_fixture(root):
    with Upstream(root) as upstream:
        upstream.RequestHandlerClass = CountedCMS
        upstream.counts = dict.fromkeys(KINDS, 0)
        upstream.count_lock = threading.Lock()
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        try:
            yield upstream
        finally:
            upstream.shutdown()
            thread.join()


@contextlib.contextmanager
def site(root, binary, env_name, url, prefix):
    root.mkdir()
    app = Lune(root, binary)
    app.env.update({env_name: url, 'REDIS_KEY_PREFIX': prefix})
    try:
        app.start()
        app.login().close()
        yield app
    finally:
        app.stop()


def configure(app, upstream, ttl):
    cfg = upstream.config()
    cfg['api_site'] = {'fast': cfg['api_site']['fast']}
    cfg['cache_time'] = ttl
    app.client.json(CONFIG, method='PUT', data=cfg)
    return cfg


def restart(app):
    app.stop()
    app.start()


def clear(app, kind):
    response = app.client.json(ADMIN + '?type=' + kind, method='DELETE')
    check(response.get('success') is True, f'owner could not clear {kind}: {response}')


def stats(app):
    data = app.client.json(ADMIN)['data']
    check(data['backend'] == 'redis', 'Redis-protocol backend is not active')
    for field in (*KINDS, 'total', 'bytes', 'maxBytes', 'expired', 'remoteHits', 'remoteErrors'):
        check(isinstance(data[field], int) and data[field] >= 0, f'invalid cache statistic {field}')
    check(sum(data[k] for k in KINDS) == data['total'], 'per-kind memory counts do not add up')
    return data


def read_catalog(app, upstream, misses, stage):
    """Validate each public response and whether that call had to reach its origin."""
    for kind in KINDS:
        with upstream.count_lock:
            before = upstream.counts[kind]
        if kind == 'search':
            rows = app.client.json('/api/search?q=' + TITLE)['results']
            check([(r['source'], r['title']) for r in rows] == [('fast', TITLE)], f'{stage}: search results')
        elif kind == 'live':
            rows = app.client.json('/api/live/channels?source=local')['data']
            check([r['url'] for r in rows] == [upstream.origin + '/media/live.m3u8'], f'{stage}: M3U URL')
        else:
            row = app.client.json('/api/detail?source=fast&id=' + FILM_ID)
            check(row['title'] == TITLE and row['episodes'] == [upstream.origin + '/media/film.mp4'],
                  f'{stage}: playable VOD detail')
        with upstream.count_lock:
            calls = upstream.counts[kind] - before
        check((calls > 0) == (kind in misses),
              f'{stage}: {kind} expected {"miss" if kind in misses else "hit"}, observed {calls} upstream requests')


def save_favorite(app, title):
    favorite = {'title': title, 'source_name': 'Observatory', 'total_episodes': 1}
    app.client.json('/api/favorites', method='POST', data={'key': KEY, 'favorite': favorite})


def check_sql(app, cfg, title):
    check(app.client.json('/api/session')['username'] == app.owner, 'owner session lost')
    check(app.client.json(CONFIG) == cfg, 'SQL config changed during cache operations')
    check(app.client.json('/api/favorites')[KEY]['title'] == title, 'SQL favorite changed during cache operations')


class ForwardCache(socketserver.BaseRequestHandler):
    """Only this local connection is interrupted. The supplied service stays online."""
    def handle(self):
        if self.server.offline.is_set():
            return
        try:
            with socket.create_connection(self.server.destination, timeout=3) as remote:
                pair = (self.request, remote)
                while not self.server.offline.is_set():
                    readable, _, _ = select.select(pair, [], [], 0.1)
                    if self.server.offline.is_set():
                        return
                    for source in readable:
                        data = source.recv(65536)
                        if not data:
                            return
                        (remote if source is self.request else self.request).sendall(data)
        except OSError:
            return


@contextlib.contextmanager
def cache_connection(url):
    address = urlsplit(url)
    if address.scheme != 'redis' or not address.hostname:
        raise SystemExit('Use a redis://host[:port][/db] TCP test endpoint for the outage fixture.')
    with socketserver.ThreadingTCPServer((HOST, 0), ForwardCache) as relay:
        relay.daemon_threads = True
        relay.offline = threading.Event()
        relay.destination = (address.hostname, address.port or 6379)
        # Retain the real ACL credentials, DB index and options through the relay.
        credentials, sep, _ = address.netloc.rpartition('@')
        netloc = f'{credentials}{sep}{HOST}:{relay.server_address[1]}'
        thread = threading.Thread(target=relay.serve_forever, daemon=True)
        thread.start()
        try:
            yield address._replace(netloc=netloc).geturl(), relay.offline
        finally:
            relay.offline.set()
            relay.shutdown()
            thread.join()


def read_resp(stream):
    """The probe uses only AUTH/SELECT and read-only SCAN/PTTL (RESP2)."""
    line = stream.readline()
    check(line.endswith(b'\r\n'), 'incomplete Redis response')
    tag, value = line[:1], line[1:-2]
    if tag == b'+':
        return value
    if tag == b':':
        return int(value)
    if tag == b'*':
        return [read_resp(stream) for _ in range(int(value))]
    if tag == b'$':
        n = int(value)
        check(n >= 0, 'unexpected null in Redis response')
        data = stream.read(n)
        check(len(data) == n and stream.read(2) == b'\r\n', 'incomplete Redis bulk string')
        return data
    raise AssertionError('Redis probe failed: ' + value.decode(errors='replace'))


@contextlib.contextmanager
def read_only_probe(url):
    address = urlsplit(url)
    with socket.create_connection((address.hostname, address.port or 6379), timeout=4) as conn, \
            conn.makefile('rb') as stream:
        def command(*args):
            parts = [str(arg).encode() for arg in args]
            cmd = [f'*{len(parts)}\r\n'.encode()]
            for part in parts:
                cmd.extend([f'${len(part)}\r\n'.encode(), part, b'\r\n'])
            conn.sendall(b''.join(cmd))
            return read_resp(stream)

        if address.password is not None:
            auth = [unquote(address.username)] if address.username else []
            command('AUTH', *auth, unquote(address.password))
        if address.path.strip('/'):
            command('SELECT', int(address.path.strip('/')))
        yield command


def physical_keys(command, namespace):
    prefix = namespace + ':catalog:v1:'
    cursor = '0'
    keys = set()
    while True:
        cursor_bytes, batch = command('SCAN', cursor, 'MATCH', prefix + '*', 'COUNT', 200)
        for raw in batch:
            key = raw.decode('ascii')
            kind, generation, digest = key.removeprefix(prefix).split(':')
            check(key.startswith(prefix) and kind in KINDS and generation and digest, 'unexpected physical key')
            keys.add(key)
        cursor = cursor_bytes.decode('ascii')
        if cursor == '0':
            return keys


def request_identities(keys):
    identities = set()
    for key in keys:
        _, kind, _, digest = key.rsplit(':', 3)
        identities.add((kind, digest))
    return identities


def exercise(app, neighbor, upstream, offline, probe):
    cfg = configure(app, upstream, 300)
    other_cfg = configure(neighbor, upstream, 300)
    save_favorite(app, 'Primary favorite')
    save_favorite(neighbor, 'Neighbor favorite')
    read_catalog(app, upstream, KINDS, 'cold primary')
    read_catalog(app, upstream, (), 'warm primary')
    restart(app)
    before = stats(app)
    read_catalog(app, upstream, (), 'primary after restart')
    warm = stats(app)
    check(warm['remoteHits'] >= before['remoteHits'] + 3 and all(warm[k] > 0 for k in KINDS),
          'three cold memory reads did not produce remote hits and populate L1')
    read_catalog(neighbor, upstream, KINDS, 'cold neighbor with identical source URLs')
    restart(neighbor)
    read_catalog(neighbor, upstream, (), 'neighbor after restart')
    namespace = app.env['REDIS_KEY_PREFIX']
    app.env['REDIS_KEY_PREFIX'] = namespace + '-other'
    restart(app)
    read_catalog(app, upstream, KINDS, 'same SQL database with another prefix')
    app.env['REDIS_KEY_PREFIX'] = namespace
    restart(app)
    read_catalog(app, upstream, (), 'restored original prefix')
    print(f'PASS  Restart produced {warm["remoteHits"] - before["remoteHits"]} remote hits; '
          'SQL database and prefix isolation verified separately', flush=True)

    visitor = Client(app.client.origin)
    visitor.open(ADMIN + '?type=all', method='DELETE', status=401).close()
    secret = secrets.token_urlsafe(18)
    visitor.json('/api/register', method='POST', data={'username': 'viewer', 'password': secret, 'confirmPassword': secret})
    visitor.open(ADMIN + '?type=all', method='DELETE', status=403).close()
    restart(app)
    read_catalog(app, upstream, (), 'rejected clear')
    for kind in KINDS:
        clear(app, kind)
        read_catalog(app, upstream, (kind,), 'clear ' + kind)
        restart(app)
        read_catalog(app, upstream, (), 'persisted ' + kind + ' generation')
    clear(app, 'all')
    restart(app)
    read_catalog(app, upstream, KINDS, 'clear all')
    restart(neighbor)
    read_catalog(neighbor, upstream, (), 'neighbor after another site cleared all')
    check_sql(app, cfg, 'Primary favorite')
    check_sql(neighbor, other_cfg, 'Neighbor favorite')
    print('PASS  Owner-only and per-kind invalidation, foreign site survives clear-all, SQL retained', flush=True)

    offline.set()
    clear(app, 'all')
    read_catalog(app, upstream, KINDS, 'cache connection interrupted')
    errors = stats(app)['remoteErrors']
    check(errors > 0, 'outage did not count remote errors')
    read_catalog(app, upstream, (), 'local fallback while Redis is offline')
    check_sql(app, cfg, 'Primary favorite')
    save_favorite(app, 'Saved while cache offline')
    restart(app)
    read_catalog(app, upstream, KINDS, 'fresh Lune with backend offline')
    check_sql(app, cfg, 'Saved while cache offline')
    offline.clear()
    restart(app)
    check_sql(app, cfg, 'Saved while cache offline')
    read_catalog(app, upstream, KINDS, 'restored Redis must not resurrect pre-clear entries')
    restart(app)
    read_catalog(app, upstream, (), 'remote cache populated after recovery')
    print(f'PASS  Clear while disconnected, {errors} remote error(s), local fallback, offline startup and SQL recovery', flush=True)

    ttl = 4
    configure(app, upstream, ttl)
    older = physical_keys(probe, namespace)
    read_catalog(app, upstream, KINDS, 'short TTL fill')
    read_catalog(app, upstream, (), 'short TTL hit')
    keys = physical_keys(probe, namespace) - older
    check({k.rsplit(':', 3)[1] for k in keys} == set(KINDS), 'missing per-kind remote keys')
    clear(app, 'all')
    remaining = [probe('PTTL', k) for k in keys]
    check(all(0 < ms <= ttl * 1000 for ms in remaining), 'cleared keys must retain their original TTL')
    read_catalog(app, upstream, KINDS, 'rotated short TTL generations')
    rotated = physical_keys(probe, namespace) - older - keys
    # Requests are identical. Only the generation of each physical key should change.
    check(request_identities(rotated) == request_identities(keys), 'clear changed key identity beyond the generation')
    app.stop()
    time.sleep(ttl + 0.25)
    check(all(probe('PTTL', k) == -2 for k in keys | rotated), 'old or active entries did not expire physically')
    app.start()
    read_catalog(app, upstream, KINDS, 'active short TTL entries expired across downtime')
    print(f'PASS  {len(keys)} old keys retained {min(remaining)}–{max(remaining)} ms of a {ttl}s TTL; '
          'old and active generations expired during downtime', flush=True)


def run(binary):
    env_name = next((key for key in ('REDIS_URL', 'KVROCKS_URL') if os.environ.get(key)), None)
    if not env_name:
        raise SystemExit('Set REDIS_URL or KVROCKS_URL to a running Redis-protocol TCP service.')
    url = os.environ[env_name]
    prefix = os.environ.get('REDIS_KEY_PREFIX') or 'lune-smoke'
    check(re.fullmatch(r'[A-Za-z0-9_:.-]+', prefix), 'invalid test prefix')
    namespace = prefix[:100] + '-' + secrets.token_hex(6)
    with tempfile.TemporaryDirectory(prefix='lune-redis-smoke-') as tmp, cache_connection(url) as (proxied, offline):
        root = Path(tmp)
        with upstream_fixture(root) as upstream, read_only_probe(url) as probe, \
                site(root / 'primary', binary, env_name, proxied, namespace) as app, \
                site(root / 'neighbor', binary, env_name, proxied, namespace) as neighbor:
            exercise(app, neighbor, upstream, offline, probe)
            clear(app, 'all')
            clear(neighbor, 'all')


if __name__ == '__main__':
    def terminate(_signum, _frame):
        raise SystemExit(143)

    signal.signal(signal.SIGTERM, terminate)
    run(arguments(__doc__).binary)
