#!/usr/bin/env python3
"""Exercise Rutis plugins through Lune HTTP with two accounts and loopback upstreams.

    python3 scripts/plugins-smoke.py target/debug/lune

Python stdlib. REDIS_URL or KVROCKS_URL optionally exercises a real protocol cache.
Each run creates an independent temporary SQLite database and cache key prefix.
"""
import base64
from collections import Counter
from contextlib import closing
import json
import os
import secrets
import sqlite3
import sys
import time
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import Request

sys.dont_write_bytecode = True
from smoke import CONFIG, FILM_ID, TITLE, Client, FixtureHandler, arguments, check, setup, sse_events

PLUGINS = '/api/plugins'
SMART = PLUGINS + '/smart-source/'
DETAIL = f'/api/detail?source=fast&id={FILM_ID}'
SEARCH = f'/api/search?source=fast&q={TITLE}'
LIVE = '/api/live/channels?source=fast'
EMBY = '/api/emby/fast'
NAS = '/api/nas'
NAS_TITLE = 'Lunation (2024) [douban-817].mp4'
MOVIE = b'plugin smoke range bytes'
SEGMENT = b'plugin smoke transport stream bytes'
PNG = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/l9sAAAAASUVORK5CYII=')
POSTER = {'douban': 'https://img9.doubanio.com/view/photo/public/p817.jpg',
          'bangumi': 'https://lain.bgm.tv/pic/cover/l/11/22/817.jpg'}
BUILTINS = {'openlist': 'tool', 'qbittorrent': 'tool',
            'nas-library': 'playback', 'magnet-player': 'playback',
            'resource-search': 'tool', 'remote-backup': 'tool', 'douban-catalog': 'metadata',
            'douban-data': 'metadata', 'douban-image': 'metadata', 'bangumi-data': 'metadata',
            'bangumi-image': 'metadata', 'smart-source': 'tool', 'server-video-download': 'tool', 'ai-recommend': 'tool', 'watch-together': 'tool',
            'parental-control': 'tool',
            'xiaoya': 'playback', 'dropbox': 'playback', 'pan123': 'playback', 'bing-wallpaper': 'appearance'}
DEFAULT_OFF = {'nas-library', 'magnet-player', 'watch-together', 'bing-wallpaper', 'ai-recommend',
               'openlist', 'xiaoya', 'dropbox', 'pan123', 'server-video-download', 'resource-search', 'parental-control'}
LABELS = {'cms:slow': '南站 Archive', 'cms:fast': 'North·观测台', 'iptv:fast': '海岸 Coast',
          'iptv:slow': '南站 Live', 'emby:fast': '家庭 Cinema'}
VIEWER = 'plugin_viewer'


class PluginUpstream(FixtureHandler):
    def do_CONNECT(self):
        # Observe the official TLS destination without opening any external connection.
        self.server.requests.append(('CONNECT', self.path))
        self.reply(b'offline fixture', 'text/plain', 502)

    def do_GET(self):
        request = urlsplit(self.path)
        path = request.path
        self.server.requests.append(('GET', path))
        if path.startswith('/emby/'):
            if self.headers.get('X-Emby-Token') != self.server.emby_key:
                self.reply(b'', 'text/plain', 401)
                return
            item = {'Id': FILM_ID, 'Name': 'Emby fixture', 'Type': 'Movie', 'MediaType': 'Video',
                    'MediaStreams': [{'Index': 1, 'Type': 'Audio', 'Language': 'en'}]}
            if path in ('/emby/Users/member/Views', '/emby/Users/member/Items'):
                self.reply(json.dumps({'Items': [item]}).encode(), 'application/json')
            elif path == f'/emby/Users/member/Items/{FILM_ID}':
                self.reply(json.dumps(item).encode(), 'application/json')
            elif path == f'/emby/Videos/{FILM_ID}/stream':
                self.reply(MOVIE, 'video/mp4')
            else:
                self.send_error(404)
        elif path.startswith('/mirror/'):
            check(not self.headers.get('Cookie') and not self.headers.get('Authorization'),
                  'unexpected credentials at metadata mirror')
            if path == '/mirror/douban-data':
                target = urlsplit(parse_qs(request.query)['url'][0])
                movie = {'id': '817', 'title': 'Douban fixture'}
                replies = {'/rexxar/api/v2/movie/817': movie, '/j/search_subjects': {'subjects': [movie]},
                           '/j/new_search_subjects': {'data': [movie]},
                           '/rexxar/api/v2/subject/recent_hot/movie': {'items': [movie]}}
                if target.path in replies:
                    self.reply(json.dumps(replies[target.path]).encode(), 'application/json')
                else:
                    self.send_error(404)
            elif path == '/mirror/bangumi-data/v0/subjects/817':
                self.reply(b'{"id":817,"name":"Bangumi fixture"}', 'application/json')
            elif path in ('/mirror/douban-image', '/mirror/bangumi-image'):
                provider = path.removeprefix('/mirror/').removesuffix('-image')
                if parse_qs(request.query).get('url') == [POSTER[provider]]:
                    self.reply(PNG, 'image/png')
                else:
                    self.send_error(400)
            else:
                self.send_error(404)
        elif path == '/other.m3u':
            self.reply(b'#EXTM3U\n#EXTINF:-1,Second channel\nmedia/live.m3u8\n', 'application/x-mpegurl')
        else:
            super().do_GET()


