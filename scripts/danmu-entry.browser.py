#!/usr/bin/env python3
"""Check the danmu entry visibility follows the site setting."""

import sys
from pathlib import Path
sys.dont_write_bytecode = True
from smoke import CONFIG, arguments, check, setup


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        app.login().close()
        config = app.client.json(CONFIG)
        config.update(upstream.config())
        app.client.json(CONFIG, method='PUT', data=config)
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            page = browser.new_page(base_url=app.client.origin, locale='zh-CN')
            page.goto('/login')
            page.get_by_label('用户名', exact=True).fill(app.owner)
            page.get_by_label('密码', exact=True).fill(app.secret)
            page.get_by_role('button', name='登录', exact=True).click()
            page.get_by_role('heading', name='片库', exact=True).wait_for()
            page.goto('/')
            page.locator('.film-card').first.click()
            page.locator('video').wait_for()
            page.wait_for_timeout(1200)
            danmu = page.get_by_role('button', name='弹幕', exact=True)
            pin = page.get_by_role('button', name='始终显示控制栏', exact=True)
            check(pin.is_visible(), 'pin control should be visible')
            check(danmu.count() == 0 or not danmu.first.is_visible(), 'danmu visible while disabled')
            print('PASS  Pin visible and danmu hidden when disabled', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        run(args, driver)
