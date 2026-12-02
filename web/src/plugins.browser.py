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
        expect(plugins.get_by_role('switch', name='Observatory', exact=True)).to_have_count(0)
        sources = visit('/admin?section=sources')
        live_sources = visit('/admin?section=live')
        expect(sources.get_by_role('heading', name='Site playback source setup')).to_have_count(0)
        expect(sources.get_by_role('switch', name='Observatory', exact=True)).to_have_count(2)
        for key, kind in [('cms:fast', 'CMS'), ('emby:fast', 'Emby')]:
            expect(control(sources, key)).to_have_accessible_description(kind)
        check_layout(plugins)
        check_layout(sources)
        search = visit('/search?q=Zenith')
        title = search.locator('a.film-card').filter(has_text='Zenith')
        expect(title).to_be_visible()
        live = visit('/live?source=local&channel=local-0')
        expect(live.get_by_role('heading', name='Lune One')).to_be_visible()
        peer = visit('/admin?section=sources')
        tap(sources, 'cms:fast', False)
        expect(control(peer, 'cms:fast')).not_to_be_checked()
        expect(title).to_have_count(0)
        assert search.locator('option[value="fast"]').count() == 0
        tap(live_sources, 'iptv:local', False)
        expect(live.get_by_role('heading', name='All live TV sources are off')).to_be_visible()
        expect(live.locator('video')).to_have_count(0)
        tap(sources, 'cms:fast', True)
        expect(title).to_be_visible()
        tap(live_sources, 'iptv:local', True)
        expect(live.get_by_role('heading', name='Lune One')).to_be_visible()
        print('PASS  Keyboard and focus, disambiguated CMS/Emby labels, cross-tab live/search cache removal and restoration', flush=True)

        tablist = sources.get_by_role('tablist', name='Playback source sections')
        add_sources = tablist.get_by_role('tab', name='Add sources')
        tablist.get_by_role('tab', name='List', exact=True).press('ArrowRight')
        expect(add_sources).to_have_attribute('aria-selected', 'true')
        expect(sources.get_by_role('heading', name='Site playback source setup')).to_be_visible()
        expect(sources.get_by_role('switch', name='Observatory', exact=True)).to_have_count(0)
        add_sources.press('ArrowLeft')
        checks = sources.get_by_text('Check playback sources', exact=True)
        checks.press('Enter')
        expect(sources.get_by_role('heading', name='Test a video source')).to_be_visible()
        checks.press('Enter')
        enable = sources.get_by_role('button', name='Enable selected', exact=True)
        disable = sources.get_by_role('button', name='Disable selected', exact=True)
        expect(disable).to_be_disabled()
        sources.get_by_role('checkbox', name='Select Observatory CMS', exact=True).press('Space')
        sources.get_by_role('checkbox', name='Select Observatory Emby', exact=True).check()
        expect(sources.get_by_text('2 selected', exact=True)).to_be_visible()
        disable.click()
        expect(sources.get_by_text('Saved 2 changes.')).to_be_visible()
        expect(control(sources, 'cms:fast')).not_to_be_checked()
        expect(control(peer, 'emby:fast')).not_to_be_checked()
        expect(control(live_sources, 'iptv:local')).to_be_checked()
        enable.click()
        expect(control(peer, 'cms:fast')).to_be_checked()
        expect(control(peer, 'emby:fast')).to_be_checked()

        writes = []
        def fail_second(route):
            if route.request.method != 'PUT':
                return route.continue_()
            writes.append(route.request.post_data_json['id'])
            if len(writes) == 2:
                return route.fulfill(status=503, json={'error': 'Service unavailable'})
            route.continue_()
        sources.route('**/api/plugins?*', fail_second)
        sources.get_by_role('button', name='Select all', exact=True).click()
        disable.click()
        expect(sources.get_by_text(re.compile('Saved 1. Could not confirm the change'))).to_be_visible()
        assert len(writes) == 2 and current(owner)[writes[1]]
        assert not current(owner)[writes[0]]
        sources.unroute('**/api/plugins?*', fail_second)
        enable.click()
        expect(sources.get_by_text('Saved 1 change.', exact=True)).to_be_visible()
        sources.get_by_role('button', name='Clear selection', exact=True).click()
        expect(disable).to_be_disabled()
        print('PASS  Diagnostics keyboard navigation, batch selection, successful writes, partial failure and manual recovery', flush=True)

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
            sources.screenshot(path=evidence / 'sources-desktop-en.png', full_page=True)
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
        peer.goto(origin + '/admin?section=sources')
        expect(peer.get_by_role('heading', name='当前账号的播放源')).to_be_visible()
        check_layout(peer)
        if evidence:
            peer.screenshot(path=evidence / 'sources-mobile-zh.png', full_page=True)
        print('PASS  320px Chinese, reduced motion, saved state after reload', flush=True)

        # The cookie can change between rendering A’s switches and saving from its old tab.
        ctx.add_cookies(cookies(member))
        user_path = re.compile(r'/api/plugins\?expectedUser=other_viewer')
        with plugins.expect_response(lambda r: bool(user_path.search(r.url)) and r.ok), plugins.expect_response(lambda r: urlsplit(r.url).path == '/api/plugins' and r.status == 409):
            control(plugins, 'smart-source').press('Space')
        expect(control(plugins, 'smart-source')).to_be_checked()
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
        page.get_by_role('button', name='Account menu').click()
        page.get_by_role('link', name='Playback sources', exact=True).click()
        expect(page.get_by_role('heading', name='Playback sources', exact=True)).to_be_visible()
        expect(page.get_by_role('heading', name='Site playback source setup')).to_have_count(0)
        tap(page, 'cms:fast', False)
        assert current(owner)['cms:fast'] and not current(member)['cms:fast']
        print('PASS  List failure, network retry and cross-tab storage-event fallback with no stored choices', flush=True)
        fallback.close()


def current(client):
    return {p['id']: p['enabled'] for p in client.json('/api/plugins')['plugins']}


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