def configure(app, upstream):
    upstream.RequestHandlerClass = PluginUpstream
    upstream.requests = []
    upstream.emby_key = secrets.token_urlsafe(12)
    (upstream.media_dir / 'film.mp4').write_bytes(MOVIE)
    (upstream.media_dir / 'live.m3u8').write_text('#EXTM3U\n#EXTINF:2,\npart0.ts\n#EXT-X-ENDLIST\n', encoding='utf-8')
    (upstream.media_dir / 'part0.ts').write_bytes(SEGMENT)
    mount = app.cwd.parent / 'nas-mount'
    cinema = mount / 'Cinema'
    cinema.mkdir(parents=True)
    (cinema / NAS_TITLE).write_bytes(MOVIE)
    app.stop()
    app.env.update(HTTPS_PROXY=upstream.origin, HTTP_PROXY=upstream.origin, NO_PROXY='127.0.0.1,localhost',
                   LUNE_NAS_ROOT=str(mount))
    for key in ('REDIS_URL', 'KVROCKS_URL'):
        if os.environ.get(key):
            app.env.update({key: os.environ[key], 'REDIS_KEY_PREFIX': 'lune-plugin-test-' + secrets.token_hex(12)})
            break
    app.start()
    app.login().close()
    owner = app.client
    member = Client(owner.origin)
    secret = secrets.token_urlsafe(24)
    member.json('/api/register', method='POST', data={'username': VIEWER, 'password': secret, 'confirmPassword': secret})
    member.open(CONFIG, status=403).close()
    cfg = owner.json(CONFIG)
    cfg['cache_time'] = 600
    cfg['SourceConfig'] = [{'key': k, 'name': LABELS['cms:' + k], 'api': upstream.origin + '/cms/' + k,
                            'weight': 90 if k == 'fast' else 10} for k in ('slow', 'fast')]
    cfg['SourceConfig'].append({'key': 'parked', 'api': upstream.origin + '/cms/broken', 'disabled': True})
    cfg['LiveConfig'] = [{'key': k, 'name': LABELS['iptv:' + k], 'url': upstream.origin + path}
                         for k, path in [('fast', '/channels.m3u'), ('slow', '/other.m3u')]]
    cfg['emby'] = {'sources': [{'id': 'fast', 'name': LABELS['emby:fast'], 'url': upstream.origin + '/emby',
                                'user_id': 'member', 'api_key': upstream.emby_key}]}
    for provider, data, image in [('douban', 'DoubanProxy', 'DoubanImageProxy'),
                                 ('bangumi', 'BangumiApi', 'BangumiImageProxy')]:
        site = cfg.setdefault('SiteConfig', {})
        site[data + 'Type'] = site[image + 'Type'] = 'custom'
        site['BangumiApiProxy' if provider == 'bangumi' else data] = upstream.origin + '/mirror/' + provider + ('-data/' if provider == 'bangumi' else '-data?url=')
        site[image] = upstream.origin + '/mirror/' + provider + '-image?url='
        cfg.setdefault(provider.capitalize() + 'Config', {})['enabled'] = True
    owner.json(CONFIG, method='PUT', data=cfg)
    return member, secret


def endpoint(name):
    return PLUGINS + '?' + urlencode({'expectedUser': name})


def registry(client, name):
    return client.json(endpoint(name))['plugins']


def toggle(client, name, plugin, enabled, status=200):
    choice = {'id': plugin, 'enabled': enabled}
    result = client.json(endpoint(name), method='PUT', data=choice, status=status)
    if status == 200:
        check(result == choice, f'wrong acknowledgement for {plugin}')


def listing(client, name, disabled=(), hidden=(), labels=None, *, opted_in=()):
    rows = registry(client, name)
    by_id = {entry['id']: entry for entry in rows}
    labels = LABELS if labels is None else labels
    if client.json('/api/session')['role'] != 'owner':
        hidden = (*hidden, 'remote-backup', 'parental-control')
    expected = [key for key in (*labels, *BUILTINS) if key not in hidden]
    actual = [r['id'] for r in rows]
    check(actual == expected, f'{name}: expected registry {expected}, received {actual}')
    for key in expected:
        row = by_id[key]
        group = key.split(':')[0]
        kind = BUILTINS[key] if key in BUILTINS else {'cms': 'playback', 'iptv': 'iptv', 'emby': 'playback'}[group]
        enabled = key in opted_in if key in DEFAULT_OFF else key not in disabled
        check(row['kind'] == kind and row['enabled'] is enabled, f'{name}: wrong {key} kind or preference')
        if key in labels:
            check(row['name'] == labels[key], f'{name}: wrong display name for {key}')


