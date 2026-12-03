#!/usr/bin/env python3
"""Check account search settings and revocation during a real in-flight request.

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
        if target.path == '/mikan/RSS/Search':
            self.server.mikan_count += 1
            return self.reply((f'<rss><channel><item><title>Public fixture</title>'
                               f'<infoHash>{"b" * 40}</infoHash></item></channel></rss>').encode(),
                              'application/rss+xml')
        if target.path != '/magnets/search':
            return self.send_error(404)
        self.server.search_count += 1
        if parse_qs(target.query)['q'] == ['slow']:
            self.server.slow_started.set()
            check(self.server.release_slow.wait(4), 'provider remained paused')
        self.reply(b'<a href="/magnet/local">Local magnet</a>', 'text/html; charset=utf-8')


def path(username, term='release', provider='cilisousuo', revision=None):
    params = dict(expectedUser=username, q=term, kind='magnet', lang='zh')
    if provider:
        params['provider'] = provider
    if revision:
        params['settingsRevision'] = revision
    return '/api/resource-search?' + urlencode(params)


def scoped(route, user):
    return f'/api/{route}?' + urlencode(dict(expectedUser=user))


def edit(client, user, current, adult, engines, status=200):
    return client.json(scoped('resource-search/settings', user), method='PUT', status=status,
                       data={'adultConfirmed': adult, 'selectedEngines': engines,
                             'revision': current['revision']})


def run(binary):
    with setup(binary) as (app, upstream):
        app.stop()
        upstream.RequestHandlerClass = MagnetSearch
        upstream.search_count = 0
        upstream.mikan_count = 0
        app.env.update(MAGNET_BASE_URL=upstream.origin + '/magnets',
                       MAGNET_MIKAN_BASE_URL=upstream.origin + '/mikan',
                       MAGNET_NYAA_BASE_URL='', MAGNET_ACGRIP_BASE_URL='', MAGNET_DMHY_BASE_URL='')
        app.start()
        viewer = 'resource_viewer'
        member = Client(app.client.origin)
        member.open(path(viewer), status=401).close()
        member.open(scoped('resource-search/settings', viewer), status=401).close()
        app.login().close()
        secret = secrets.token_urlsafe(24)
        member.json('/api/register', method='POST', data={'username': viewer, 'password': secret,
                                                           'confirmPassword': secret})
        member.open(path(app.owner), status=409).close()
        member.open(path(viewer) + '&endpoint=http://other.invalid', status=400).close()
        member.open(scoped('resource-search/settings', app.owner), status=409).close()
        plugin = scoped('plugins', viewer)
        settings = scoped('resource-search/settings', viewer)

        def toggle(enabled):
            member.json(plugin, method='PUT', data={'id': 'resource-search', 'enabled': enabled})

        def logout():
            member.json('/api/logout', method='POST', data={})

        check(not next(row['enabled'] for row in member.json(plugin)['plugins']
                       if row['id'] == 'resource-search'), 'resource search defaulted on')
        member.open(path(viewer), status=403).close()
        member.open(path(viewer, provider=None), status=403).close()
        defaults = member.json(settings)
        check(not defaults['adultConfirmed'] and 'cilisousuo' not in defaults['selectedEngines'],
              'fresh account has adult access')
        check(next(row['adult'] for row in defaults['engines'] if row['id'] == 'cilisousuo'),
              'the adult provider is not identified as adult')
        toggle(True)
        member.open(path(viewer), status=403).close()
        edit(member, viewer, defaults, False, ['cilisousuo'], 403)
        check(upstream.search_count == 0 and upstream.mikan_count == 0,
              'forbidden or invalid searches contacted an upstream')
        check(member.json(path(viewer, provider=None))['results'][0]['title'] == 'Public fixture'
              and upstream.search_count == 0 and upstream.mikan_count == 1,
              'default fan-out must query only the selected public sources')

        confirmed = edit(member, viewer, defaults, True, ['mikan'])
        member.open(path(viewer), status=403).close()
        selected = edit(member, viewer, confirmed, True, ['cilisousuo'])
        edit(member, viewer, confirmed, False, ['mikan'], 412)
        member.open(path(viewer, revision=confirmed['revision']), status=412).close()
        member.open(path(viewer, provider='mikan'), status=403).close()
        check(member.json(path(viewer, provider=None))['results'][0]['title'] == '月光'
              and upstream.mikan_count == 1, 'fan-out sent a query to an unselected engine')

        owner = app.client
        owner_start = owner.json(scoped('resource-search/settings', app.owner))
        check(not owner_start['adultConfirmed'], 'member confirmation carried over to the owner')
        owner.json(scoped('plugins', app.owner), method='PUT', data={'id': 'resource-search', 'enabled': True})
        edit(owner, app.owner, owner_start, True, ['cilisousuo'])

        def revoke_age():
            edit(member, viewer, selected, False, ['mikan'])

        for revoke, status in [(revoke_age, 412), (lambda: toggle(False), 403), (logout, 401)]:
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
            member.open(path(viewer), status=401 if status == 401 else 403).close()
            check(upstream.search_count == count, 'disabled or signed-out caller reached provider')
            result = owner.json(path(app.owner))['results'][0]
            check(result['title'] == '月光' and result['variants'][0]['size'] == '10 MB'
                  and result['variants'][0]['magnet'].startswith('magnet:?xt=urn:btih:' + INFO_HASH),
                  'independent account did not receive the fixture magnet')
            if status == 412:
                current = member.json(settings)
                check(not current['adultConfirmed'] and current['selectedEngines'] == ['mikan'],
                      'revocation did not clear the adult selection')
                edit(member, viewer, current, True, ['cilisousuo'])
            elif status == 403:
                toggle(True)
    print('PASS  Opt-in settings, adult/search-engine isolation, stale revisions and in-flight revocation')


if __name__ == '__main__':
    run(arguments(__doc__).binary)
