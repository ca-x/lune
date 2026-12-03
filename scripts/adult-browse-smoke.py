#!/usr/bin/env python3
"""Exercise adult library pagination and playback against a loopback CMS in Chromium."""

import argparse
import json
import secrets
import subprocess
import sys
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
from smoke import CONFIG, MOVIE_CATEGORY, Client, FixtureHandler, check, setup


ADULT_CATEGORY = '18+ Fixture'
ORDINARY_CATEGORY = MOVIE_CATEGORY
ROWS = {
    'fast': [(71, 'Fixture A', ADULT_CATEGORY), (72, 'Fixture B', ORDINARY_CATEGORY),
             (73, 'Fixture C', ADULT_CATEGORY), (74, 'Fixture D', ADULT_CATEGORY)],
    'slow': [(81, 'Fixture A', ADULT_CATEGORY), (83, 'Fixture C', ADULT_CATEGORY),
             (84, 'Fixture D', ADULT_CATEGORY)],
}


class CatalogFixture(FixtureHandler):
    def do_GET(self):
        html = '/site/fast/index.php/vod/detail/id/'
        if self.path == html + '71.html':
            self.reply(f'<p>{self.server.origin}/media/missing.m3u8</p>'.encode(), 'text/html')
        elif self.path in (html + '72.html', html + '75.html'):
            if self.path.endswith('/72.html') and self.server.delay_detail:
                time.sleep(7)
            self.reply(f'<p>{self.server.origin}/media/live.m3u8</p>'.encode(), 'text/html')
        else:
            super().do_GET()

    def cms(self, source, params):
        def value(key, default=''):
            return params.get(key, [default])[0]

        if value('ac') == 'list':
            payload = {'class': [{'type_id': 7, 'type_name': ADULT_CATEGORY},
                                 {'type_id': 8, 'type_name': ORDINARY_CATEGORY}]}
        else:
            page = int(value('pg', '1'))
            ident, term, category = value('ids'), value('wd'), value('t')
            if ident or term:
                rows = [row for row in ROWS[source] if str(row[0]) == ident or row[1] == term]
                if ident == '75' and source == 'fast':
                    rows = [(75, 'Classified fixture', ADULT_CATEGORY)]
                count = 1
            else:
                if source == 'slow' and page in self.server.gates:
                    self.server.gates[page].wait(8)
                elif source == 'slow':
                    time.sleep(0.15)
                rows = ROWS[source] if source == 'fast' else [ROWS[source][1]]
                rows = [row for row in rows if not category or category == ('7' if row[2] == ADULT_CATEGORY else '8')]
                count = 2 if category == '8' else (12 if page == 8 else max(9, min(page, 11)))
                if source == 'slow':
                    count = 7771
                if page > count:
                    rows = []
            items = [self.film(row, bool(ident)) for row in rows]
            payload = {'list': items, 'page': page, 'pagecount': count}
        self.reply(json.dumps(payload).encode(), 'application/json')

    def film(self, row, detail):
        ident, title, category = row
        if detail and ident == 71:
            title += ' Alternate metadata'
        address = 'missing.mp4' if ident in (73, 74) else 'film.mp4'
        playable = '' if detail and ident in (72, 75) else 'Feature$' + self.server.origin + '/media/' + address
        return {'vod_id': ident, 'vod_name': title, 'vod_year': '2026', 'type_name': category,
                'vod_play_url': playable}


def configure(app, upstream):
    upstream.RequestHandlerClass = CatalogFixture
    upstream.delay_detail = False
    upstream.gates = {index: threading.Event() for index in range(8, 13)}
    upstream.gates[8].set()
    subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', '-y', '-f', 'lavfi', '-i',
                    'testsrc2=size=192x108:rate=12', '-t', '16', '-threads', '1', '-c:v',
                    'libx264', '-pix_fmt', 'yuv420p', '-g', '24', '-sc_threshold', '0', '-movflags', '+faststart',
                    str(upstream.media_dir / 'film.mp4')], check=True, timeout=20)
    subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', '-y', '-i', 'film.mp4', '-c', 'copy',
                    '-f', 'hls', '-hls_playlist_type', 'vod', '-hls_segment_filename', 'part%02d.ts',
                    'live.m3u8'], cwd=upstream.media_dir, check=True, timeout=20)
    app.login().close()
    config = upstream.config()
    config['api_site'].pop('broken')
    config['api_site']['fast']['detail'] = upstream.origin + '/site/fast'
    config['SiteConfig'].update(ShowAdultContent=True, DisableYellowFilter=True)
    app.client.json(CONFIG, method='PUT', data=config)
    return config