def media(client, path, status=200):
    check(path.startswith('/api/media/relay/'), 'expected server-issued playback relay')
    # Avoid including the signed URL in a failure report.
    try:
        with client.open(path, status=status) as res:
            return res.read()
    except AssertionError:
        raise AssertionError(f'expected relay HTTP {status}') from None


def content(client, path, status=200):
    with client.open(path, status=status) as response:
        return response.read()


def damage_preference(app, kind, plugin, value, stored_kind=None):
    # Fault injection is confined to this run's stopped SQLite database.
    app.stop()
    with closing(sqlite3.connect(app.cwd.parent / 'lune.sqlite3')) as db, db:
        changed = db.execute('UPDATE library_entries SET value=?, kind=? WHERE username=? AND kind=? AND value=?',
                             (json.dumps(value), stored_kind or kind, VIEWER, kind, json.dumps(plugin)))
        check(changed.rowcount == 1, 'expected one committed preference to replace')
    app.start()


def warm(client):
    check([v['title'] for v in client.json(SEARCH)['results']] == [TITLE], 'targeted search')
    film = client.json(DETAIL)
    channel, = client.json(LIVE)['data']
    check(film['title'] == TITLE and channel['name'] == 'Lune One', 'wrong detail or channel')
    vod, live = film['playback_urls'][0], channel['playback_url']
    check(media(client, vod) == MOVIE, 'CMS playback bytes')
    children = [line for line in media(client, live).decode().splitlines() if line and not line.startswith('#')]
    child, = children
    check(media(client, child) == SEGMENT, 'IPTV segment bytes')
    return vod, live, child


def registry_checks(app, member):
    anon = Client(app.client.origin)
    anon.open(PLUGINS, status=401).close()
    toggle(anon, VIEWER, 'cms:fast', False, 401)
    listing(app.client, app.owner)
    listing(member, VIEWER)
    member.open(endpoint(app.owner), status=409).close()
    toggle(member, app.owner, 'cms:fast', False, 409)
    for key in ('cms:missing', 'cms:parked'):
        toggle(app.client, app.owner, key, True, 404)
    rooms = '/api/watch-room/rooms'
    member.open(rooms, status=503).close()
    toggle(member, VIEWER, 'watch-together', True)
    check(member.json(rooms) == [], 'enabled watch-together should expose an empty room list')
    app.client.open(rooms, status=503).close()
    toggle(member, VIEWER, 'watch-together', False)
    member.open(rooms, status=503).close()
    print('PASS authenticated registry, expectedUser, kinds, configured names and ordering', flush=True)


def login_viewer(member, secret):
    member.open('/api/login', method='POST', data={'username': VIEWER, 'password': secret}).close()


def remote_backup_checks(app, member, viewer_secret, upstream):
    owner = app.client
    targets = '/api/admin/remote-backups'
    Client(owner.origin).open(targets, status=401).close()
    check(owner.json('/api/session')['role'] == 'owner', 'remote backup owner fixture')
    check(owner.json(targets)['backends'] == [], 'fresh site must have no scheduled backup targets')
    for role in ('user', 'admin'):
        if role == 'admin':
            owner.json('/api/admin/user', method='POST', data={'action': 'setAdmin', 'targetUsername': VIEWER})
            login_viewer(member, viewer_secret)
        check(member.json('/api/session')['role'] == role, 'remote backup role fixture: ' + role)
        listing(member, VIEWER)
        toggle(member, VIEWER, 'remote-backup', True, 404)
        member.open(targets, status=403).close()
    owner.json('/api/admin/user', method='POST', data={'action': 'cancelAdmin', 'targetUsername': VIEWER})
    login_viewer(member, viewer_secret)
    check(member.json('/api/session')['role'] == 'user', 'viewer demotion')
    toggle(owner, app.owner, 'remote-backup', False)
    listing(owner, app.owner, disabled=('remote-backup',))
    owner.open(targets, status=403).close()
    toggle(owner, app.owner, 'remote-backup', True)
    check(owner.json(targets)['backends'] == [], 'enabling remote backup created a target')
    config = {'name': 'Offline archive', 'kind': 'webdav', 'endpoint': upstream.origin + '/archive/',
              'path': 'backups', 'enabled': False, 'intervalMinutes': 1440, 'backupPassword': secrets.token_urlsafe(24)}
    target = owner.json(targets, method='POST', data=config)
    check(target['nextRunAt'] is None and target['lastRunAt'] is None, 'paused target was scheduled')
    path = targets + '/' + target['id']
    config.pop('backupPassword')
    config.update(enabled=True, revision=target['revision'])
    scheduled = owner.json(path, method='PUT', data=config)
    check(scheduled['nextRunAt'] > time.time() * 1000 and scheduled['lastRunAt'] is None,
          'enabled target must schedule its first backup in the future')
    owner.json(path + '?' + urlencode({'revision': scheduled['revision']}), method='DELETE')
    check(owner.json(targets)['backends'] == [], 'deleted target remained in schedule')
    print('PASS remote backup owner/user/admin gates, zero default targets and scheduling only after configuration', flush=True)


