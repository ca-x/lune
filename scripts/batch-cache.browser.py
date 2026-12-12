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
        app.client.json('/api/plugins', method='PUT', data={'id': 'server-video-download', 'enabled': True})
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
            page.get_by_text('已提交，关闭页面后仍会继续。', exact=True).wait_for(timeout=90_000)
            page.get_by_role('link', name='管理缓存', exact=True).click()
            rows = page.frame_locator('#video-cache iframe').locator('.download-task-list > li')
            for episode in (1, 2, 3):
                row = rows.filter(has_text=title).filter(has_text=f'第 {episode} 集')
                row.wait_for()
                check(any(status in row.inner_text() for status in ('正在缓存', '排队中', '已缓存')),
                      f'episode {episode} was not queued or cached: {row.inner_text()}')
            print('PASS  Batch cache queue with real episodes', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        run(args, driver)
