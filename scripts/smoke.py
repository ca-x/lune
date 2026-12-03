#!/usr/bin/env python3
"""Exercise a standalone Lune binary with loopback-only fixtures (Python stdlib).

    python3 scripts/smoke.py target/release/lune
    python3 scripts/browser-smoke.py target/release/lune  # optional media and UI checks
"""

import argparse
import contextlib
import http.cookiejar
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
from html.parser import HTMLParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import HTTPCookieProcessor, ProxyHandler, Request, build_opener


HOST = '127.0.0.1'
TITLE = 'Lunation'
MOVIE_CATEGORY = 'Movies'
FILM_ID = '71'
KEY = 'fast+' + FILM_ID
CONFIG = '/api/admin/config_file'


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def arguments(description, browser=False):
    parser = argparse.ArgumentParser(description=description, formatter_class=argparse.RawDescriptionHelpFormatter)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument('binary', nargs='?', type=Path, help='path to the built Lune executable')
    group.add_argument('--binary', dest='binary_option', type=Path, metavar='PATH')
    if browser:
        parser.add_argument('--chromium', type=Path, help='use this installed Chromium executable')
    args = parser.parse_args()
    args.binary = (args.binary or args.binary_option).resolve()
    if not args.binary.is_file() or not os.access(args.binary, os.X_OK):
        parser.error(f'expected an executable file at {args.binary}')
    return args


class Upstream(ThreadingHTTPServer):
    def __init__(self, media_dir):
        super().__init__((HOST, 0), FixtureHandler)
        self.origin = f'http://{HOST}:{self.server_port}'
        self.media_dir = media_dir
        self.media_requested = {ext: threading.Event() for ext in ('.mp4', '.m3u8', '.ts')}
        self.slow_started = threading.Event()
        self.release_slow = threading.Event()
        self.release_slow.set()

    def config(self):
        return {
            'api_site': {key: {'name': label, 'api': f'{self.origin}/cms/{key}'}
                         for key, label in [('fast', 'Observatory'), ('slow', 'Archive'), ('broken', 'Offline')]},
            'lives': {'local': {'name': 'Lune TV', 'url': f'{self.origin}/channels.m3u'}},
            'SiteConfig': {'SiteName': 'Lune', 'FluidSearch': True, 'SearchDownstreamMaxPage': 1},
            'cache_time': 0,
        }


class FixtureHandler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def reply(self, data, content_type, status=200, headers=None):
        self.send_response(status)
        self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(data)))
        self.send_header('Access-Control-Allow-Origin', '*')
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(data)

    def do_GET(self):
        req = urlsplit(self.path)
        if req.path == '/channels.m3u':
            m3u = '#EXTM3U\n#EXTINF:-1 tvg-id="one" group-title="Local",Lune One\nmedia/live.m3u8\n'
            self.reply(m3u.encode(), 'application/x-mpegurl')
        elif req.path in ('/cms/fast', '/cms/slow'):
            self.cms(req.path.rsplit('/', 1)[-1], dict(parse_qs(req.query)))
        elif req.path == '/cms/broken':
            self.reply(b'source offline', 'text/plain', 503)
        elif re.fullmatch(r'/media/(?:film\.mp4|live\.m3u8|part\d+\.ts)', req.path):
            self.media(self.server.media_dir / req.path.rsplit('/', 1)[-1])
        else:
            self.send_error(404)

    def cms(self, source, query):
        if source == 'slow' and 'wd' in query:
            self.server.slow_started.set()
            if not self.server.release_slow.wait(8):
                self.send_error(504, 'test did not observe a fast result')
                return
        title = TITLE if source == 'fast' else TITLE + ' Archive'
        video = {'vod_id': int(FILM_ID), 'vod_name': title, 'vod_year': '2026',
                 'type_name': MOVIE_CATEGORY, 'vod_content': '<p>Generated test film</p>',
                 'vod_play_url': 'Feature$' + self.server.origin + '/media/film.mp4'}
        if query.get('ac') == ['list']:
            payload = {'class': [{'type_id': 7, 'type_name': MOVIE_CATEGORY}]}
        elif query.get('ac') == ['videolist']:
            rows = [video]
            if source == 'fast':
                rows.extend([{**video, 'vod_id': 72, 'vod_name': 'Zenith', 'vod_year': '2008'},
                             {**video, 'vod_id': 73, 'vod_name': 'Apparition', 'vod_year': '2014'}])
            term = query.get('wd', [''])[0].lower()
            ids = query['ids'][0].split(',') if 'ids' in query else None
            rows = [item for item in rows if (ids is None or str(item['vod_id']) in ids)
                    and term in item['vod_name'].lower()]
            if query.get('t', ['7']) != ['7'] or query.get('pg', ['1']) != ['1']:
                rows = []
            payload = {'list': rows, 'page': 1, 'pagecount': 1, 'total': len(rows)}
        else:
            self.send_error(400, 'unknown CMS action')
            return
        self.reply(json.dumps(payload).encode(), 'application/json')

    def media(self, path):
        if not path.is_file():
            self.send_error(404)
            return
        mime = {'.mp4': 'video/mp4', '.ts': 'video/mp2t', '.m3u8': 'application/vnd.apple.mpegurl'}
        data = path.read_bytes()
        headers = {'Accept-Ranges': 'bytes'}
        status = 200
        if byte_range := self.headers.get('Range'):
            bounds = re.fullmatch(r'bytes=(\d+)-(\d*)', byte_range)
            if not bounds or int(bounds[1]) >= len(data):
                self.send_error(416)
                return
            start = int(bounds[1])
            end = min(int(bounds[2]) if bounds[2] else len(data) - 1, len(data) - 1)
            if end < start:
                self.send_error(416)
                return
            headers['Content-Range'] = f'bytes {start}-{end}/{len(data)}'
            data = data[start:end + 1]
            status = 206
        self.server.media_requested[path.suffix].set()
        self.reply(data, mime[path.suffix], status, headers)