def restore_backup(owner, phrase, archive):
    boundary = 'lune-' + secrets.token_hex(24)
    parts = [f'--{boundary}', 'Content-Disposition: form-data; name="password"', '', phrase,
             f'--{boundary}', 'Content-Disposition: form-data; name="file"; filename="plugins.dat"',
             'Content-Type: application/octet-stream', '']
    body = '\r\n'.join(parts).encode() + b'\r\n' + archive + f'\r\n--{boundary}--\r\n'.encode()
    request = Request(owner.origin + '/api/admin/data_migration/import', method='POST', data=body,
                      headers={'Content-Type': f'multipart/form-data; boundary={boundary}'})
    with owner.http.open(request, timeout=30) as response:
        check(response.status == 200 and json.load(response)['importedUsers'] == 2, 'two-account backup restore')


def download_plugin_checks(app, member, viewer_secret):
    owner = app.client
    clients = ((owner, app.owner), (member, VIEWER))
    instances = '/api/qbittorrent/instances?' + urlencode({'expectedUser': app.owner})
    owner_jobs = '/api/magnet/jobs?' + urlencode({'expectedUser': app.owner})
    viewer_jobs = '/api/magnet/jobs?' + urlencode({'expectedUser': VIEWER})
    for client, name in clients:
        targets = '/api/downloads/providers?' + urlencode({'expectedUser': name})
        check(client.json(targets)['providers'] == [], 'fresh fixture has configured download targets')
        listing(client, name)

    def saved():
        listing(owner, app.owner, disabled=('remote-backup',), opted_in=('magnet-player',))
        listing(member, VIEWER, disabled=('qbittorrent',))
        owner.open('/api/admin/remote-backups', status=403).close()
        check(owner.json(instances)['instances'] == [], 'enabled qBittorrent owner must see the empty inventory')
        check(owner.json(owner_jobs)['jobs'] == [], 'enabled player must expose its empty job list')
        member.open(viewer_jobs, status=403).close()
        search = '/api/resource-search?' + urlencode({'expectedUser': app.owner, 'kind': 'movie', 'q': TITLE})
        owner.open(search, status=403).close()

    toggle(owner, app.owner, 'magnet-player', True)
    toggle(owner, app.owner, 'resource-search', False)
    toggle(owner, app.owner, 'remote-backup', False)
    toggle(member, VIEWER, 'qbittorrent', False)
    saved()
    phrase = secrets.token_urlsafe(24)
    export = '/api/admin/data_migration/export'
    member.open(export, method='POST', data={'password': phrase}, status=403).close()
    with owner.open(export, method='POST', data={'password': phrase}) as response:
        archive = response.read()
        check(archive.startswith(b'LUNEDAT1'), 'expected an encrypted Lune archive')
    # Reverse every saved choice so readback after restore must come from the archive.
    toggle(owner, app.owner, 'remote-backup', True)
    for client, name in clients:
        toggle(client, name, 'magnet-player', client is member)
        toggle(client, name, 'resource-search', client is owner)
        toggle(client, name, 'qbittorrent', client is member)
    listing(owner, app.owner, disabled=('qbittorrent',), opted_in=('resource-search',))
    listing(member, VIEWER, opted_in=('magnet-player',))
    owner.open(instances, status=403).close()
    owner.open(owner_jobs, status=403).close()
    check(member.json(viewer_jobs)['jobs'] == [], 'viewer opt-in did not enable the player')
    restore_backup(owner, phrase, archive)
    for client, name in clients:
        client.open(endpoint(name), status=401).close()
    app.stop()
    app.start()
    app.login().close()
    login_viewer(member, viewer_secret)
    saved()
    toggle(owner, app.owner, 'magnet-player', False)
    toggle(owner, app.owner, 'remote-backup', True)
    toggle(member, VIEWER, 'qbittorrent', True)
    for client, name in clients:
        listing(client, name)
    print('PASS no-target plugin registry, isolated magnet/search/qBittorrent switches and encrypted backup restore', flush=True)