def browser_context(browser, account, upstream, web_dist):
    context = browser.new_context(base_url=account.origin, locale='en-US',
                                  viewport={'width': 1250, 'height': 800}, service_workers='block')
    context.add_cookies([{'name': cookie.name, 'value': cookie.value, 'url': account.origin}
                         for cookie in account.cookies])

    def local_only(route):
        url = urlsplit(route.request.url)
        origin = f'{url.scheme}://{url.netloc}'
        if origin == upstream.origin:
            route.continue_()
        elif origin != account.origin:
            route.abort()
        elif web_dist and not url.path.startswith('/api/'):
            asset = (web_dist / url.path.lstrip('/')).resolve()
            if route.request.is_navigation_request():
                asset = web_dist / 'index.html'
            if asset.is_relative_to(web_dist) and asset.is_file():
                route.fulfill(path=asset)
            else:
                route.continue_()
        else:
            route.continue_()

    context.route('**/*', local_only)
    return context


def browse_url(category, **params):
    return '/source-browser?' + urlencode({'genre': category, **params})


def card(page, title):
    return page.locator('a.film-card').filter(has=page.get_by_text(title, exact=True))


def source_requests(page):
    requests = []

    def capture(request):
        url = urlsplit(request.url)
        if url.path in ('/api/search', '/api/search/ws'):
            requests.append(('scan',))
        elif url.path == '/api/detail':
            params = parse_qs(url.query)
            requests.append(('detail', *params.get('source', []), *params.get('id', [])))
        elif url.path.startswith('/api/plugins/smart-source/'):
            requests.append((url.path.rsplit('/', 1)[-1],))

    page.on('request', capture)
    return requests


def decoded(page, start=False):
    if start:
        page.locator('video').press('Space')
    page.wait_for_function('''() => {
        const v = document.querySelector('video');
        return v && v.currentTime > 0.3 && v.videoWidth > 0 && !v.error &&
            v.getVideoPlaybackQuality().totalVideoFrames >= 4;
    }''', timeout=22_000)


def playback(context, app, upstream):
    page = context.new_page()
    page.goto('/')
    spotlight = page.get_by_role('region', name='In focus')
    expect(spotlight.get_by_role('heading')).to_have_text('Fixture B')
    expect(spotlight.get_by_role('button', name='Next featured title')).to_have_count(0)
    print('PASS  the default Spotlight shows the regular film in an authorized mixed catalogue', flush=True)
    requests = source_requests(page)
    for ident, title, category in [(71, 'Fixture A', ADULT_CATEGORY), (72, 'Fixture B', ORDINARY_CATEGORY)]:
        page.goto('/source-browser?source=fast')
        card(page, title).click()
        decoded(page, start=True)
        check(requests == [('detail', 'fast', str(ident))], f'source entry order: {requests}')
        requests.clear()
        page.goto(browse_url(category))
        link = card(page, title)
        href = parse_qs(urlsplit(link.get_attribute('href')).query)
        check(href.get('source') == ['fast'] and href.get('id') == [str(ident)], 'missing original source or ID')
        upstream.delay_detail = ident == 72
        try:
            link.click()
            decoded(page)
        finally:
            upstream.delay_detail = False
        check(requests == [('detail', 'fast', str(ident))], f'category entry order: {requests}')
        print(f'PASS  direct and category entry decode the same source/ID, category {ident}, requests {requests}', flush=True)
        if ident == 71:
            page.get_by_role('button', name='Switch source', exact=True).click()
            alternate = page.get_by_role('dialog').get_by_role('button', name='Archive')
            expect(alternate).to_be_visible(timeout=12_000)
            alternate.click()
            page.wait_for_url('**source=slow**')
            decoded(page)
            check(('scan',) in requests and requests[-1] == ('detail', 'slow', '81'), f'manual switch: {requests}')
            print(f'PASS  source picker searches on demand and switches to the alternate, requests {requests}', flush=True)
        requests.clear()
    page.goto(browse_url(ADULT_CATEGORY))
    link = card(page, 'Fixture C')
    expect(link).to_contain_text('2 sources')
    link.click()
    decoded(page)
    check(requests == [('detail', 'fast', '73'), ('detail', 'slow', '83')], f'known alternate order: {requests}')
    print(f'PASS  failed origin falls back to the other card source, requests {requests}', flush=True)
    requests.clear()
    page.goto(browse_url(ADULT_CATEGORY))
    card(page, 'Fixture D').click()
    decoded(page)
    check(requests[:2] == [('detail', 'fast', '74'), ('scan',)] and ('detail', 'slow', '84') in requests,
          f'recovery search order: {requests}')
    print(f'PASS  failed origin triggers a search when the card has no alternate, requests {requests}', flush=True)
    page.close()
    app.client.json('/api/plugins?' + urlencode({'expectedUser': app.owner}), method='PUT',
                    data={'id': 'smart-source', 'enabled': False})
    page = context.new_page()
    requests = source_requests(page)
    page.goto(browse_url(ADULT_CATEGORY))
    card(page, 'Fixture A').click()
    decoded(page)
    check(requests == [('detail', 'fast', '71')], f'category entry with Smart Source disabled: {requests}')
    print('PASS  original source starts with Smart Source disabled', flush=True)
    page.close()


