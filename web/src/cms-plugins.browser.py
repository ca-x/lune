"""Run against a Lune binary with embedded web assets. Uses only loopback CMS feeds."""
import json
import secrets
import sys
from pathlib import Path
from threading import Event
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
from smoke import CONFIG, FixtureHandler, arguments, setup


class Dramas(FixtureHandler):
    def cms(self, source, query):
        if source == 'slow' and query.get('ac') == ['detail']:
            self.server.refetch_started.set()
            self.server.release_refetch.wait(15)
        title = 'Drama Amber' if source == 'fast' else 'Drama Indigo'
        record = {'vod_id': 42, 'vod_name': title, 'type_id': 7, 'type_name': '短剧',
                  'vod_play_url': 'One$' + self.server.origin + '/media/film.mp4'}
        body = {'code': 1, 'class': [{'type_id': 7, 'type_name': '短剧'}],
                'page': 1, 'pagecount': 1, 'list': [record]}
        self.reply(json.dumps(body).encode(), 'application/json')


def verify(browser, app, feed, token, mobile):
    zh = mobile
    context = browser.new_context(locale='zh-CN' if zh else 'en-US', has_touch=mobile,
                                  is_mobile=mobile, viewport={'width': 390 if mobile else 1280, 'height': 850},
                                  service_workers='block')
    if mobile:
        context.add_init_script('window.BroadcastChannel = undefined')
    origin = app.client.origin
    context.add_cookies([{'name': c.name, 'value': c.value, 'url': origin} for c in app.client.cookies])
    errors = []

    def visit(path):
        page = context.new_page()
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.goto(origin + path, wait_until='domcontentloaded')
        return page

    sources = visit('/admin?section=sources')

    def toggle(key, enabled):
        control = sources.locator(f'input[name="cms:{key}"]')
        control.focus()
        with sources.expect_response(lambda r: urlsplit(r.url).path == '/api/plugins'
                                     and r.request.method == 'PUT' and r.ok):
            control.press('Space')
        expect(control).to_be_checked(checked=enabled)

    def card(page, title):
        return page.locator('.discovery-results').get_by_text(title, exact=True)

    try:
        listing = visit('/discover?provider=shortdrama')
        search = visit('/discover?provider=shortdrama')
        search.locator('.discovery-form input[name=q]').fill('Drama')
        with search.expect_response(lambda r: urlsplit(r.url).path == '/api/shortdrama/search' and r.ok):
            search.locator('.discovery-form button[type=submit]').click()
        for page in (listing, search):
            expect(card(page, 'Drama Amber')).to_be_visible()
            expect(card(page, 'Drama Indigo')).to_be_visible()

        admin = visit('/admin')
        admin.get_by_role('tab', name='播放源' if zh else 'Playback sources', exact=True).click()
        admin.get_by_text('检查播放源' if zh else 'Check playback sources', exact=True).click()
        probe = admin.locator('section').filter(has=admin.get_by_role('heading', name='影视源检测' if zh else 'Test a video source'))
        probe.locator('select').select_option('fast')
        probe.locator('input').fill('Drama')
        probe.locator('button').click()
        expect(probe.locator('.diagnostic-result')).to_contain_text('Drama Amber')

        tv = visit('/tvbox')
        tv.locator('input[name=token]').fill(token)
        tv.get_by_role('button', name='验证令牌' if zh else 'Verify token').click()
        tv.locator('#int-site-label + select').select_option('fast')
        tv.locator('.int-section input[name=q]').fill('Drama')
        tv.locator('.int-section input[name=q]').press('Enter')
        expect(tv.locator('.int-list')).to_contain_text('Drama Amber')

        # Keep both replacement listings in flight while testing revocation of the warm data.
        feed.refetch_started.clear()
        feed.release_refetch.clear()
        toggle('fast', False)
        assert feed.refetch_started.wait(5), 'Remaining CMS was never queried'
        for page in (listing, search):
            expect(card(page, 'Drama Amber')).to_have_count(0, timeout=3000)
        expect(probe.locator('.diagnostic-result')).to_have_count(0)
        expect(probe.locator('option[value=fast]')).to_have_count(0)
        expect(tv.locator('.int-list')).to_have_count(0)
        expect(tv.locator('#int-site-label + select')).to_have_value('slow')
        assert app.client.json('/api/source-weights')['weights'] == {'slow': 35}
        feed.release_refetch.set()
        for page in (listing, search):
            expect(card(page, 'Drama Indigo')).to_be_visible()
            expect(card(page, 'Drama Amber')).to_have_count(0)

        toggle('slow', False)
        for page in (listing, search):
            expect(page.get_by_text('服务未启用' if zh else 'Provider unavailable', exact=True)).to_be_visible()
            expect(page.locator('.discovery-results')).to_have_count(0)
        search.go_back()
        expect(search.get_by_text('服务未启用' if zh else 'Provider unavailable', exact=True)).to_be_visible()
        assert app.client.json('/api/source-weights')['weights'] == {}
        expect(tv.locator('#int-site-label + select')).to_have_count(0)
        toggle('fast', True)
        for page in (listing, search):
            expect(card(page, 'Drama Amber')).to_be_visible()
            expect(card(page, 'Drama Indigo')).to_have_count(0)
        expect(probe.locator('.diagnostic-result')).to_have_count(0)
        expect(tv.locator('#int-site-label + select')).to_have_value('fast')
        expect(tv.locator('.int-list')).to_have_count(0)
        toggle('slow', True)
        assert not errors, errors
        print('PASS', 'zh / 390px / storage' if mobile else 'en / 1280px / BroadcastChannel',
              'warm short-drama list and search during held refetch, remaining source, last source, Back,',
              'diagnostic and paired TVBox results, weights and re-enable', flush=True)
    finally:
        feed.release_refetch.set()
        context.close()


if __name__ == '__main__':
    opts = arguments(__doc__, browser=True)
    with setup(opts.binary) as (app, feed), sync_playwright() as play:
        app.login().close()
        feed.RequestHandlerClass = Dramas
        feed.refetch_started, feed.release_refetch = Event(), Event()
        feed.release_refetch.set()
        token = secrets.token_urlsafe(32)
        config = feed.config()
        config['api_site'] = {k: {**config['api_site'][k], 'type': 'shortdrama', 'weight': weight}
                              for k, weight in [('fast', 70), ('slow', 35)]}
        config['ShortDramaConfig'] = {'enabled': True}
        config['tvbox'] = {'enabled': True, 'device_token': token, 'public_url': app.client.origin,
                           'enabledApis': ['fast', 'slow']}
        app.client.json(CONFIG, method='PUT', data=config)
        browser = play.chromium.launch(executable_path=opts.chromium)
        try:
            for mobile in (False, True):
                verify(browser, app, feed, token, mobile)
        finally:
            browser.close()