def catalog_checks(app, member, upstream):
    owner = app.client
    old = warm(member)
    tracked = [('GET', '/cms/fast'), ('GET', '/channels.m3u')]
    counts = Counter(upstream.requests)
    check(all(counts[k] for k in tracked), 'hot-cache precondition requires a real CMS and playlist fetch')
    owner_grants = warm(owner)
    check(all(Counter(upstream.requests)[k] == counts[k] for k in tracked), 'hot shared catalog unexpectedly refetched')
    for path in old:
        media(owner, path, 403)
    toggle(member, VIEWER, 'cms:fast', False)
    check(media(member, old[2]) == SEGMENT, 'CMS toggle affected IPTV with the same key')
    media(member, old[0], 403)
    toggle(member, VIEWER, 'iptv:fast', False)
    for temperature in ('hot', 'cold'):
        if temperature == 'cold':
            check(owner.json('/api/admin/cache?type=all', method='DELETE')['success'], 'could not clear catalog')
        before = list(upstream.requests)
        check([s['key'] for s in member.json('/api/sources')] == ['slow'], 'CMS directory')
        check([s['key'] for s in member.json('/api/live/sources')['data']] == ['slow'], 'IPTV directory')
        member.open(DETAIL, status=400).close()
        for path in (SEARCH, '/api/source-browser/list?source=fast&page=1'):
            member.open(path, status=403).close()
        member.open(LIVE, status=404).close()
        for path, status in zip(old, (403, 404, 404)):
            media(member, path, status)
        check(upstream.requests == before, f'{temperature}: disabled requests reached upstream')
        rows = member.json('/api/search?q=' + TITLE)['results']
        check([r['source'] for r in rows] == ['slow'], f'{temperature}: aggregate search exposed disabled source')
        with member.open('/api/search/ws?q=' + TITLE) as r:
            events = list(sse_events(r))
        check(events[0]['totalSources'] == 1 and [e['source'] for e in events if e['type'] == 'source_result'] == ['slow'], 'SSE membership')
        merged = content(member, '/api/live/merged')
        check(b'Second channel' in merged and b'Lune One' not in merged, 'merged playlist membership')
        check(Counter(upstream.requests)[tracked[0]] == Counter(before)[tracked[0]] and
              Counter(upstream.requests)[tracked[1]] == Counter(before)[tracked[1]], 'aggregate fetched disabled catalog')
        check(media(owner, owner_grants[0]) == MOVIE, 'viewer revocation affected owner')
    toggle(member, VIEWER, 'cms:fast', True)
    check(media(member, member.json(DETAIL)['playback_urls'][0]) == MOVIE, 'CMS re-enable')
    member.open(LIVE, status=404).close()
    toggle(member, VIEWER, 'iptv:fast', True)
    warm(member)
    print('PASS account-bound relay, hot/cold detail and search, SSE, independent IPTV and HLS child revocation', flush=True)


def emby_checks(app, member, upstream):
    routes = ['/views', '/items', '/search?q=fixture', f'/items/{FILM_ID}',
              f'/items/{FILM_ID}/audio', f'/items/{FILM_ID}/stream']
    def browse(client):
        check(client.json('/api/emby/sources') == [{'id': 'fast', 'name': LABELS['emby:fast']}], 'Emby source list')
        for path in routes[:3]:
            item, = client.json(EMBY + path)['items']
            check(item['name'] == 'Emby fixture' and item['id'] == FILM_ID, 'Emby listing at ' + path)
        check(client.json(EMBY + routes[3])['name'] == 'Emby fixture', 'Emby detail')
        check(client.json(EMBY + routes[4])[0]['index'] == 1, 'Emby audio')
        check(content(client, EMBY + routes[5]) == MOVIE, 'Emby stream')
    browse(member)
    toggle(member, VIEWER, 'emby:fast', False)
    before = list(upstream.requests)
    check(member.json('/api/emby/sources') == [], 'Emby viewer directory')
    for path in routes:
        member.open(EMBY + path, status=403).close()
    check(upstream.requests == before, 'disabled Emby reached upstream')
    warm(member)
    browse(app.client)
    toggle(member, VIEWER, 'emby:fast', True)
    browse(member)
    print('PASS Emby directory, views, search, details, audio, stream and independent CMS/IPTV namespace', flush=True)


def metadata_checks(app, member, upstream):
    anon = Client(member.origin)
    before_routes = app.client.json('/api/server-config')['providerRoutes']
    for provider in ('douban', 'bangumi'):
        data = f'/api/{provider}/details?id=817'
        image = '/api/provider-image/' + provider + '?' + urlencode({'url': POSTER[provider]})
        def read_data(client):
            check(client.json(data)['title'] == provider.capitalize() + ' fixture', provider + ' detail via site mirror')
        def read_image(client):
            with client.open(image) as response:
                check(response.headers.get_content_type() == 'image/png' and response.read() == PNG, provider + ' image via mirror')
        for path in (data, image):
            anon.open(path, status=401).close()
        read_data(member)
        read_image(member)
        toggle(member, VIEWER, provider + '-data', False)
        third_party = 'sakura' if provider == 'bangumi' else 'cmliussss-unified'
        before = len(upstream.requests)
        member.open(data + '&route=' + third_party, status=403).close()
        check(len(upstream.requests) == before, 'disabled explicit mirror made an upstream request')
        # A local rejecting CONNECT proxy proves which official origin was chosen.
        # Neither the test nor CI needs access to the public metadata services.
        official = ('api.bgm.tv' if provider == 'bangumi' else 'm.douban.com') + ':443'
        member.open(data + '&route=site', status=502).close()
        contacted = upstream.requests[before:]
        check(contacted and set(contacted) == {('CONNECT', official)}, provider + ' did not use only the official origin')
        read_image(member)
        read_data(app.client)
        toggle(member, VIEWER, provider + '-image', False)
        before = len(upstream.requests)
        for route in ('site', 'direct'):
            member.open(image + '&route=' + route, status=403).close()
        check(len(upstream.requests) == before, 'disabled poster reached a mirror')
        read_image(app.client)
        toggle(member, VIEWER, provider + '-data', True)
        read_data(member)
        member.open(image, status=403).close()
        toggle(member, VIEWER, provider + '-image', True)
        read_image(member)
    check(app.client.json('/api/server-config')['providerRoutes'] == before_routes, 'switch rewrote site metadata settings')
    print('PASS four metadata plugins, enabled site mirrors, official-only data, poster gates and independent users', flush=True)


