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
            region = rows.filter(has=page.get_by_text('中国大陆', exact=True)).first
            region.get_by_role('button', name='中国大陆', exact=True).click()
            page.wait_for_timeout(600)
            check(page.evaluate("new URLSearchParams(location.search).get('chart')") == '中国大陆', 'region tag not applied')
            check(page.evaluate("new URLSearchParams(location.search).get('tagKind')") == 'region', 'tag kind missing')
            rows = page.locator('.discovery-filter-row')
            rows.filter(has=page.get_by_text('科幻', exact=True)).first.get_by_role('button', name='科幻', exact=True).click()
            page.wait_for_timeout(600)
            check(page.evaluate("new URLSearchParams(location.search).get('chart')") == '科幻', 'genre tag not applied')
            check(page.evaluate("new URLSearchParams(location.search).get('tagKind')") == 'genre', 'genre tag kind missing')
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
