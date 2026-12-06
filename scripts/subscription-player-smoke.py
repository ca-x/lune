#!/usr/bin/env python3
"""Player shortcuts and paused buffering against a real CMS subscription.

    python scripts/subscription-player-smoke.py target/debug/lune --chromium /path/to/chrome \\
        --subscription https://example.org/sub/feed [--title 流浪地球]

Decodes the subscription through Lune's own admin endpoint, keeps the first
enabled CMS source, searches a title, and plays the first result.
"""

import json
import re
import sys
import time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.dont_write_bytecode = True
from smoke import CONFIG, check, setup



def pick_source(app, key):
    with app.client.open('/api/admin/config_subscription/fetch', method='POST',
                         data={'url': SUBSCRIPTION}) as response:
        media = json.loads(json.load(response)['configContent'])
    sites = media.get('api_site') or {}
    if isinstance(sites, list):
        sites = {item.get('key'): item for item in sites}
    check(key in sites, f'{key} is not in the subscription')
    site = sites[key]
    config = app.client.json(CONFIG)
    config['api_site'] = {key: site}
    config['DoubanConfig'] = {'enabled': False}
    with app.client.open(CONFIG, method='POST', data={'configFile': json.dumps(config)}) as response:
        check(200 <= response.status < 300, f'config save failed: {response.status}')
    return key, site


def find_episode(app, key, title):
    from urllib.parse import quote
    data = app.client.json(f'/api/search?q={quote(title)}&source={key}')
    rows = [row for row in data.get('results', []) if row.get('episodes')]
    check(rows, f'{title} not found on {key}')
    row = rows[0]
    return row['id'], row.get('title') or title, row['episodes']


def buffered_ahead(video):
    return video.evaluate('''v => {
        const end = v.buffered.length ? v.buffered.end(v.buffered.length - 1) : 0;
        return end - v.currentTime;
    }''')


def run(args, playwright):
    global SUBSCRIPTION
    SUBSCRIPTION = args.subscription
    with setup(args.binary) as (app, upstream):
        app.login().close()
        key, site = pick_source(app, args.source)
        print(f'INFO  source {key} ({site.get("name")}) {site.get("api")}', flush=True)
        film_id, title, episodes = find_episode(app, key, args.title or '庆余年')
        print(f'INFO  {title} · {len(episodes)} episodes', flush=True)
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            context = browser.new_context(base_url=app.client.origin, locale='zh-CN', color_scheme='dark',
                                          viewport={'width': 1280, 'height': 800})
            errors = []
            page = context.new_page()
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.set_default_timeout(20_000)
            page.goto('/login')
            page.get_by_label('用户名', exact=True).fill(app.owner)
            page.get_by_label('密码', exact=True).fill(app.secret)
            page.get_by_role('button', name='登录', exact=True).click()
            page.get_by_role('heading', name='片库', exact=True).wait_for()
            page.goto(f'/play?source={key}&id={film_id}&title={title}')
            page.get_by_role('heading', name=title, exact=True).wait_for()
            video = page.locator('video')
            video.wait_for()
            page.wait_for_function("document.querySelector('video')?.currentSrc", timeout=30_000)
            print('INFO  url', video.evaluate('v => v.currentSrc')[:120], flush=True)
            # Autoplay policy in headless Chromium allows muted playback; unmute
            # after the first frame so the test matches a real session.
            page.wait_for_function(
                "!document.querySelector('video').paused || document.querySelector('video').readyState >= 3",
                timeout=30_000)
            if video.evaluate('v => v.paused'):
                video.focus()
                page.keyboard.press('Space')
            page.wait_for_function("!document.querySelector('video').paused", timeout=15_000)
            duration = video.evaluate('v => v.duration')
            print(f'INFO  duration {duration:.0f}s', flush=True)
            check(duration > 600, f'expected a long title, got {duration:.0f}s')

            # Paused playback keeps reading ahead.
            page.keyboard.press('Space')
            page.wait_for_function("document.querySelector('video').paused", timeout=5_000)
            samples = []
            for _ in range(5):
                samples.append(buffered_ahead(video))
                time.sleep(4)
            print('INFO  buffered ahead while paused ' + ' → '.join(f'{v:.0f}s' for v in samples), flush=True)
            check(samples[-1] > samples[0] + 10, f'buffer did not grow while paused: {samples}')
            page.keyboard.press('Space')
            page.wait_for_function("!document.querySelector('video').paused", timeout=15_000)
            page.wait_for_function("document.querySelector('video').readyState >= 3", timeout=15_000)

            # Shortcuts on a real stream.
            video.evaluate('v => { v.currentTime = 60; }')
            page.wait_for_timeout(300)
            page.keyboard.press('ArrowRight')
            page.wait_for_timeout(500)
            check(abs(video.evaluate('v => v.currentTime') - 70) < 3, 'ArrowRight did not seek 10s')
            page.keyboard.press('Shift+ArrowLeft')
            page.wait_for_timeout(500)
            check(video.evaluate('v => v.currentTime') < 25, 'Shift+ArrowLeft did not seek 50s')
            page.keyboard.press('End')
            page.wait_for_timeout(800)
            check(video.evaluate('v => v.currentTime') > duration - 5, 'End did not jump to the end')
            page.keyboard.press('Home')
            page.wait_for_timeout(800)
            check(video.evaluate('v => v.currentTime') < 5, 'Home did not jump to the start')
            if not video.evaluate('v => v.paused'):
                page.keyboard.press('k')
                page.wait_for_function("document.querySelector('video').paused", timeout=15_000)
            page.keyboard.press('k')
            page.wait_for_function("!document.querySelector('video').paused", timeout=15_000)
            page.keyboard.press('k')
            page.wait_for_function("document.querySelector('video').paused", timeout=15_000)

            # Settings panel groups.
            page.get_by_role('button', name='播放器设置', exact=True).press('Enter')
            page.locator('.player-tools .pt-group').first.wait_for()
            names = page.locator('.player-tools .pt-group-title').all_inner_texts()
            check(names[:4] == ['常规', '快进与后退', '画面与声音', '网络与缓冲'], f'groups {names}')
            if args.shots:
                Path(args.shots).mkdir(parents=True, exist_ok=True)
                page.locator('.player-tools').screenshot(path=str(Path(args.shots) / 'playback-top.png'))
                page.locator('.player-tools').evaluate('el => { el.scrollTop = el.scrollHeight; }')
                page.wait_for_timeout(150)
                page.locator('.player-tools').screenshot(path=str(Path(args.shots) / 'playback-bottom.png'))
            page.keyboard.press('Escape')
            check(not errors, f'page errors: {errors}')
            print('PASS  Subscription playback shortcuts, paused buffering and settings groups', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--chromium', type=Path, required=True)
    parser.add_argument('--subscription', required=True)
    parser.add_argument('--title')
    parser.add_argument('--source', default='ffzy5.tv')
    parser.add_argument('--shots')
    args = parser.parse_args()
    args.binary = args.binary.resolve()
    from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        run(args, driver)
