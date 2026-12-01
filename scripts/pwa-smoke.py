#!/usr/bin/env python3
"""Verify the production PWA on a clean Chromium profile (optional Python Playwright).

    python scripts/pwa-smoke.py target/release/lune [--chromium /path/to/chrome]
    python scripts/pwa-smoke.py first/lune --updated-binary second/lune

The optional second executable must embed a build with a different entry hash.
"""
import argparse
import re
import shutil
from time import monotonic
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlencode, urlsplit

from smoke import CONFIG, FILM_ID, TITLE, FixtureHandler, check, setup


CACHE_KEYS = '''async () => {
  const keys = [];
  for (const name of await caches.keys()) {
    const cache = await caches.open(name);
    for (const key of await cache.keys()) keys.push(key.url);
  }
  return keys;
}'''

OFFLINE_ROUTES = ('/nas', '/magnet', '/downloads', '/resources')
MEDIA = b'PWA private media fixture'


class PwaUpstream(FixtureHandler):
    def do_GET(self):
        if urlsplit(self.path).path == '/list_movies.json':
            self.reply(b'{"status":"ok","data":{"movie_count":0}}', 'application/json')
        else:
            super().do_GET()


def cache_privacy(page, origin):
    for key in page.evaluate(CACHE_KEYS):
        url = urlsplit(key)
        check(url.netloc == urlsplit(origin).netloc and not url.query and bool(re.fullmatch(
            r'/index\.html|/earthrise\.webp|/manifest(?:-en)?\.webmanifest|/icon-\d+\.png|/assets/[\w.-]+-[\w-]{8}\.(?:js|css)',
            url.path)), 'unexpected private or media cache entry')


def wait_for_cache(page, expression, arg, description):
    deadline = monotonic() + 30
    while monotonic() < deadline:
        result = page.evaluate(expression, arg)
        if result:
            return result
        page.wait_for_timeout(100)
    raise AssertionError(description)


def installed_shell(page, entry):
    # Read the entry from the active shell's own cache. A different cache (including
    # the previous generation) may already have warmed the very same entry.
    return wait_for_cache(page, '''async entry => {
      const reg = await navigator.serviceWorker.getRegistration();
      if (!reg?.active || reg.active !== navigator.serviceWorker.controller ||
          reg.active.state !== 'activated' || reg.installing || reg.waiting) return false;
      const names = (await caches.keys()).filter(name => /^lune-pwa-shell-v\\d+$/.test(name));
      if (names.length !== 1) return false;
      const cache = await caches.open(names[0]);
      const index = await cache.match('/index.html');
      return index && (await index.text()).includes(entry) && await cache.match(entry) && names[0];
    }''', entry, f'active shell cache did not converge on {entry}')


def current_shell(name):
    check(int(name.rsplit('-v', 1)[1]) >= 4, f'current build reused a pre-v4 shell cache: {name}')


def ready(page):
    page.wait_for_function('navigator.serviceWorker.controller !== null')
    entry = page.locator('script[type="module"][src^="/assets/"]').get_attribute('src')
    check(bool(entry), 'missing production entry')
    wait_for_cache(page, '''async path => {
      const shell = await caches.match('/index.html');
      return (await shell?.text())?.includes(path) && !!await caches.match(path);
    }''', entry, f'entry and public shell did not warm for {entry}')
    for css in page.locator('link[rel="stylesheet"]').evaluate_all('nodes => nodes.map(link => link.href)'):
        check(page.evaluate('async url => !!await caches.match(url)', css), 'startup stylesheet missing')
    return entry