def douban_catalog_checks(app, member, upstream):
    owner = app.client
    lists = ('/api/douban?type=movie&tag=popular', '/api/douban/categories?kind=movie&category=popular&type=all')
    detail = '/api/douban/details?id=817'
    poster = '/api/provider-image/douban?' + urlencode({'url': POSTER['douban']})

    def verify(client, name, available):
        providers = {p['id']: p for p in client.json('/api/discovery/providers')['providers']}
        check(providers['douban']['available'] is available and providers['bangumi']['available'] is True,
              'unexpected provider availability for ' + name)
        home = '/api/home/douban?' + urlencode({'expectedUser': name})
        if available:
            for path in lists:
                item, = client.json(path)['items']
                check((item['id'], item['title']) == ('817', 'Douban fixture'), 'missing content at ' + path)
            check(client.json(detail)['title'] == 'Douban fixture' and content(client, poster) == PNG,
                  'enabled catalog detail or poster')
            check(isinstance(client.json(home)['sections'], list), 'missing home shelves')
        else:
            before = list(upstream.requests)
            for path in (*lists, detail, poster, home):
                client.open(path, status=403).close()
            client.open(home, method='PUT', data={'sections': ['movies']}, status=403).close()
            check(upstream.requests == before, 'disabled catalog contacted a provider')
            check(client.json('/api/bangumi/details?id=817')['title'] == 'Bangumi fixture', 'Douban toggle affected Bangumi')

    verify(member, VIEWER, True)
    toggle(member, VIEWER, 'douban-catalog', False)
    listing(member, VIEWER, disabled=('douban-catalog',))
    verify(member, VIEWER, False)
    verify(owner, app.owner, True)
    cfg = owner.json(CONFIG)
    cfg['DoubanConfig']['enabled'] = False
    owner.json(CONFIG, method='PUT', data=cfg)
    for client, name in ((owner, app.owner), (member, VIEWER)):
        listing(client, name, hidden=('douban-catalog',))
        toggle(client, name, 'douban-catalog', True, 404)
        verify(client, name, False)
    cfg['DoubanConfig']['enabled'] = True
    owner.json(CONFIG, method='PUT', data=cfg)
    listing(member, VIEWER, disabled=('douban-catalog',))
    listing(owner, app.owner)
    verify(member, VIEWER, False)
    verify(owner, app.owner, True)
    toggle(member, VIEWER, 'douban-catalog', True)
    verify(member, VIEWER, True)
    print('PASS Douban catalog, lists, details, posters, home shelves, site removal and durable viewer opt-out', flush=True)