class Client:
    def __init__(self, origin):
        self.origin = origin
        self.cookies = http.cookiejar.CookieJar()
        self.http = build_opener(ProxyHandler({}), HTTPCookieProcessor(self.cookies))

    def open(self, path, method='GET', data=None, status=200, headers=None):
        headers = dict(headers or {})
        if data is not None:
            data = json.dumps(data).encode()
            headers['Content-Type'] = 'application/json'
        req = Request(self.origin + path, method=method, data=data, headers=headers)
        try:
            response = self.http.open(req, timeout=12)
        except HTTPError as error:
            response = error
        if response.status != status:
            with response:
                detail = response.read(300).decode(errors='replace')
            raise AssertionError(f'{method} {path}: expected HTTP {status}, got {response.status}: {detail}')
        return response

    def json(self, path, **options):
        with self.open(path, **options) as response:
            return json.load(response)


class Lune:
    def __init__(self, root, binary):
        self.cwd = root / 'empty'
        self.cwd.mkdir()
        self.binary = root / 'bin' / binary.name
        self.binary.parent.mkdir()
        shutil.copy2(binary, self.binary)
        with socket.socket() as probe:
            probe.bind((HOST, 0))
            port = probe.getsockname()[1]
        self.client = Client(f'http://{HOST}:{port}')
        self.owner = 'smoke_' + secrets.token_hex(4)
        self.secret = secrets.token_urlsafe(18)
        self.env = {key: os.environ[key] for key in ('PATH', 'SYSTEMROOT', 'LD_LIBRARY_PATH') if key in os.environ}
        self.env.update(HOST=HOST, PORT=str(port), USERNAME=self.owner, PASSWORD=self.secret,
                        DATABASE_URL=f'sqlite://{root.as_posix()}/lune.sqlite3?mode=rwc',
                        HOME=str(root), NO_PROXY='*', RUST_LOG='lune=info')
        self.log = root / 'lune.log'
        self.process = None

    def start(self):
        with self.log.open('ab') as log:
            self.process = subprocess.Popen([str(self.binary)], env=self.env, cwd=self.cwd,
                                            stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline and self.process.poll() is None:
            try:
                if self.client.json('/healthz').get('status') == 'ok':
                    return
            except (URLError, OSError):
                pass
            time.sleep(0.05)
        raise RuntimeError('Lune failed to start:\n' + self.log.read_text(errors='replace')[-2000:])

    def stop(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)

    def login(self):
        return self.client.open('/api/login', method='POST', data={'username': self.owner, 'password': self.secret})


@contextlib.contextmanager
def setup(binary):
    # CI cancellation should unwind the same child-process cleanup as Ctrl-C.
    def terminated(signum, _frame):
        raise SystemExit(128 + signum)

    previous = signal.signal(signal.SIGTERM, terminated)
    try:
        with fixture(binary) as environment:
            yield environment
    finally:
        signal.signal(signal.SIGTERM, previous)


@contextlib.contextmanager
def fixture(binary):
    with tempfile.TemporaryDirectory(prefix='lune-smoke-') as directory:
        root = Path(directory)
        media_dir = root / 'media'
        media_dir.mkdir()
        with Upstream(media_dir) as upstream:
            app = Lune(root, binary)
            server = threading.Thread(target=upstream.serve_forever, daemon=True)
            server.start()
            try:
                app.start()
                yield app, upstream
            finally:
                upstream.release_slow.set()
                try:
                    app.stop()
                finally:
                    upstream.shutdown()
                    server.join()


class AssetLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.scripts = []
        self.styles = []

    def handle_starttag(self, tag, attrs):
        attr = dict(attrs)
        if tag == 'script' and attr.get('type') == 'module' and attr.get('src'):
            self.scripts.append(attr['src'])
        if tag == 'link' and 'stylesheet' in (attr.get('rel') or '').split():
            self.styles.append(attr.get('href'))


def embedded(client):
    with client.open('/') as page:
        index = page.read()
        check(page.headers.get_content_type() == 'text/html', 'expected HTML index')
        check('no-cache' in page.headers.get('Cache-Control', ''), 'index cache policy')
        check(page.headers.get('X-Content-Type-Options') == 'nosniff', 'missing nosniff')
        check(page.headers.get('Referrer-Policy') == 'same-origin', 'unexpected referrer policy')
    with client.open('/play?source=fast&id=' + FILM_ID) as deep_link:
        check(deep_link.read() == index, 'SPA deep link must return the embedded index')
    assets = AssetLinks()
    assets.feed(index.decode())
    check(assets.scripts and assets.styles, 'built index must load bundled JS and CSS')
    for path in assets.scripts + assets.styles:
        check(path and path.startswith('/assets/'), f'expected a bundled asset URL, got {path!r}')
        with client.open(path) as asset:
            content_type = asset.headers.get_content_type()
            check('javascript' in content_type if path in assets.scripts else content_type == 'text/css',
                  f'{path}: unexpected MIME type {content_type}')
            size = len(asset.read())
            check(size > 0, 'empty asset ' + path)
            check('immutable' in asset.headers.get('Cache-Control', ''), 'asset cache policy: ' + path)
            tag = asset.headers.get('ETag')
            check(tag, 'missing asset ETag: ' + path)
        with client.open(path, status=304, headers={'If-None-Match': tag}) as cached:
            check(not cached.read(), '304 response must be empty')
        with client.open(path, method='HEAD') as head:
            check(head.headers.get('Content-Length') == str(size) and not head.read(), 'asset HEAD: ' + path)
    for path in ['/assets/missing.js', '/api/unknown-smoke-route']:
        client.open(path, status=404).close()
    print('PASS  Embedded index, deep link, bundled JS/CSS, cache and security headers', flush=True)


def catalog(client, upstream):
    sites = client.json('/api/sources')
    check({s['key'] for s in sites} == {'fast', 'slow', 'broken'}, 'configured CMS sources')
    categories = client.json('/api/source-browser/categories?source=fast')['categories']
    check(categories == [{'type_id': 7, 'type_name': MOVIE_CATEGORY}], 'CMS category mapping')
    listing = client.json('/api/source-browser/list?source=fast&type_id=7&page=1')
    check(listing['source']['key'] == 'fast' and [(v['id'], v['title']) for v in listing['items']]
          == [(FILM_ID, TITLE), ('72', 'Zenith'), ('73', 'Apparition')], 'catalog list identity and source order')
    found = client.json('/api/source-browser/search?' + urlencode({'source': 'fast', 'q': TITLE}))
    check(found['source']['key'] == 'fast' and [v['title'] for v in found['items']] == [TITLE],
          'in-source search included results from another source')
    detail = client.json('/api/detail?' + urlencode({'source': 'fast', 'id': FILM_ID}))
    check(detail['title'] == TITLE and detail['episodes_titles'] == ['Feature'] and
          detail['episodes'] == [upstream.origin + '/media/film.mp4'], 'playable CMS detail')
    channel, = client.json('/api/live/channels?source=local')['data']
    check((channel['tvgId'], channel['name'], channel['group'], channel['url']) ==
          ('one', 'Lune One', 'Local', upstream.origin + '/media/live.m3u8'), 'relative M3U channel mapping')
    with client.open('/api/live/merged') as response:
        playlist = response.read().decode().splitlines()
        check(playlist[0] == '#EXTM3U' and channel['url'] in playlist, 'merged M3U')
    print('PASS  CMS catalog, category, detail and M3U channels', flush=True)


def sse_events(response):
    lines = []
    deadline = time.monotonic() + 20
    for raw in response:
        check(time.monotonic() < deadline, 'SSE did not finish within 20 seconds')
        line = raw.decode().rstrip('\r\n')
        if line.startswith('data:'):
            lines.append(line[5:].lstrip(' '))
        elif not line and lines:
            yield json.loads('\n'.join(lines))
            lines.clear()


def progressive_search(client, upstream):
    upstream.slow_started.clear()
    upstream.release_slow.clear()
    seen = []
    try:
        with client.open('/api/search/ws?q=' + TITLE, headers={'Accept': 'text/event-stream'}) as response:
            check(response.headers.get_content_type() == 'text/event-stream', 'expected SSE')
            for event in sse_events(response):
                seen.append(event)
                if event.get('source') == 'fast' and event['type'] == 'source_result':
                    check(upstream.slow_started.wait(3), 'slow search request never started')
                    check([v['title'] for v in event['results']] == [TITLE], 'missing fast result')
                    upstream.release_slow.set()
    finally:
        upstream.release_slow.set()
    check(seen and seen[0]['type'] == 'start' and seen[0]['totalSources'] == 3, 'SSE start')
    check(seen[-1]['type'] == 'complete' and seen[-1]['completedSources'] == 3
          and seen[-1]['totalResults'] == 2, 'SSE did not complete with two results')
    batches = [(e['source'], e['type']) for e in seen[1:-1]]
    check(sorted(batches) == [('broken', 'source_error'), ('fast', 'source_result'), ('slow', 'source_result')]
          and batches.index(('fast', 'source_result')) < batches.index(('slow', 'source_result')),
          f'unexpected source events: {batches}')
    rows = client.json('/api/search?q=' + TITLE)['results']
    check({(v['source'], v['title']) for v in rows} == {('fast', TITLE), ('slow', TITLE + ' Archive')},
          'aggregate search must retain both working sources')
    check(not client.json('/api/search?q=missing-title')['results'], 'unmatched search must be empty')
    print('PASS  Aggregate search and fast SSE delivery while slow CMS was blocked; broken source reported', flush=True)


def run(binary):
    with setup(binary) as (app, upstream):
        client = app.client
        embedded(client)
        client.open('/api/session', status=401).close()
        client.open(CONFIG, status=401).close()
        with app.login() as result:
            cookie = result.headers.get('Set-Cookie', '').lower()
            check('httponly' in cookie and 'samesite=lax' in cookie, 'session cookie attributes')
        with client.open('/api/session') as session:
            identity = json.load(session)
            check(identity['role'] == 'owner' and identity['username'] == app.owner, 'owner session')
            check('no-store' in session.headers.get('Cache-Control', ''), 'session cache policy')
        config = upstream.config()
        client.json(CONFIG, method='PUT', data=config)
        check(client.json(CONFIG) == config, 'raw configuration round trip')
        print('PASS  Login, owner session, private settings and raw config save', flush=True)
        catalog(client, upstream)
        progressive_search(client, upstream)
        favorite = {'title': TITLE, 'source_name': 'Observatory', 'total_episodes': 1}
        record = {**favorite, 'index': 1, 'play_time': 4, 'total_time': 12}
        client.json('/api/favorites', method='POST', data={'key': KEY, 'favorite': favorite})
        client.json('/api/playrecords', method='POST', data={'key': KEY, 'record': record})
        client.json('/api/searchhistory', method='POST', data={'keyword': TITLE})
        app.stop()
        app.start()
        check(client.json('/api/session')['username'] == app.owner, 'session lost across restart')
        check(client.json(CONFIG) == config, 'configuration lost across restart')
        for path, expected in [('favorites', favorite), ('playrecords', record)]:
            item = client.json('/api/' + path)[KEY]
            check(all(item[k] == v for k, v in expected.items()), path + ' lost across restart')
        check(client.json('/api/searchhistory') == [TITLE], 'search history lost across restart')
        client.json('/api/logout', method='POST', data={})
        client.open('/api/session', status=401).close()
        print('PASS  Process restart retained session, config, favorite, watch position and search history; logout', flush=True)


if __name__ == '__main__':
    run(arguments(__doc__).binary)