def check_install_language(page, chinese, online=True, custom=None):
    name, path, lang = ('月白', '/manifest.webmanifest', 'zh-CN') if chinese else ('LUNE', '/manifest-en.webmanifest', 'en')
    page.wait_for_function('''([name, path, lang]) => document.documentElement.lang === lang &&
      document.querySelector('link[rel="manifest"]')?.getAttribute('href') === path && document.title === name &&
      ['application-name', 'apple-mobile-web-app-title'].every(key =>
        document.querySelector(`meta[name="${key}"]`)?.content === name)''', arg=[custom or name, path, lang])
    manifest = page.evaluate('async path => (await fetch(path)).json()', path)
    check(manifest['name'] == manifest['short_name'] == name and manifest['lang'] == lang, 'incorrect install language')
    check(manifest['id'] == manifest['scope'] == manifest['start_url'] == '/', 'locale changed app identity')
    if online:
        cdp = page.context.new_cdp_session(page)
        try:
            deadline = monotonic() + 8
            while True:
                parsed = cdp.send('Page.getAppManifest')
                if urlsplit(parsed['url']).path == path and not parsed['errors']:
                    break
                check(monotonic() < deadline, f'Chromium manifest {parsed["url"]!r}, errors {parsed["errors"]!r}, expected {path}')
                page.wait_for_timeout(100)
            check(not cdp.send('Page.getInstallabilityErrors')['installabilityErrors'], 'localized app is not installable')
        finally:
            cdp.detach()


def switch_language(page, chinese, custom=None):
    toggle = page.get_by_role('button', name='切换至英文' if chinese else 'Switch to Chinese')
    if not toggle.is_visible():
        page.get_by_role('button', name='账户菜单' if chinese else 'Account menu').click()
    toggle.click()
    check_install_language(page, not chinese, custom=custom)
    page.reload()
    check_install_language(page, not chinese, custom=custom)


def weak_config(page, chinese, custom):
    # Leave the first public-config request pending while the signed-in UI loads.
    # Then return 503 on retries and refreshes, with all other routes still online.
    attempts = []
    def intercept(route):
        attempts.append(route)
        if len(attempts) > 1:
            route.fulfill(status=503, json={'error': 'temporarily unavailable'})

    pattern = '**/api/server-config'
    page.route(pattern, intercept)
    try:
        page.reload(wait_until='domcontentloaded')
        page.get_by_role('heading', name='一起看' if chinese else 'Watch together').wait_for()
        check(len(attempts) == 1, 'public config request was not held')
        check_install_language(page, chinese, custom=custom)
        attempts[0].fulfill(status=503, json={'error': 'temporarily unavailable'})
        switch_language(page, chinese, custom)
        switch_language(page, not chinese, custom)
        check(len(attempts) >= 3, 'expected public config failure after each refresh')
    finally:
        page.unroute(pattern, intercept)


def offline_document(page, url, entry, chinese):
    response = page.goto(url)
    check(response and response.status == 200 and response.from_service_worker and page.url == url,
          f'{urlsplit(url).path} offline status={response.status if response else None}, '
          f'from_worker={response.from_service_worker if response else None}, '
          f'destination={urlsplit(page.url).path}, query_preserved={urlsplit(page.url).query == urlsplit(url).query}')
    check(page.locator('html[data-lune-offline]').count() == 1, 'missing public offline shell marker')
    page.get_by_role('heading', name='暂时无法连接月白' if chinese else re.compile('lune is offline', re.I)).wait_for()
    check(page.locator('#root').is_hidden(), 'private application is visible offline')
    check(page.locator('script[type="module"]').get_attribute('src') == entry, 'unexpected offline build')
    check(not page.get_by_text('Private screening', exact=True).is_visible(), 'room data shown offline')


