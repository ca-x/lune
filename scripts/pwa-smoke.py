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
from urllib.parse import urlsplit

from smoke import CONFIG, check, setup


CACHE_KEYS = '''async () => {
  const keys = [];
  for (const name of await caches.keys()) {
    const cache = await caches.open(name);
    for (const key of await cache.keys()) keys.push(key.url);
  }
  return keys;
}'''


def ready(page):
    page.wait_for_function('navigator.serviceWorker.controller !== null')
    entry = page.locator('script[type="module"][src^="/assets/"]').get_attribute('src')
    check(bool(entry), 'missing production entry')
    page.wait_for_function('''async path => {
      const shell = await caches.match('/index.html');
      return (await shell?.text())?.includes(path) && !!await caches.match(path);
    }''', arg=entry)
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


def offline(context, app, page, invite, entry, chinese, localized=True, custom=None):
    # Stop the real server too: a worker can make requests outside page-level network emulation.
    app.stop()
    context.set_offline(True)
    response = page.goto(invite)
    check(response.from_service_worker, 'offline navigation did not come from the worker')
    page.get_by_role('heading', name='暂时无法连接月白' if chinese else re.compile('lune is offline', re.I)).wait_for()
    if localized:
        try:
            check_install_language(page, chinese, online=False, custom=custom)
        except Exception:
            print('offline shell diagnostic', page.evaluate('''async () => ({
              entry:document.querySelector('script[type="module"]').getAttribute('src'), title:document.title, lang:document.documentElement.lang,
              manifest:document.querySelector('link[rel="manifest"]').href, apple:document.querySelector('meta[name="apple-mobile-web-app-title"]')?.content,
              application:document.querySelector('meta[name="application-name"]')?.content, offline:document.documentElement.hasAttribute('data-lune-offline')
            })'''), flush=True)
            raise
    check(page.locator('#root').is_hidden(), 'private application is visible offline')
    check(page.locator('script[type="module"]').get_attribute('src') == entry, 'unexpected offline build')
    check(not page.get_by_text('Private screening', exact=True).is_visible(), 'room data shown offline')
    check(page.evaluate('''async entry => {
      const js = await fetch(entry);
      return js.ok && (await js.text()).length > 1024;
    }''', entry), 'cached app JavaScript unavailable offline')


def run(context, binary, updated, chinese):
    with setup(binary) as (app, _):
        origin = app.client.origin
        app.login().close()
        cfg = app.client.json(CONFIG)
        cfg['WatchRoomConfig'] = {'enabled': True}
        app.client.open(CONFIG, method='PUT', data=cfg).close()
        rid = app.client.json('/api/watch-room/rooms', method='POST', data={'name': 'Private screening'})['id']
        invite = origin + '/watch-room?room=' + rid
        context.add_cookies([{'name': c.name, 'value': c.value, 'url': origin} for c in app.client.cookies])
        page = context.new_page()
        page.goto(invite)
        page.get_by_role('heading', name='Private screening').wait_for()
        first = ready(page)
        page.wait_for_function('''async () => {
          const paths = performance.getEntriesByType('resource').map(e => new URL(e.name).pathname);
          const room = paths.find(p => /^\\/assets\\/Rooms-[\\w-]+\\.js$/.test(p));
          return room && !!await caches.match(room);
        }''')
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
        for key in page.evaluate(CACHE_KEYS):
            url = urlsplit(key)
            check(url.netloc == urlsplit(origin).netloc and not url.query and bool(re.fullmatch(
                r'/index\.html|/manifest(?:-en)?\.webmanifest|/icon-\d+\.png|/assets/[\w.-]+-[\w-]{8}\.(?:js|css)',
                url.path)), 'unexpected private or media cache entry')
        print('PASS  First session warmed entry, CSS and room chunk; root manifest, icons and cache privacy', flush=True)
        # An upgrade fixture may predate locale-specific manifests.
        if not updated:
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
        offline(context, app, page, invite, first, chinese, localized=not updated)
        print('PASS  Cold document navigation with server stopped and browser offline', flush=True)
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
            offline(context, app, page, invite, first, not chinese, custom=custom)
            print('PASS  Custom site and Apple titles survive pending config, config-only 503, locale switches, reloads and offline', flush=True)
            app.start()
            cfg['SiteConfig']['SiteName'] = '月白 Lune'
            app.client.open(CONFIG, method='PUT', data=cfg).close()
            context.set_offline(False)
            page.goto(origin + '/watch-room')
            check_install_language(page, not chinese)
            offline(context, app, page, invite, first, not chinese)
            print('PASS  Restoring a default alias also restores localized offline branding', flush=True)

        if updated:
            shutil.copy2(updated, app.binary)
            app.start()
            context.set_offline(False)
            page.goto(origin + '/watch-room')
            page.get_by_role('heading', name='一起看' if chinese else 'Watch together').wait_for()
            second = ready(page)
            check(first != second, 'builds must have distinct entry hashes')
            # A previous worker can warm the new JS before the updated worker has
            # activated. Both localized manifests are ready at the end of its install.
            page.wait_for_function('''async () => {
              const reg = await navigator.serviceWorker.getRegistration();
              return reg?.active && reg.active === navigator.serviceWorker.controller &&
                reg.active.state === 'activated' && !reg.installing && !reg.waiting &&
                !!await caches.match('/manifest-en.webmanifest') && !!await caches.match('/manifest.webmanifest');
            }''')
            check_install_language(page, chinese)
            offline(context, app, page, invite, second, chinese)
            print('PASS  Existing installation adopted second binary and launched new build offline', flush=True)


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
