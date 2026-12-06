#!/usr/bin/env python3
"""Check Douban tag filters on the discovery page."""

import re
import sys
from pathlib import Path

sys.dont_write_bytecode = True
from smoke import CONFIG, arguments, check, setup

spec = __import__('importlib.util', fromlist=['util']).spec_from_file_location(
    'browser_smoke', Path(__file__).with_name('browser-smoke.py'))
smoke = __import__('importlib.util', fromlist=['util']).module_from_spec(spec)
spec.loader.exec_module(smoke)


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        app.login().close()
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            page = browser.new_page(base_url=app.client.origin, locale='zh-CN', viewport={'width': 1280, 'height': 900})
            page.set_default_timeout(15_000)
            page.goto('/login')
            page.get_by_label('用户名', exact=True).fill(app.owner)
            page.get_by_label('密码', exact=True).fill(app.secret)
            page.get_by_role('button', name='登录', exact=True).click()
            page.get_by_role('heading', name='片库', exact=True).wait_for()
            page.goto('/discover?provider=douban&kind=movie&view=tags')
            page.get_by_role('heading', name='电影', exact=True).wait_for()
            rows = page.locator('.discovery-filter-row')
            labels = rows.locator(':scope > span').all_inner_texts()
            print('INFO  filter rows', labels, flush=True)
            assert '地区' in labels and '年代' in labels and '类型' in labels, labels
            from urllib.parse import quote

            def check_url(params, label):
                url = '/discover?provider=douban&kind=movie&view=tags&' + '&'.join(
                    f'{key}={quote(value)}' for key, value in params.items())
                page.goto(url)
                page.wait_for_timeout(1400)
                count = page.locator('.discovery-card').count()
                print(f'INFO  {label} cards={count}', flush=True)
                check(count > 0, f'{label} returned nothing')

            for label, params in [
                ('region=中国大陆', {'region': '中国大陆'}),
                ('region=日本', {'region': '日本'}),
                ('year=2024', {'year': '2024'}),
                ('year=2010年代', {'year': '2010年代'}),
                ('genre=喜剧', {'tagGenre': '喜剧'}),
                ('genre=恐怖', {'tagGenre': '恐怖'}),
                ('中国大陆+2024', {'region': '中国大陆', 'year': '2024'}),
                ('中国大陆+喜剧', {'region': '中国大陆', 'tagGenre': '喜剧'}),
                ('2024+喜剧', {'year': '2024', 'tagGenre': '喜剧'}),
                ('日本+恐怖', {'region': '日本', 'tagGenre': '恐怖'}),
                ('中国大陆+2024+喜剧', {'region': '中国大陆', 'year': '2024', 'tagGenre': '喜剧'}),
                ('日本+2010年代+科幻', {'region': '日本', 'year': '2010年代', 'tagGenre': '科幻'}),
                ('中国大陆+2024+恐怖', {'region': '中国大陆', 'year': '2024', 'tagGenre': '恐怖'}),
            ]:
                check_url(params, label)

            # One real click to verify the UI writes combined filters to the URL.
            page.goto('/discover?provider=douban&kind=movie&view=tags')
            page.locator('.discovery-card').first.wait_for()
            row = page.locator('.discovery-filter-row').filter(has=page.get_by_text('地区', exact=True)).first
            row.get_by_role('button', name='中国大陆', exact=True).click()
            page.wait_for_timeout(800)
            row = page.locator('.discovery-filter-row').filter(has=page.get_by_text('年代', exact=True)).first
            row.get_by_role('button', name='2024', exact=True).click()
            page.wait_for_timeout(800)
            params = page.evaluate("Object.fromEntries(new URLSearchParams(location.search))")
            print('INFO  clicked URL', params, flush=True)
            check(params.get('region') == '中国大陆' and params.get('year') == '2024', 'click did not keep both filters')

            # Default click opens the catalogue details; with the site option
            # enabled the same card opens library search.
            page.goto('/discover?provider=douban&kind=movie&view=tags')
            page.locator('.discovery-card').first.wait_for()
            card = page.locator('.discovery-card').first
            print('INFO  card href default', card.get_attribute('href') or card.evaluate('el => el.tagName'), flush=True)
            config = app.client.json(CONFIG)
            config['SiteConfig']['DiscoveryDirectSearch'] = True
            app.client.json(CONFIG, method='PUT', data=config)
            page.reload()
            page.locator('.discovery-card').first.wait_for()
            href = page.locator('.discovery-card').first.get_attribute('href')
            print('INFO  card href direct', href, flush=True)
            check(href and href.startswith('/search?q='), f'direct search link missing: {href}')
            config['SiteConfig']['DiscoveryDirectSearch'] = False
            app.client.json(CONFIG, method='PUT', data=config)
            print('PASS  Douban tag filter rows and direct search option', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        run(args, driver)
