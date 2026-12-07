#!/usr/bin/env python3
"""Batch episode cache smoke with a real subscription."""

import json
import sys
from pathlib import Path
from urllib.parse import quote, urlsplit

sys.dont_write_bytecode = True
from smoke import arguments, check, setup

spec = __import__('importlib.util', fromlist=['util']).spec_from_file_location(
    'sub', Path(__file__).with_name('subscription-player-smoke.py'))
sub = __import__('importlib.util', fromlist=['util']).module_from_spec(spec)
spec.loader.exec_module(sub)

SUBSCRIPTION = "https://moontvsub.120322.xyz/sub/sub_best"


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        sub.SUBSCRIPTION = SUBSCRIPTION
        app.login().close()
        key, site = sub.pick_source(app, 'ffzy5.tv')
        film_id, title, episodes = sub.find_episode(app, key, '庆余年')
        check(len(episodes) >= 3, 'title has fewer than 3 episodes')
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            context = browser.new_context(base_url=app.client.origin, locale='zh-CN',
                                          viewport={'width': 1280, 'height': 900},
                                          accept_downloads=True)
            page = context.new_page()
            page.set_default_timeout(20_000)
            page.goto('/login')
            page.get_by_label('用户名', exact=True).fill(app.owner)
            page.get_by_label('密码', exact=True).fill(app.secret)
            page.get_by_role('button', name='登录', exact=True).click()
            page.get_by_role('heading', name='片库', exact=True).wait_for()
            page.goto(f'/play?source={key}&id={film_id}&title={quote(title)}')
            page.get_by_role('heading', name=title, exact=True).wait_for()
            page.get_by_role('button', name='视频下载', exact=True).click()
            grid = page.locator('.pt-episode-grid')
            grid.wait_for()
            check(grid.locator('button').count() >= 24, 'episode grid missing')
            # Clear the default selection, then choose episodes 1, 2 and 3.
            page.get_by_role('button', name='清空选择', exact=True).click()
            for n in (1, 2, 3):
                grid.get_by_role('button', name=f'第 {n} 集', exact=True).click()
                page.wait_for_timeout(200)
                print('INFO  after', n, grid.locator('button').evaluate_all('els => els.slice(0,3).map(e => [e.dataset.state, e.getAttribute("aria-pressed")])'), flush=True)
            selected = page.get_by_text('已选 3 集').count() or page.get_by_text('3 selected').count()
            print('INFO  selected', selected, flush=True)
            page.get_by_role('button', name='缓存所选', exact=True).click()
            page.wait_for_timeout(600)
            check(page.get_by_role('button', name='缓存所选', exact=True).is_disabled(),
                  'cache button should be disabled while a batch is active')
            page.wait_for_timeout(3000)
            page.get_by_role('link', name='查看下载列表', exact=True).click()
            page.wait_for_timeout(800)
            rows = page.locator('.download-task-list > li').count()
            text = page.locator('.download-task-list').inner_text() if rows else ''
            print('INFO  download rows', rows, text[:400], flush=True)
            check(rows >= 3, f'expected at least 3 batch tasks, got {rows}: {text[:300]}')
            print('INFO  task names', page.locator('.download-task-name strong').all_inner_texts(), flush=True)
            names = ' '.join(page.locator('.download-task-name strong').all_inner_texts())
            check(all(f' - {n}.' in names for n in (1, 2, 3)), f'episode numbers missing: {names}')
            print('PASS  Batch cache queue with real episodes', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        run(args, driver)