def offline(context, app, page, invite, entry, chinese, localized=True, custom=None, private_urls=()):
    # A worker can still reach the network outside page-level network emulation.
    app.stop()
    context.set_offline(True)
    offline_document(page, invite, entry, chinese)
    if localized:
        check(page.evaluate('''async () => {
          const photo = await fetch('/earthrise.webp');
          return photo.ok && photo.headers.get('content-type') === 'image/webp' &&
            (await photo.blob()).size > 1024 && getComputedStyle(document.querySelector('#lune-offline'))
              .backgroundImage.includes('/earthrise.webp');
        }'''), 'embedded fallback photo unavailable on the offline screen')
        try:
            check_install_language(page, chinese, online=False, custom=custom)
        except Exception:
            print('offline shell diagnostic', page.evaluate('''async () => ({
              entry:document.querySelector('script[type="module"]').getAttribute('src'), title:document.title, lang:document.documentElement.lang,
              manifest:document.querySelector('link[rel="manifest"]').href, apple:document.querySelector('meta[name="apple-mobile-web-app-title"]')?.content,
              application:document.querySelector('meta[name="application-name"]')?.content, offline:document.documentElement.hasAttribute('data-lune-offline')
            })'''), flush=True)
            raise
    check(page.evaluate('''async entry => {
      const js = await fetch(entry);
      return js.ok && (await js.text()).length > 1024;
    }''', entry), 'cached app JavaScript unavailable offline')
    if localized:
        for path in OFFLINE_ROUTES:
            tab = context.new_page()
            try:
                offline_document(tab, app.client.origin + path + '?view=pwa-smoke', entry, chinese)
                check_install_language(tab, chinese, online=False, custom=custom)
            finally:
                tab.close()
        if private_urls:
            requests = [[url, {}] for url in private_urls] + [[private_urls[-1], {'Range': 'bytes=4-10'}]]
            failures = page.evaluate('''requests => Promise.all(requests.map(async ([url, headers]) => {
              try { await fetch(url, {headers}); return false; }
              catch (e) { return e instanceof TypeError; }
            }))''', requests)
            check(all(failures), 'an offline private request returned a response')
        # Exercise navigate mode separately. A catch-all public fallback can conceal an API failure.
        from playwright.sync_api import Error as PlaywrightError
        probe = context.new_page()
        try:
            for path in ('/pwa-unknown-document', '/api/session'):
                try:
                    probe.goto(app.client.origin + path)
                except PlaywrightError as exc:
                    if re.search(r'net::ERR_(?:INTERNET_DISCONNECTED|CONNECTION_REFUSED|FAILED)', str(exc)):
                        continue
                    raise
                raise AssertionError(f'{path} unexpectedly returned a document offline')
        finally:
            probe.close()
        cache_privacy(page, app.client.origin)


def private_requests(page, app):
    owner = app.owner
    registry = '/api/plugins?' + urlencode({'expectedUser': owner})
    for plugin in ('nas-library', 'magnet-player'):
        app.client.json(registry, method='PUT', data={'id': plugin, 'enabled': True})
    scope = '?' + urlencode({'expectedUser': owner})
    paths = [registry, '/api/session', '/api/watch-room/rooms', '/api/nas/sources',
             '/api/magnet/jobs' + scope, '/api/downloads/providers' + scope,
             '/api/resource-search' + scope + '&kind=movie&q=fixture', '/api/admin/remote-backups',
             '/api/detail?' + urlencode({'source': 'fast', 'id': FILM_ID})]
    responses = page.evaluate('''paths => Promise.all(paths.map(async path => {
      const res = await fetch(path);
      const anon = await fetch(path, {credentials:'omit'});
      return [res.status, res.headers.get('content-type'), anon.status, await res.json()];
    }))''', paths)
    for path, (status, mime, anon_status, _) in zip(paths, responses):
        check(status == 200 and 'application/json' in (mime or '') and anon_status == 401,
              f'{urlsplit(path).path} online responses {status}, {mime}, {anon_status}')
    bodies = {path: response[3] for path, response in zip(paths, responses)}
    check(any(row['id'] == 'smart-source' and row['kind'] == 'tool' and row['enabled'] is True
              for row in bodies[registry]['plugins']), 'incorrect private registry on a controlled page')
    detail = bodies[paths[-1]]
    relay = detail['playback_urls'][0]
    check(detail['title'] == TITLE and relay.startswith('/api/media/relay/'), 'missing private fixture relay')
    observed = page.evaluate('''async url => {
      const full = await fetch(url);
      const part = await fetch(url, {headers: {Range: 'bytes=4-10'}});
      const anon = await fetch(url, {credentials: 'omit'});
      return [full.status, await full.text(), part.status, await part.text(),
              part.headers.get('content-range'), anon.status];
    }''', relay)
    check(observed == [200, MEDIA.decode(), 206, MEDIA[4:11].decode(), f'bytes 4-10/{len(MEDIA)}', 401],
          'authenticated full/range relay or anonymous response was incorrect')
    cache_privacy(page, app.client.origin)
    return [*paths, relay]