def nas_checks(app, member):
    owner = app.client
    anon = Client(owner.origin)
    sources = NAS + '/sources'
    admin = NAS + '/admin/sources'
    for client, status in ((anon, 401), (owner, 403), (member, 403)):
        for path in (sources, admin):
            client.open(path, status=status).close()
    toggle(owner, app.owner, 'nas-library', True)
    listing(owner, app.owner, opted_in=('nas-library',))
    source = owner.json(admin, method='POST', data={'name': 'Cinema collection', 'kind': 'mount', 'address': 'Cinema'})
    source_id = source['id']
    check(source_id and source['name'] == 'Cinema collection' and source['kind'] == 'mount', 'mount registration')
    scan = f'{admin}/{source_id}/scan'
    check(owner.json(scan, method='POST') == {'added': 1, 'removed': 0, 'updated': 0, 'unchanged': 0}, 'initial NAS scan')
    check(owner.json(scan)['state'] == 'success', 'NAS scan status')
    query = '?' + urlencode({'source': source_id})
    items = NAS + '/items' + query
    item, = owner.json(items)['items']
    item_id = item['id']
    check(item_id and item['name'] == NAS_TITLE and item['sourceId'] == source_id and item['kind'] == 'video'
          and item['size'] == len(MOVIE) and item['metadata'] == {'doubanId': '817'}, 'unexpected mounted movie')
    stream = f'{NAS}/items/{item_id}/stream' + query
    metadata = f'{NAS}/items/{item_id}/metadata' + query

    def read_movie(client):
        with client.open(stream, method='HEAD') as head:
            check(int(head.headers['Content-Length']) == len(MOVIE) and not head.read(), 'NAS HEAD')
        with client.open(stream, headers={'Range': 'bytes=2-6'}, status=206) as part:
            check(part.headers['Content-Range'] == f'bytes 2-6/{len(MOVIE)}' and part.read() == MOVIE[2:7],
                  'NAS byte-range playback')

    def denied(client, status):
        for path in (sources, items, stream, metadata):
            client.open(path, status=status).close()
        client.open(stream, method='HEAD', status=status).close()

    read_movie(owner)
    denied(anon, 401)
    denied(member, 403)
    toggle(member, VIEWER, 'nas-library', True)
    check(member.json(sources)['sources'] == [{'id': source_id, 'name': source['name']}], 'public NAS source projection')
    member.open(admin, status=403).close()
    member.open(scan, method='POST', status=403).close()
    match = member.json(metadata)
    check(match['boundId'] == match['matchId'] == '817', 'tagged file lost its Douban match')
    member.open(metadata, method='POST', data={'doubanId': None}, status=403).close()
    read_movie(member)
    toggle(member, VIEWER, 'douban-catalog', False)
    member.open(metadata, status=403).close()
    masked, = member.json(items)['items']
    check(masked == {**item, 'metadata': None}, 'viewer must see the same file without its Douban association')
    check(owner.json(items)['items'] == [item], 'viewer toggle changed owner metadata')
    read_movie(member)
    cfg = owner.json(CONFIG)
    cfg['DoubanConfig']['enabled'] = False
    owner.json(CONFIG, method='PUT', data=cfg)
    owner.open(metadata, status=403).close()
    check(owner.json(items)['items'] == [masked], 'site toggle exposed the Douban association')
    read_movie(owner)
    cfg['DoubanConfig']['enabled'] = True
    owner.json(CONFIG, method='PUT', data=cfg)
    toggle(owner, app.owner, 'nas-library', False)
    app.stop()
    app.start()
    listing(owner, app.owner)
    listing(member, VIEWER, disabled=('douban-catalog',), opted_in=('nas-library',))
    denied(owner, 403)
    check(member.json(items)['items'] == [masked], 'NAS index or metadata gate changed after restart')
    read_movie(member)
    for value, kind in [('douban-catalog', 'plugin_enabled'), ('nas-library', 'plugin_disabled')]:
        damage_preference(app, 'plugin_enabled', 'nas-library', value, kind)
        member.open(endpoint(VIEWER), status=500).close()
        denied(member, 500)
        listing(owner, app.owner)
        denied(owner, 403)
        toggle(member, VIEWER, 'nas-library', True)
        listing(member, VIEWER, disabled=('douban-catalog',), opted_in=('nas-library',))
        read_movie(member)
    toggle(member, VIEWER, 'douban-catalog', True)
    check(member.json(items)['items'] == [item], 'Douban association missing after enabling content')
    toggle(member, VIEWER, 'nas-library', False)
    denied(member, 403)
    print('PASS NAS opt-in per account, mount scan, GET/HEAD/range, metadata fallback, restart and opt-in repair', flush=True)


def smart_checks(app, member, upstream):
    owner = app.client
    anon = Client(owner.origin)
    keys = [{'source': s, 'id': FILM_ID} for s in ('slow', 'fast')]
    rank = {'candidates': keys}
    def ordered(client, want, body=rank):
        result = client.json(SMART + 'rank', method='POST', data=body)
        check(result['order'] == want, 'smart source returned the wrong IDs or order')
    def probe(client, status=200, source='fast'):
        result = client.json(SMART + 'probe', method='POST', data={'source': source, 'id': FILM_ID}, status=status)
        if status == 200:
            check(result['title'] == TITLE and media(client, result['playback_urls'][0]) == MOVIE, 'smart probe needs playable result')
    anon.open(SMART + 'rank', method='POST', data=rank, status=401).close()
    probe(anon, 401)
    ordered(member, keys[::-1])
    ordered(member, keys, {'candidates': [{**keys[0], 'height': 1080, 'latencyMs': 50}, {**keys[1], 'failed': True}]})
    probe(member)
    toggle(member, VIEWER, 'smart-source', False)
    before = list(upstream.requests)
    member.open(SMART + 'rank', method='POST', data=rank, status=403).close()
    probe(member, 403)
    check(upstream.requests == before, 'disabled smart probe contacted a source')
    warm(member)  # Explicit playback remains available.
    ordered(owner, keys[::-1])
    toggle(member, VIEWER, 'smart-source', True)
    toggle(member, VIEWER, 'cms:fast', False)
    ordered(member, keys[:1])
    probe(member, 403)
    toggle(member, VIEWER, 'cms:fast', True)
    # Change the real viewer ACL as owner after both accounts already used the services.
    owner.json('/api/admin/user', method='POST', data={'action': 'updateUserApis', 'targetUsername': VIEWER,
                                                       'enabledApis': ['fast'], 'showAdultContent': False})
    listing(member, VIEWER, hidden=('cms:slow',))
    toggle(member, VIEWER, 'cms:slow', True, 404)
    live = '/api/live/channels?source=slow'
    check(member.json(live)['data'][0]['name'] == 'Second channel', 'CMS allowlist affected independent IPTV service')
    cfg = owner.json(CONFIG)
    cfg['SiteConfig']['ShowAdultContent'] = True
    next(s for s in cfg['LiveConfig'] if s['key'] == 'slow')['is_adult'] = True
    owner.json(CONFIG, method='PUT', data=cfg)
    listing(member, VIEWER, hidden=('cms:slow', 'iptv:slow'))
    toggle(member, VIEWER, 'iptv:slow', True, 404)
    member.open(live, status=404).close()
    check(owner.json(live)['data'][0]['name'] == 'Second channel', 'viewer IPTV restriction affected owner')
    ordered(member, keys[1:])
    before = list(upstream.requests)
    probe(member, 403, 'slow')
    check(upstream.requests == before, 'smart probe ignored site ACL')
    ordered(owner, keys[::-1])
    print('PASS smart weights and observations, authenticated rank/probe, user toggle, source ACL and manual playback', flush=True)


