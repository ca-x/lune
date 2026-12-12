#!/usr/bin/env python3
"""Verify Douban and Bangumi routing on a built Lune executable using local fixtures.

    python scripts/provider-proxy-smoke.py target/release/lune --chromium /path/to/chrome

Requires Python Playwright. Each run uses a new SQLite database and browser profiles.
The browser uses the binary’s plugin catalogue and the loopback metadata servers.
"""
import contextlib
import json
import re
from datetime import datetime, timezone
import struct
import threading
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import Error as PlaywrightError, expect, sync_playwright
from smoke import CONFIG, arguments, setup

PROVIDERS = ('douban', 'bangumi')
POSTERS = {'douban': 'https://img9.doubanio.com/view/photo/s_ratio_poster/public/p817.jpg',
           'bangumi': 'https://lain.bgm.tv/pic/cover/c/11/22/817.jpg'}
FIELDS = {'doubanData': ('DoubanProxyType', 'DoubanProxy'),
          'doubanImage': ('DoubanImageProxyType', 'DoubanImageProxy'),
          'bangumiData': ('BangumiApiType', 'BangumiApiProxy'),
          'bangumiImage': ('BangumiImageProxyType', 'BangumiImageProxy')}
DEFAULTS = dict(doubanData='direct', doubanImage='server', bangumiData='cmliussss', bangumiImage='server')
METADATA_PLUGINS = ('douban-catalog', 'douban-data', 'douban-image', 'bangumi-data', 'bangumi-image')


def png(width):
    def chunk(kind, contents):
        return struct.pack('>I', len(contents)) + kind + contents + struct.pack('>I', zlib.crc32(kind + contents))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, 1, 8, 2, 0, 0, 0)) +
            chunk(b'IDAT', zlib.compress(b'\0' + b'\x23\x76\x91' * width)) + chunk(b'IEND', b''))


def label(lane, provider, detail=False):
    return f'{lane} {provider} ' + ('details' if detail else 'listing')


def poster(provider, detail=False):
    return POSTERS[provider] + '?size=' + ('large' if detail else 'small') + '&rev=1'


def provider_payload(lane, provider, target):
    url = urlsplit(target)
    if provider == 'bangumi':
        assert url.hostname == 'api.bgm.tv'
        detail = url.path == '/v0/subjects/817'
        assert detail or url.path == '/calendar'
        item = dict(id=817, name_cn=label(lane, provider, detail), name='Original title',
                    summary='Bangumi fixture synopsis', rating={'score': 8.7},
                    images={key: poster(provider, detail) for key in ('small', 'common', 'large', 'medium')},
                    air_date='2026-02-09', date='2026-02-09')
        return item if detail else [{'weekday': {'id': datetime.now(timezone.utc).isoweekday()}, 'items': [item]}]
    detail = url.path == '/rexxar/api/v2/movie/817'
    assert url.hostname == ('movie.douban.com' if url.path in ('/j/search_subjects', '/j/new_search_subjects') else 'm.douban.com')
    title = label(lane, provider, detail)
    raw = dict(id='817', title=title, rate='8.6', rating={'value': 8.6}, cover=poster(provider, detail),
               pic={key: poster(provider, detail) for key in ('normal', 'large')}, intro='Douban fixture synopsis')
    if detail:
        return raw
    if url.path == '/j/search_subjects':
        return {'subjects': [raw]}
    if url.path == '/j/new_search_subjects':
        return {'data': [raw]}
    assert url.path == '/rexxar/api/v2/subject/recent_hot/movie'
    return {'items': [raw]}