def run(context, binary, updated, chinese):
    with setup(binary) as (app, upstream):
        origin = app.client.origin
        upstream.RequestHandlerClass = PwaUpstream
        (upstream.media_dir / 'film.mp4').write_bytes(MEDIA)
        app.stop()
        app.env.update(YTS_API_BASE_URL=upstream.origin, HTTPS_PROXY=upstream.origin,
                       HTTP_PROXY=upstream.origin, NO_PROXY='127.0.0.1,localhost')
        app.start()
        app.login().close()
        cfg = app.client.json(CONFIG)
        cfg['WatchRoomConfig'] = {'enabled': True}
        cfg['SourceConfig'] = [{'key': 'fast', 'name': 'PWA fixture', 'api': upstream.origin + '/cms/fast'}]
        app.client.open(CONFIG, method='PUT', data=cfg).close()
        rid = app.client.json('/api/watch-room/rooms', method='POST', data={'name': 'Private screening'})['id']
        invite = origin + '/watch-room?room=' + rid
        context.add_cookies([{'name': c.name, 'value': c.value, 'url': origin} for c in app.client.cookies])
        page = context.new_page()
        if updated:
            # Chromium assigns a new version ID when replacement worker code activates,
            # including when both builds register exactly the same script URL.
            active_versions = set()
            cdp = context.new_cdp_session(page)

            def activated(event):
                active_versions.update(v['versionId'] for v in event['versions'] if
                                       v['status'] == 'activated' and urlsplit(v['scriptURL']).path == '/sw.js')

            cdp.on('ServiceWorker.workerVersionUpdated', activated)
            cdp.send('ServiceWorker.enable')
        page.goto(invite)
        page.get_by_role('heading', name='Private screening').wait_for()
        first = ready(page)
        first_shell = installed_shell(page, first)
        private_urls = [] if updated else private_requests(page, app)
        wait_for_cache(page, '''async () => {
          const paths = performance.getEntriesByType('resource').map(e => new URL(e.name).pathname);
          const room = paths.find(p => /^\\/assets\\/Rooms-[\\w-]+\\.js$/.test(p));
          return room && !!await caches.match(room);
        }''', None, 'first session did not warm its room chunk')
        install = context.new_cdp_session(page).send('Page.getInstallabilityErrors')
        check(not install['installabilityErrors'], f'Chromium installability errors: {install}')
        manifest = page.request.get(origin + '/manifest.webmanifest').json()
        check(manifest['id'] == manifest['scope'] == manifest['start_url'] == '/', 'manifest root scope')
        check(manifest['display'] == 'standalone', 'manifest display mode')
        for size in [192, 512]:
            icon = next(i for i in manifest['icons'] if i['sizes'] == f'{size}x{size}')
            png = page.request.get(origin + icon['src']).body()
            check(png.startswith(b'\x89PNG\r\n\x1a\n') and int.from_bytes(png[16:20], 'big') == size
                  and int.from_bytes(png[20:24], 'big') == size, 'incorrect icon dimensions')
        session = page.evaluate('''async () => {
          const session = await fetch('/api/session');
          const anon = await fetch('/api/session', {credentials:'omit'});
          await fetch('/api/watch-room/rooms', {method:'POST', headers:{'Content-Type':'application/json'},
            body: JSON.stringify({name:'Private POST'})});
          await fetch('/assets/private-video.mp4', {headers:{Range:'bytes=0-20'}});
          return [session.status, anon.status];
        }''')
        check(session == [200, 401], 'session responses must pass through unchanged')
        cache_privacy(page, origin)
        print('PASS  First session warmed entry, CSS and room chunk; root manifest, icons and cache privacy', flush=True)
        # An upgrade fixture may predate locale-specific manifests.
        if not updated:
            current_shell(first_shell)
            check_install_language(page, chinese)
            page.evaluate('''() => {
              document.querySelector('meta[name="apple-mobile-web-app-title"]').content = 'Custom Apple title';
              document.documentElement.lang = document.documentElement.lang === 'en' ? 'zh-CN' : 'en';
            }''')
            page.wait_for_function('''() => document.querySelector('link[rel="manifest"]').getAttribute('href') ===
              (document.documentElement.lang === 'en' ? '/manifest-en.webmanifest' : '/manifest.webmanifest')''')
            check(page.locator('meta[name="apple-mobile-web-app-title"]').get_attribute('content') == 'Custom Apple title',
                  'changing html lang overwrote an existing site-provided Apple title')
            page.reload()
            switch_language(page, chinese)
            switch_language(page, not chinese)
            print('PASS  Both install names and the Apple title follow language changes and survive reload', flush=True)
        if updated:
            check(len(active_versions) == 1, 'expected one activated worker before the update')
            previous_versions = active_versions.copy()
            with app.client.open('/sw.js') as worker:
                old_worker = worker.read()
        offline(context, app, page, invite, first, chinese, localized=not updated, private_urls=private_urls)
        print(f'PASS  Cold offline navigation on {first_shell}, {first}', flush=True)
        if not updated:
            custom = 'Juniper Cinema · 青杉放映'
            app.start()
            app.login().close()
            cfg.setdefault('SiteConfig', {})['SiteName'] = custom
            app.client.open(CONFIG, method='PUT', data=cfg).close()
            context.set_offline(False)
            page.goto(origin + '/watch-room')
            check_install_language(page, chinese, custom=custom)
            switch_language(page, chinese, custom)
            weak_config(page, not chinese, custom)
            offline(context, app, page, invite, first, not chinese, custom=custom, private_urls=private_urls)
            print('PASS  Custom site and Apple titles survive pending config, config-only 503, locale switches, reloads and offline', flush=True)
            app.start()
            cfg['SiteConfig']['SiteName'] = '月白 Lune'
            app.client.open(CONFIG, method='PUT', data=cfg).close()
            context.set_offline(False)
            page.goto(origin + '/watch-room')
            check_install_language(page, not chinese)
            offline(context, app, page, invite, first, not chinese, private_urls=private_urls)
            print('PASS  Restoring a default alias also restores localized offline branding', flush=True)

        if updated:
            shutil.copy2(updated, app.binary)
            app.start()
            context.set_offline(False)
            page.goto(origin + '/watch-room')
            page.get_by_role('heading', name='一起看' if chinese else 'Watch together').wait_for()
            with app.client.open('/sw.js') as worker:
                changed_worker = old_worker != worker.read()
            if changed_worker:
                # Ask the browser to check now instead of relying on its periodic update timer.
                page.evaluate('async () => { await (await navigator.serviceWorker.ready).update(); }')
                deadline = monotonic() + 30
                while not active_versions - previous_versions:
                    check(monotonic() < deadline, 'Chromium did not activate a second worker version')
                    page.wait_for_timeout(100)
            second = ready(page)
            check(first != second, 'builds must have distinct entry hashes')
            second_shell = installed_shell(page, second)
            current_shell(second_shell)
            cdp.detach()
            private_urls = private_requests(page, app)
            check_install_language(page, chinese)
            offline(context, app, page, invite, second, chinese, private_urls=private_urls)
            print(f'PASS  Existing installation {first_shell} → {second_shell}, {first} → {second}; '
                  f'worker replacement observed: {changed_worker}', flush=True)
        print('PASS  Four cold offline routes, unlisted and API navigation denied, private JSON and full/range media uncached', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--updated-binary', type=Path)
    parser.add_argument('--chromium', type=Path)
    parser.add_argument('--locale', choices=['en-US', 'zh-CN'], default='en-US')
    args = parser.parse_args()
    from playwright.sync_api import sync_playwright
    with TemporaryDirectory(prefix='lune-pwa-profile-') as profile, sync_playwright() as driver:
        with driver.chromium.launch_persistent_context(profile, executable_path=args.chromium, locale=args.locale) as context:
            run(context, args.binary.resolve(), args.updated_binary and args.updated_binary.resolve(), args.locale == 'zh-CN')