def persistence(app, member, upstream):
    owner = app.client
    fresh_tab = Client(owner.origin)
    for cookie in member.cookies:
        fresh_tab.cookies.set_cookie(cookie)
    hidden = ('cms:slow', 'iptv:slow')
    owner_off = ('iptv:slow', 'douban-image')
    member_off = ('cms:fast', 'emby:fast', 'bangumi-data', 'smart-source')
    for key in owner_off:
        toggle(owner, app.owner, key, False)
    for key in member_off:
        toggle(member, VIEWER, key, False)
    listing(fresh_tab, VIEWER, member_off, hidden)
    cfg = owner.json(CONFIG)
    new_name = 'Renamed 观测台'
    next(s for s in cfg['SourceConfig'] if s['key'] == 'fast')['name'] = new_name
    owner.json(CONFIG, method='PUT', data=cfg)
    names = {**LABELS, 'cms:fast': new_name}
    listing(fresh_tab, VIEWER, member_off, hidden, names)
    app.stop()
    app.start()
    listing(owner, app.owner, owner_off, labels=names)
    listing(member, VIEWER, member_off, hidden, names)
    member.open(DETAIL, status=400).close()
    member.open(EMBY + '/views', status=403).close()
    member.open(SMART + 'rank', method='POST', data={'candidates': []}, status=403).close()
    check(owner.json(DETAIL)['source_name'] == new_name, 'config rename did not propagate to detail')
    if 'REDIS_URL' in app.env or 'KVROCKS_URL' in app.env:
        stats = owner.json('/api/admin/cache')['data']
        check(stats['backend'] == 'redis', 'expected configured protocol cache')
        owner.json(DETAIL)
        app.stop()
        app.start()
        before = list(upstream.requests)
        member.open(DETAIL, status=400).close()
        owner.json(DETAIL)
        check(upstream.requests == before and owner.json('/api/admin/cache')['data']['remoteHits'] > 0,
              'restart must reuse remote cache only for authorized account')
    print('PASS separate durable preferences, existing sessions, live source rename and second-client readback', flush=True)

    for damaged, kind in [({}, 'plugin_disabled'), ('cms:slow', 'plugin_disabled'), ('cms:fast', 'plugin_enabled')]:
        damage_preference(app, 'plugin_disabled', 'cms:fast', damaged, kind)
        check(owner.json(DETAIL)['source_name'] == new_name, 'healthy owner could not warm the catalog')
        before = list(upstream.requests)
        owner.json(DETAIL)
        check(upstream.requests == before, 'owner detail was not a cache hit')
        for temperature in ('hot', 'cold'):
            if temperature == 'cold':
                check(owner.json('/api/admin/cache?type=vod', method='DELETE')['success'], 'clear VOD cache')
            member.open(endpoint(VIEWER), status=500).close()
            member.open(DETAIL, status=500).close()
            check(upstream.requests == before, f'{temperature}: corrupt preference reached upstream')
            listing(owner, app.owner, owner_off, labels=names)
        check(owner.json(DETAIL)['source_name'] == new_name and len(upstream.requests) > len(before),
              'healthy owner did not repopulate a cold catalog')
        toggle(member, VIEWER, 'cms:fast', False)
        listing(member, VIEWER, member_off, hidden, names)
        member.open(DETAIL, status=400).close()
    toggle(member, VIEWER, 'cms:fast', True)
    check(member.json(DETAIL)['source_name'] == new_name, 'account failed to recover after repair')
    print('PASS value/key/kind integrity on hot and cold reads, owner isolation and repair through normal PUT', flush=True)


def run(binary):
    with setup(binary) as (app, upstream):
        member, viewer_secret = configure(app, upstream)
        registry_checks(app, member)
        remote_backup_checks(app, member, viewer_secret, upstream)
        download_plugin_checks(app, member, viewer_secret)
        catalog_checks(app, member, upstream)
        emby_checks(app, member, upstream)
        metadata_checks(app, member, upstream)
        douban_catalog_checks(app, member, upstream)
        nas_checks(app, member)
        smart_checks(app, member, upstream)
        persistence(app, member, upstream)


if __name__ == '__main__':
    run(arguments(__doc__).binary)
