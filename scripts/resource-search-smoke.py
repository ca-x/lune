#!/usr/bin/env python3
"""Check search permissions and revocation during a real in-flight HTTP request.

    python3 scripts/resource-search-smoke.py target/debug/lune
"""
from concurrent.futures import ThreadPoolExecutor
import json
import secrets
import sys
from urllib.parse import parse_qs, urlencode, urlsplit

sys.dont_write_bytecode = True
from smoke import Client, FixtureHandler, arguments, check, setup

INFO_HASH = 'a' * 40


class MagnetSearch(FixtureHandler):
    def do_GET(self):
        target = urlsplit(self.path)
        check(all(not self.headers.get(h) for h in ('Cookie', 'Authorization', 'X-Forwarded-For')),
              'unexpected caller headers at the provider')
        if target.path == '/magnets/magnet/local':
            return self.reply(('<h1>月光</h1><dt>文件大小</dt><dd>10 MB</dd>'
                               f'<input id="input-magnet" value="magnet:?xt=urn:btih:{INFO_HASH}">').encode(),
                              'text/html; charset=utf-8')
        if target.path != '/magnets/search':
            return self.send_error(404)
        self.server.search_count += 1
        if parse_qs(target.query)['q'] == ['slow']:
            self.server.slow_started.set()
            check(self.server.release_slow.wait(4), 'provider remained paused')
        self.reply(b'<a href="/magnet/local">Local magnet</a>', 'text/html; charset=utf-8')


def path(username, term='release'):
    return '/api/resource-search?' + urlencode(dict(expectedUser=username, q=term, kind='magnet', lang='zh', provider='cilisousuo'))


def run(binary):
    with setup(binary) as (app, upstream):
        app.stop()
        upstream.RequestHandlerClass = MagnetSearch
        upstream.search_count = 0
        app.env['MAGNET_BASE_URL'] = upstream.origin + '/magnets'
        app.start()
        viewer = 'resource_viewer'
        member = Client(app.client.origin)
        member.open(path(viewer), status=401).close()
        app.login().close()
        secret = secrets.token_urlsafe(24)
        member.json('/api/register', method='POST', data={'username': viewer, 'password': secret,
                                                           'confirmPassword': secret})
        member.open(path(app.owner), status=409).close()
        member.open(path(viewer) + '&endpoint=http://other.invalid', status=400).close()
        check(upstream.search_count == 0, 'invalid calls reached provider')
        plugin = '/api/plugins?' + urlencode(dict(expectedUser=viewer))

        def toggle(enabled):
            member.json(plugin, method='PUT', data={'id': 'resource-search', 'enabled': enabled})

        def logout():
            member.json('/api/logout', method='POST', data={})

        for revoke, status in [(lambda: toggle(False), 403), (logout, 401)]:
            upstream.slow_started.clear()
            upstream.release_slow.clear()
            with ThreadPoolExecutor(max_workers=1) as pool:
                pending = pool.submit(member.open, path(viewer, 'slow'), status=status)
                try:
                    check(upstream.slow_started.wait(3), 'search did not reach configured provider')
                    revoke()
                finally:
                    upstream.release_slow.set()
                with pending.result(timeout=5) as response:
                    check('results' not in json.load(response), 'revoked request exposed search results')
            count = upstream.search_count
            member.open(path(viewer), status=status).close()
            check(upstream.search_count == count, 'disabled or signed-out caller reached provider')
            result = app.client.json(path(app.owner))['results'][0]
            check(result['title'] == '月光' and result['variants'][0]['size'] == '10 MB'
                  and result['variants'][0]['magnet'].startswith('magnet:?xt=urn:btih:' + INFO_HASH),
                  'independent account did not receive the fixture magnet')
            if status == 403:
                toggle(True)
    print('PASS  Account isolation, caller validation, in-flight plugin disable and logout')


if __name__ == '__main__':
    run(arguments(__doc__).binary)
