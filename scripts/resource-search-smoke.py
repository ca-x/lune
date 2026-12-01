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


class AlbumSearch(FixtureHandler):
    def do_GET(self):
        target = urlsplit(self.path)
        if target.path != '/albums/search_type':
            return self.send_error(404)
        self.server.search_count += 1
        check(all(not self.headers.get(h) for h in ('Cookie', 'Authorization', 'X-Forwarded-For')),
              'unexpected caller headers at the provider')
        if parse_qs(target.query)['key'] == ['slow']:
            self.server.slow_started.set()
            check(self.server.release_slow.wait(4), 'provider remained paused')
        album = {'id': 'demo==', 'name': '月光'}
        self.reply(json.dumps({'error_code': 0, 'albums': [album]}).encode(), 'application/json')


def path(username, term='release'):
    return '/api/resource-search?' + urlencode(dict(expectedUser=username, q=term, kind='music', lang='zh'))


def run(binary):
    with setup(binary) as (app, upstream):
        app.stop()
        upstream.RequestHandlerClass = AlbumSearch
        upstream.search_count = 0
        app.env['JOOX_API_BASE_URL'] = upstream.origin + '/albums'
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
            check(result['title'] == '月光' and result['officialUrl'] == 'https://www.joox.com/hk/album/demo==',
                  'independent account lost access or provider endpoint leaked into the album URL')
            if status == 403:
                toggle(True)
    print('PASS  Account isolation, caller validation, in-flight plugin disable and logout')


if __name__ == '__main__':
    run(arguments(__doc__).binary)
