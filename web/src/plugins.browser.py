"""Check plugin switches, cache revocation and account isolation in the embedded React app.

python web/src/plugins.browser.py target/debug/lune --chromium /path/to/chromium --evidence /tmp/plugins
"""
import argparse
import re
import secrets
import sys
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
from smoke import CONFIG, Client, setup


def cookies(client):
    return [{'name': c.name, 'value': c.value, 'url': client.origin} for c in client.cookies]


def control(page, name):
    return page.locator('input[name="' + name + '"]')


def tap(page, name, expected):
    target = control(page, name)
    target.focus()
    target.press('Space')
    expect(target).to_be_checked(checked=expected)
    expect(target).to_be_focused()


def check_layout(page):
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    for row in page.locator('.plugin-toggle').all():
        box = row.bounding_box()
        assert box and box['height'] >= 48 and box['x'] + box['width'] <= page.viewport_size['width']


def run(binary, browser, evidence):
    with setup(binary.resolve()) as (app, upstream):
        app.login().close()
        owner = app.client
        config = upstream.config()
        config['emby'] = {'sources': [{'id': 'fast', 'name': 'Observatory', 'url': upstream.origin + '/emby',
                                      'user_id': 'viewer', 'api_key': secrets.token_urlsafe(12)}]}
        owner.json(CONFIG, method='PUT', data=config)
        member = Client(owner.origin)
        secret = secrets.token_urlsafe(18)
        member.json('/api/register', method='POST', data={'username': 'other_viewer', 'password': secret, 'confirmPassword': secret})
        origin = owner.origin
        ctx = browser.new_context(locale='en-US', viewport={'width': 1280, 'height': 950}, reduced_motion='reduce', service_workers='block')
        ctx.add_cookies(cookies(owner))
        def visit(path):
            page = ctx.new_page()
            page.goto(origin + path, wait_until='domcontentloaded')
            return page
        plugins = visit('/plugins')
        expect(plugins.get_by_role('switch', name='Smart source selection')).to_be_checked()
        assert plugins.get_by_role('switch', name='Observatory', exact=True).count() == 2
        for key, kind in [('cms:fast', 'CMS'), ('emby:fast', 'Emby')]:
            expect(control(plugins, key)).to_have_accessible_description(kind)
        check_layout(plugins)
        search = visit('/search?q=Zenith')
        title = search.locator('a.film-card').filter(has_text='Zenith')
        expect(title).to_be_visible()
        live = visit('/live?source=local&channel=local-0')
        expect(live.get_by_role('heading', name='Lune One')).to_be_visible()
        peer = visit('/plugins')
        tap(plugins, 'cms:fast', False)
        expect(control(peer, 'cms:fast')).not_to_be_checked()
        expect(title).to_have_count(0)
        assert search.locator('option[value="fast"]').count() == 0
        tap(plugins, 'iptv:local', False)
        expect(live.get_by_role('heading', name='All live TV sources are off')).to_be_visible()
        expect(live.locator('video')).to_have_count(0)
        tap(plugins, 'cms:fast', True)
        expect(title).to_be_visible()
        tap(plugins, 'iptv:local', True)
        expect(live.get_by_role('heading', name='Lune One')).to_be_visible()
        print('PASS  Keyboard and focus, disambiguated CMS/Emby labels, cross-tab live/search cache removal and restoration', flush=True)

        held = []
        def hold_write(route):
            if route.request.method == 'PUT': held.append(route)
            else: route.continue_()
        plugins.route('**/api/plugins?*', hold_write)
        smart = control(plugins, 'smart-source')
        smart.focus()
        smart.press('Space')
        expect(plugins.get_by_text('Saving…', exact=True)).to_be_visible()
        expect(smart).to_be_checked()
        smart.press('Space')
        assert len(held) == 1
        held.pop().fulfill(status=503, json={'error': 'Service unavailable'})
        expect(plugins.get_by_role('alert')).to_be_visible()
        expect(smart).to_be_checked()
        plugins.unroute('**/api/plugins?*', hold_write)
        tap(plugins, 'smart-source', False)
        expect(plugins.get_by_role('alert')).to_have_count(0)
        if evidence:
            evidence.mkdir(parents=True, exist_ok=True)
            plugins.evaluate('window.scrollTo(0, 0)')
            plugins.screenshot(path=evidence / 'desktop-en.png', full_page=True)
        print('PASS  Pending and failed writes retain the confirmed switch, preserve focus and accept retries', flush=True)

        peer.goto(origin + '/plugins')
        expect(control(peer, 'smart-source')).not_to_be_checked()
        peer.set_viewport_size({'width': 320, 'height': 720})
        peer.evaluate("localStorage.setItem('lune.language','zh'); localStorage.setItem('lune.theme','dark')")
        peer.reload()
        expect(peer.get_by_role('switch', name='智能选源')).not_to_be_checked()
        check_layout(peer)
        assert peer.locator('.plugin-switch i').first.evaluate("e => getComputedStyle(e).transitionDuration") == '0s'
        if evidence:
            peer.screenshot(path=evidence / 'mobile-zh.png')
            peer.evaluate('window.scrollTo(0, document.body.scrollHeight)')
            peer.screenshot(path=evidence / 'mobile-zh-settings.png')
        print('PASS  320px Chinese, reduced motion, saved state after reload', flush=True)

        # The cookie can change between rendering A’s switches and saving from its old tab.
        ctx.add_cookies(cookies(member))
        user_path = re.compile(r'/api/plugins\?expectedUser=other_viewer')
        with plugins.expect_response(lambda r: bool(user_path.search(r.url)) and r.ok), plugins.expect_response(lambda r: urlsplit(r.url).path == '/api/plugins' and r.status == 409):
            control(plugins, 'cms:fast').press('Space')
        expect(control(plugins, 'cms:fast')).to_be_checked()
        current = lambda client: {p['id']: p['enabled'] for p in client.json('/api/plugins')['plugins']}
        assert not current(owner)['smart-source'] and current(member)['smart-source']
        assert current(owner)['cms:fast'] and current(member)['cms:fast']
        print('PASS  A stale tab cannot write a different viewer’s preferences; account and switch data reload together', flush=True)
        ctx.close()
        fallback = browser.new_context(locale='en-US', service_workers='block')
        fallback.add_init_script('window.BroadcastChannel = undefined')
        fallback.add_cookies(cookies(member))
        page = fallback.new_page()
        def unavailable(route): route.fulfill(status=503, json={'error':'Service unavailable'})
        page.route('**/api/plugins?*', unavailable)
        page.goto(origin + '/plugins')
        expect(page.get_by_role('button', name='Retry')).to_be_visible()
        expect(page.get_by_role('switch')).to_have_count(0)
        page.unroute('**/api/plugins?*', unavailable)
        page.get_by_role('button', name='Retry').click()
        expect(control(page, 'smart-source')).to_be_checked()
        other = fallback.new_page()
        other.goto(origin + '/plugins')
        expect(control(other, 'smart-source')).to_be_checked()
        tap(page, 'smart-source', False)
        expect(control(other, 'smart-source')).not_to_be_checked()
        assert other.evaluate("localStorage.getItem('lune.plugins.changed')") is None
        print('PASS  List failure, network retry and cross-tab storage-event fallback with no stored choices', flush=True)
        fallback.close()


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('binary', type=Path)
    args.add_argument('--chromium')
    args.add_argument('--evidence', type=Path)
    opts = args.parse_args()
    with sync_playwright() as play:
        browser = play.chromium.launch(executable_path=opts.chromium)
        try: run(opts.binary, browser, opts.evidence)
        finally: browser.close()