class Proxy(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        url = urlsplit(self.path)
        parts = url.path.strip('/').split('/')
        try:
            lane, family = parts[:2]
            assert lane in ('Site', 'Personal', 'Unavailable', 'Worker') and family in FIELDS
            provider = 'bangumi' if family.startswith('bangumi') else 'douban'
            if family == 'bangumiData' and len(parts) > 2:
                target = 'https://api.bgm.tv/' + '/'.join(parts[2:])
            else:
                target, = parse_qs(url.query)['url']
            # Record only booleans for credential and referrer checks.
            self.server.events.append((lane, family, target, bool(self.headers.get('Cookie')),
                                       bool(self.headers.get('Authorization')), bool(self.headers.get('Referer'))))
            status = 200
            if lane == 'Unavailable':
                status, mime, data = 503, 'application/json', b'{"error":"fixture unavailable"}'
            elif family.endswith('Image'):
                assert target in (poster(provider), poster(provider, True)), target
                width = 5 if lane == 'Personal' else 3
                mime, data = 'image/png', png(width)
            else:
                mime, data = 'application/json', json.dumps(provider_payload(lane, provider, target)).encode()
        except (ValueError, KeyError, AssertionError) as exc:
            self.server.failures.append(f'{self.path}: {exc}')
            status, mime, data = 400, 'application/json', b'{"error":"unexpected fixture request"}'
        self.send_response(status)
        for key, value in [('Content-Type', mime), ('Cache-Control', 'no-store'), ('Access-Control-Allow-Origin', '*'),
                           ('Content-Length', str(len(data)))]:
            self.send_header(key, value)
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(data)


@contextlib.contextmanager
def proxy_fixture():
    with ThreadingHTTPServer(('127.0.0.1', 0), Proxy) as proxy:
        proxy.events, proxy.failures = [], []
        proxy.origin = f'http://127.0.0.1:{proxy.server_port}'
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        try:
            yield proxy
        finally:
            proxy.shutdown()
            thread.join()


def address(proxy, lane, family):
    # Exercise both the legacy Bangumi base URL and the URL-prefix protocol.
    suffix = '/' if family == 'bangumiData' else '?url='
    return f'{proxy.origin}/{lane}/{family}{suffix}'


def configure_site(app, proxy):
    config = app.client.json(CONFIG)
    site = config.setdefault('SiteConfig', {})
    for family, (mode_key, url_key) in FIELDS.items():
        site[mode_key], site[url_key] = 'custom', address(proxy, 'Site', family)
    for provider in ('DoubanConfig', 'BangumiConfig'):
        config.setdefault(provider, {})['enabled'] = True
    config['DoubanConfig']['cookies'] = 'fixture_marker=ordinary'
    app.client.open(CONFIG, method='PUT', data=config).close()
    public = app.client.json('/api/server-config')
    assert public['providerRoutes'] == dict.fromkeys(FIELDS, 'custom'), public.get('providerRoutes')
    assert proxy.origin not in json.dumps(public)
    return config


def backend(app, proxy):
    for provider, path in [('douban', '/api/douban?type=movie&tag=热门&page=1'),
                           ('douban', '/api/douban/categories?kind=movie&category=热门&type=all&page=1'),
                           ('bangumi', '/api/bangumi/calendar?weekday=' + str(datetime.now(timezone.utc).isoweekday()))]:
        path, query = path.split('?')
        rows = app.client.json(path + '?' + urlencode(parse_qs(query), doseq=True))['items']
        assert [(row['id'], row['title'], row['image']) for row in rows] == [('817', label('Site', provider), poster(provider))], rows
        detail = app.client.json(f'/api/{provider}/details?id=817')
        assert detail['title'] == label('Site', provider, True) and 'fixture synopsis' in detail['summary'], detail
        with app.client.open('/api/provider-image/' + provider + '?' + urlencode({'url': poster(provider, True)})) as image:
            assert image.headers.get_content_type() == 'image/png' and image.read() == png(3)
    assert not proxy.failures, proxy.failures
    assert not any(cookie or auth for _, _, _, cookie, auth, _ in proxy.events)
    print('PASS API: real site proxy received the public targets for both providers, decoded posters, lists, categories and details', flush=True)


def builtin_worker(app, proxy, config):
    # The reference allows the operator to select a deployed Smone worker origin.
    separate = {**config, 'SiteConfig': dict(config['SiteConfig']),
                'VideoProxyConfig': {'proxyUrl': f'{proxy.origin}/Worker/bangumiData'}}
    separate['SiteConfig']['BangumiImageProxy'] = f'{proxy.origin}/Worker/bangumiImage'
    app.client.open(CONFIG, method='PUT', data=separate).close()
    try:
        assert app.client.json('/api/bangumi/calendar?route=corsapi')['items'][0]['title'] == label('Worker', 'bangumi')
        assert app.client.json('/api/bangumi/details?id=817&route=corsapi')['title'] == label('Worker', 'bangumi', True)
        query = urlencode({'url': poster('bangumi'), 'route': 'corsapi'})
        with app.client.open('/api/provider-image/bangumi?' + query) as response:
            assert response.read() == png(3)
        print('PASS built-in Smone: configured loopback worker received encoded official calendar, subject and poster URLs', flush=True)
    finally:
        app.client.open(CONFIG, method='PUT', data=config).close()


def deployment_defaults(app):
    assert app.client.json('/api/server-config')['providerRoutes'] == DEFAULTS
    # Existing installs can have the channel keys saved explicitly or absent.
    app.login().close()
    old = app.client.json(CONFIG)
    for mode, address_key in FIELDS.values():
        old['SiteConfig'].pop(mode, None)
        old['SiteConfig'].pop(address_key, None)
    app.client.open(CONFIG, method='PUT', data=old).close()
    env = {'DOUBAN_PROXY_TYPE': 'cmliussss-unified', 'DOUBAN_IMAGE_PROXY_TYPE': 'img3',
           'BANGUMI_API_TYPE': 'sakura', 'BANGUMI_IMAGE_PROXY_TYPE': 'direct'}
    app.stop()
    app.env.update({'NEXT_PUBLIC_' + key: value for key, value in env.items()})
    app.start()
    expect_modes = dict(doubanData='cmliussss-unified', doubanImage='img3', bangumiData='sakura', bangumiImage='direct')
    actual = app.client.json('/api/server-config')['providerRoutes']
    assert actual == expect_modes, actual
    print('PASS defaults: clean installation and all four environment defaults', flush=True)

ROUTES = {
    'doubanData': ['auto', 'direct', 'cors-proxy-zwei', 'cmliussss-cdn-tencent', 'cmliussss-cdn-ali', 'cmliussss-unified', 'custom'],
    'doubanImage': ['auto', 'direct', 'server', 'img3', 'cmliussss-cdn-tencent', 'cmliussss-cdn-ali', 'baidu', 'custom'],
    'bangumiData': ['auto', 'server', 'cmliussss', 'corsapi', 'sakura', 'custom'],
    'bangumiImage': ['auto', 'server', 'cmliussss', 'corsapi', 'sakura', 'direct', 'custom'],
}


def settings(page, origin):
    link = page.locator('a[href="/play-stats?section=settings"]').filter(has_text=re.compile('本地线路设置|Local route settings'))
    if urlsplit(page.url).path == '/discover' and link.count() == 1:
        link.click()
    else:
        page.goto(origin + '/play-stats?section=settings')
    expect(field(page, 'doubanData').locator('select')).to_be_visible()


def field(page, group):
    return page.frame_locator(f'.local-route-field[data-group="{group}"] iframe')


def auto_preferences(page, origin, zh):
    descriptions = {
        'doubanData': '豆瓣官方' if zh else 'Connect to Douban first',
        'doubanImage': '豆瓣原图' if zh else 'original Douban image',
        'bangumiData': 'Bangumi官方' if zh else 'Connect to Bangumi first',
        'bangumiImage': 'Bangumi原图' if zh else 'original Bangumi image',
    }
    selects = {group: field(page, group).locator(f'select[name="{group}"]') for group in ROUTES}
    for select in selects.values():
        select.select_option(label='自动（失败时换线）' if zh else 'Automatic (switch on failure)')
    page.reload()
    for group, select in selects.items():
        expect(select).to_have_value('auto')
        expect(select).to_have_accessible_description(re.compile(descriptions[group]))

    calls = []
    pattern = re.compile(r'/api/(?:douban/(?:categories|details)|bangumi/(?:calendar|details)|provider-image/(?:douban|bangumi))\?')

    def automatic(route):
        url = urlsplit(route.request.url)
        group, leaf = url.path.split('/')[2:]
        params = parse_qs(url.query)
        calls.append((url.path, params.get('route', ['site'])[0]))
        if group == 'provider-image':
            assert params.get('url', [None])[0] in (poster(leaf), poster(leaf, True))
            route.fulfill(content_type='image/png', body=png(4))
        else:
            detail = leaf == 'details'
            sample = {'id': '817', 'title': label('Auto', group, detail), 'image': poster(group, detail)}
            route.fulfill(json=sample if detail else {'items': [sample]})

    page.route(pattern, automatic)
    try:
        for provider, listing in [('douban', 'categories'), ('bangumi', 'calendar')]:
            calls.clear()
            page.goto(origin + f'/discover?provider={provider}')
            card = page.locator('.discovery-results li').filter(has_text=label('Auto', provider))
            expect(card.locator('img')).to_have_js_property('naturalWidth', 4)
            card.get_by_role('button', name=re.compile('查看详情' if zh else 'View details', re.I)).click()
            dialog = page.get_by_role('dialog')
            expect(dialog).to_contain_text(label('Auto', provider, True))
            expect(dialog.locator('img')).to_have_js_property('naturalWidth', 4)
            assert calls == [(f'/api/{provider}/{listing}', 'auto'), (f'/api/provider-image/{provider}', 'auto'),
                             (f'/api/{provider}/details', 'auto'), (f'/api/provider-image/{provider}', 'auto')], calls
            page.keyboard.press('Escape')

        settings(page, origin)
        selects['doubanData'].select_option('direct')
        calls.clear()
        page.goto(origin + '/discover?provider=douban')
        expect(page.get_by_text(label('Auto', 'douban'))).to_be_visible()
        assert calls[0] == ('/api/douban/categories', 'direct'), calls
    finally:
        page.unroute(pattern, automatic)

    settings(page, origin)
    for group, select in selects.items():
        field(page, group).get_by_role('button', name='跟随站点' if zh else 'Use site default').press('Enter')
        expect(select).to_have_value('custom')
    print('PASS four Auto preferences: accessible descriptions, reload, same-origin listing/detail/poster routes, manual Direct and site reset', flush=True)


def custom_route(page, proxy, group, zh, lane):
    select = field(page, group).locator(f'select[name="{group}"]')
    section = field(page, group)
    if select.input_value() == 'custom':
        section.get_by_role('button', name=re.compile('使用个人地址|编辑地址|Use a personal address|Edit address')).press('Enter')
    else:
        select.select_option('custom')
    section.get_by_role('textbox').fill(address(proxy, lane, group))
    section.get_by_role('button', name='保存地址' if zh else 'Save address').press('Enter')
    expect(section.get_by_text('个人线路' if zh else 'Personal route', exact=True)).to_be_visible()


def inspect_subject(page, origin, provider, data_lane, image_lane, zh):
    if urlsplit(page.url).path == '/play-stats':
        page.locator(f'.local-route-provider a[href="/discover?provider={provider}"]').click()
    else:
        page.goto(origin + '/discover?provider=' + provider)
    card = page.locator('.discovery-results li').filter(has_text=label(data_lane, provider)).first
    expect(card).to_be_visible()
    expected_width = 5 if image_lane == 'Personal' else 3
    expect(card.locator('img')).to_have_js_property('naturalWidth', expected_width)
    assert card.locator('a[href^="https://"]').count() > 0
    card.get_by_role('button', name=re.compile('查看详情' if zh else 'View details', re.I)).click()
    dialog = page.get_by_role('dialog')
    expect(dialog).to_contain_text(label(data_lane, provider, True))
    expect(dialog).to_contain_text('fixture synopsis')
    expect(dialog.locator('img')).to_have_js_property('naturalWidth', expected_width)
    page.keyboard.press('Escape')
    expect(dialog).not_to_be_visible()


def fallback(page, origin, site_mode, zh, *, error, explicit=False, second_error=False):
    # Inject only the documented same-origin calendar response. Success-path data,
    # custom URLs, pictures and configuration use the real binary/proxy elsewhere.
    attempts = []
    before = page.evaluate('() => Object.fromEntries(Object.entries(localStorage).filter(([k])=>k.startsWith("lune.provider-routes")))')
    def calendar(route):
        selected = parse_qs(urlsplit(route.request.url).query).get('route', ['site'])[0]
        attempts.append(selected)
        if len(attempts) > 1 and not second_error:
            route.fulfill(json={'items': [{'id':'817', 'title':'Calendar mirror active'}]})
        elif error == 'network':
            route.abort('connectionfailed')
        else:
            route.fulfill(status=error, json={'error':f'Provider returned HTTP {error}'})
    pattern = '**/api/bangumi/calendar*'
    page.route(pattern, calendar)
    try:
        page.goto(origin + '/discover?provider=bangumi')
        allowed = not explicit and site_mode in ('server', 'direct') and (error == 'network' or error >= 500)
        if allowed and not second_error:
            expect(page.get_by_text('Calendar mirror active')).to_be_visible()
            expect(page.get_by_role('status').filter(has_text=re.compile(r'CMLiussss', re.I))).to_be_visible()
        else:
            expect(page.get_by_role('button', name='重试' if zh else 'Retry', exact=True)).to_be_visible()
        assert attempts == (['server'] if explicit else ['site']) + (['cmliussss'] if allowed else []), (error, explicit, attempts)
        assert page.evaluate('() => Object.fromEntries(Object.entries(localStorage).filter(([k])=>k.startsWith("lune.provider-routes")))') == before
    finally:
        page.unroute(pattern, calendar)


def exercise(browser, app, proxy, config, zh):
    origin = app.client.origin
    context = browser.new_context(locale='zh-CN' if zh else 'en-US', timezone_id='UTC',
                                  viewport={'width':390 if zh else 1280, 'height':844 if zh else 820},
                                  is_mobile=zh, has_touch=zh, service_workers='block')
    try:
        # Chromium can require permission for the separate loopback proxy origin.
        try:
            context.grant_permissions(['local-network-access'], origin=origin)
        except PlaywrightError as error:
            if 'Unknown permission' not in str(error):
                raise
        context.add_cookies([{'name':c.name,'value':c.value,'url':origin} for c in app.client.cookies])
        page = context.new_page()
        page.set_default_timeout(8000)
        page.goto(origin + '/plugins')
        page.get_by_role('link', name='豆瓣资料加速设置' if zh else 'Douban data acceleration settings').click()
        expect(page).to_have_url(origin + '/play-stats?section=settings')
        data = page.evaluate("async user => (await fetch('/api/plugins?expectedUser=' + encodeURIComponent(user))).json()", app.owner)
        enabled = {p['id'] for p in data['plugins'] if p['kind'] == 'metadata' and p['enabled']}
        assert set(METADATA_PLUGINS) <= enabled, enabled
        expect(page.get_by_role('heading', name='数据与图片线路' if zh else 'Data and image routes')).to_be_visible()
        for group, options in ROUTES.items():
            select = field(page, group).locator(f'select[name="{group}"]')
            expect(select).to_be_visible()
            assert select.locator('option').evaluate_all('options=>options.map(o=>o.value)') == options
            expect(field(page, group).get_by_text('站点默认' if zh else 'Site default', exact=True)).to_be_visible()
        auto_preferences(page, origin, zh)
        for provider in PROVIDERS:
            inspect_subject(page, origin, provider, 'Site', 'Site', zh)
        for provider in PROVIDERS:
            settings(page, origin)
            custom_route(page, proxy, provider + 'Data', zh, 'Personal')
            inspect_subject(page, origin, provider, 'Personal', 'Site', zh)
            settings(page, origin)
            custom_route(page, proxy, provider + 'Image', zh, 'Personal')
            inspect_subject(page, origin, provider, 'Personal', 'Personal', zh)
        settings(page, origin)
        page.reload()
        for group in ROUTES:
            expect(field(page, group).get_by_text('个人线路' if zh else 'Personal route', exact=True)).to_be_visible()
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        # An unavailable personal Bangumi proxy is retried only when requested.
        custom_route(page, proxy, 'bangumiData', zh, 'Unavailable')
        automatic = []
        def observe(request):
            if '/api/bangumi/calendar' in request.url:
                automatic.append(request.url)
        page.on('request', observe)
        start = len(proxy.events)
        page.goto(origin + '/discover?provider=bangumi')
        retry = page.get_by_role('button', name='重试' if zh else 'Retry', exact=True)
        expect(retry).to_be_visible()
        retry.click()
        expect(retry).to_be_visible()
        assert [event[0] for event in proxy.events[start:] if event[1]=='bangumiData'] == ['Unavailable'] * 2
        assert not automatic, automatic
        page.remove_listener('request', observe)
        settings(page, origin)
        page.get_by_role('button', name='恢复默认' if zh else 'Restore defaults').click()
        inspect_subject(page, origin, 'bangumi', 'Site', 'Site', zh)
        settings(page, origin)
        fallback(page, origin, 'custom', zh, error=503)
        config['SiteConfig']['BangumiApiType'] = 'server'
        app.client.open(CONFIG, method='PUT', data=config).close()
        for error in ('network', 503, 429, 401):
            fallback(page, origin, 'server', zh, error=error)
        # The calendar's upstream 401 must leave the current account's UI and cookie usable.
        account_menu = '账户菜单' if zh else 'Account menu'
        page.get_by_role('button', name=account_menu).click()
        menu = page.get_by_role('dialog', name=account_menu)
        expect(menu).to_contain_text(app.owner)
        assert page.evaluate("async () => (await (await fetch('/api/session')).json()).username") == app.owner
        menu.get_by_role('link', name='数据与图片线路' if zh else 'Data and image routes').click()
        expect(field(page, 'bangumiData').locator('select')).to_be_visible()
        fallback(page, origin, 'server', zh, error=502, second_error=True)
        config['SiteConfig']['BangumiApiType'] = 'direct'
        app.client.open(CONFIG, method='PUT', data=config).close()
        fallback(page, origin, 'direct', zh, error=503)
        config['SiteConfig']['BangumiApiType'] = 'server'
        app.client.open(CONFIG, method='PUT', data=config).close()
        settings(page, origin)
        page.reload()
        expect(field(page, 'bangumiData').locator('select')).to_have_value('server')
        field(page, 'bangumiData').get_by_role('button', name='固定此线路' if zh else 'Use only this route').press('Enter')
        fallback(page, origin, 'server', zh, error=503, explicit=True)
        assert not proxy.failures, proxy.failures
        for lane, group, target, cookie, auth, referer in proxy.events:
            assert not cookie and not auth, (lane, group, target)
            if lane in ('Personal', 'Unavailable'):
                assert not referer, (lane, group)
        print(f'PASS {"zh / phone" if zh else "en / desktop"}: four selectors, decoded site/personal art, independent list/detail routes, refresh, reset and manual recovery', flush=True)
        print('PASS calendar: exactly one CML fallback for site/official on network or 5xx, visible notice, preferences preserved; 4xx, explicit and custom stay on their route', flush=True)
        print('PASS native plugin catalogue and upstream 401: signed-in account menu, session and settings link remain usable', flush=True)
    finally:
        context.close()
        config['SiteConfig']['BangumiApiType'] = 'custom'
        app.client.open(CONFIG, method='PUT', data=config).close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    with setup(args.binary) as (app, _), proxy_fixture() as proxy, sync_playwright() as driver:
        deployment_defaults(app)
        app.login().close()
        config = configure_site(app, proxy)
        backend(app, proxy)
        builtin_worker(app, proxy, config)
        with driver.chromium.launch(executable_path=args.chromium) as browser:
            for zh in (False, True):
                exercise(browser, app, proxy, config, zh)