def pagination(context, upstream):
    page = context.new_page()
    upstream.gates[8].clear()
    page.goto(browse_url(ADULT_CATEGORY, page=8))
    pages = page.get_by_role('navigation', name='Library pages')
    next_page = pages.get_by_role('button', name='Next')
    try:
        for current in (8, 9, 10, 11, 12):
            expect(pages).to_contain_text(f'Page {current} · At least 12 pages')
            if current < 12:
                expect(next_page).to_be_enabled()
                next_page.click()
        expect(next_page).to_be_enabled()
        upstream.gates[12].set()
        expect(pages).to_contain_text('12 / 7771')
        expect(next_page).to_be_enabled()
        print('PASS  pages 8–12 inherited 12 as the lower bound until the slow source reported 7771', flush=True)
        page.get_by_role('combobox', name='Video source').select_option('fast')
        page.get_by_role('button', name=ORDINARY_CATEGORY, exact=True).click()
        expect(pages).to_contain_text('1 / 2')
        next_page.click()
        expect(pages).to_contain_text('2 / 2')
        expect(next_page).to_be_disabled()
        print('PASS  a different source and category uses its own final page count', flush=True)
    finally:
        for gate in upstream.gates.values():
            gate.set()
        page.close()


def permissions(browser, app, upstream, web_dist):
    member = Client(app.client.origin)
    password = secrets.token_urlsafe(18)
    user = 'browse_' + secrets.token_hex(4)
    member.json('/api/register', method='POST', data=dict(username=user, password=password, confirmPassword=password))
    app.client.json('/api/admin/user', method='POST', data={'action': 'updateUserApis',
                    'targetUsername': user, 'showAdultContent': False})
    member.open('/api/detail?source=fast&id=71', status=404).close()
    protected_html = '/api/detail?source=fast&id=75'
    check(app.client.json(protected_html)['episodes'][0].endswith('/media/live.m3u8'),
          'owner can open classified HTML playback')
    member.open(protected_html, status=404).close()
    allowed = member.json('/api/detail?source=fast&id=72')
    check(allowed['title'] == 'Fixture B' and allowed['episodes'][0].endswith('/media/live.m3u8'),
          'allowed normal film keeps structured metadata and HTML playback')
    anon = Client(member.origin)
    anon.open('/api/detail?source=fast&id=71', status=401).close()
    with browser_context(browser, member, upstream, web_dist) as context:
        page = context.new_page()
        page.goto(browse_url(ADULT_CATEGORY))
        expect(page.get_by_role('heading', name='No titles on this page')).to_be_visible()
        expect(card(page, 'Fixture A')).to_have_count(0)
    print('PASS  classified HTML playback respects access, while an allowed film keeps its playable fallback', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--web-dist', type=Path, help='serve a separate Vite build over the same fixture API')
    parser.add_argument('--chromium', type=Path, help='use this local Chromium executable')
    args = parser.parse_args()
    web_dist = args.web_dist.resolve() if args.web_dist else None
    if web_dist and not (web_dist / 'index.html').is_file():
        parser.error('--web-dist must contain index.html')
    with setup(args.binary.resolve()) as (app, upstream), sync_playwright() as playwright:
        configure(app, upstream)
        browser = playwright.chromium.launch(executable_path=args.chromium, args=['--no-sandbox'])
        try:
            with browser_context(browser, app.client, upstream, web_dist) as context:
                pagination(context, upstream)
                playback(context, app, upstream)
            permissions(browser, app, upstream, web_dist)
        finally:
            browser.close()


if __name__ == '__main__':
    main()
