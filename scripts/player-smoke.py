#!/usr/bin/env python3
"""Player keyboard shortcuts and settings panel in a real browser.

    python scripts/player-smoke.py target/debug/lune --chromium /path/to/chrome

Runs the desktop playback checks from browser-smoke.py only, then saves
screenshots of the settings panel to --shots.
"""

import importlib.util
import os
import re
import sys
from pathlib import Path
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
from smoke import CONFIG, TITLE, arguments, check, setup

spec = importlib.util.spec_from_file_location('browser_smoke', Path(__file__).with_name('browser-smoke.py'))
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)
helpers = smoke


def player(page, app, upstream, shots):
    from playwright.sync_api import expect

    page.goto('/login')
    page.get_by_label('用户名', exact=True).wait_for()
    page.get_by_role('button', name='切换至英文', exact=True).click()
    page.get_by_label('Username', exact=True).wait_for()
    smoke.login(page, app, english=True)
    config = app.client.json(CONFIG)
    config.update(upstream.config())
    check(page.request.put(CONFIG, data=config).ok, 'fixture configuration upload failed')
    page.goto('/')
    page.get_by_role('heading', name='Library', exact=True).wait_for()
    page.locator('a.film-card').filter(has=page.get_by_text(TITLE, exact=True)).first.click()
    page.get_by_role('heading', name=TITLE, exact=True).wait_for()
    video = page.locator('video')
    video.wait_for()
    page.wait_for_function("document.querySelector('video')?.currentSrc", timeout=15_000)
    smoke.play(page, 'Desktop MP4')
    smoke.keyboard(page)
    page.locator('.art-video-player').hover()
    check(page.get_by_role('button', name='Danmu', exact=True).count() == 0, 'danmu entry visible while disabled')
    check(page.locator('.art-lune-buttons .pt-pin').is_visible(), 'pin control is missing')
    settings = page.get_by_role('button', name='Playback and buffering', exact=True)
    settings.press('Enter')
    page.locator('.player-tools .pt-group').first.wait_for()
    print('DEBUG rects', page.evaluate("""() => {
        const rect = el => { const r = el.getBoundingClientRect(); return {x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height)}; };
        return {
            viewport: [window.innerWidth, window.innerHeight],
            video: rect(document.querySelector('.art-video-player')),
            host: rect(document.querySelector('.art-lune-panel-host')),
            panel: rect(document.querySelector('.art-lune-panel')),
            panelScroll: [document.querySelector('.art-lune-panel').clientHeight, document.querySelector('.art-lune-panel').scrollHeight],
        };
    }"""), flush=True)
    if shots:
        Path(shots).mkdir(parents=True, exist_ok=True)
        page.locator('.player-tools').screenshot(path=str(Path(shots) / 'playback.png'))
        page.get_by_role('button', name='Intro & outro', exact=True).click()
        page.wait_for_timeout(200)
        page.locator('.player-tools').screenshot(path=str(Path(shots) / 'skip.png'))
        page.get_by_role('button', name='Video downloads', exact=True).click()
        page.wait_for_timeout(200)
        page.locator('.player-tools').screenshot(path=str(Path(shots) / 'offline.png'))
    page.keyboard.press('Escape')


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        app.stop()
        app.env.update(HTTPS_PROXY=upstream.origin, HTTP_PROXY=upstream.origin, NO_PROXY='127.0.0.1,localhost')
        app.start()
        app.login().close()
        config = app.client.json(CONFIG)
        config['DoubanConfig'] = {'enabled': False}
        app.client.json(CONFIG, method='PUT', data=config)
        smoke.generate_media(upstream.media_dir)
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            context = browser.new_context(base_url=app.client.origin, locale='zh-CN', color_scheme='dark',
                                          viewport={'width': 1920, 'height': 1080})
            errors = []
            allowed = {urlsplit(app.client.origin).netloc, urlsplit(upstream.origin).netloc}

            def local_only(route):
                if urlsplit(route.request.url).netloc in allowed:
                    route.continue_()
                else:
                    errors.append('unexpected external request: ' + urlsplit(route.request.url).netloc)
                    route.abort()

            context.route(re.compile(r'^https?://'), local_only)
            page = context.new_page()
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.set_default_timeout(10_000)
            player(page, app, upstream, args.shots)
            check(not errors, f'player: {errors}')
            print('PASS  Player shortcuts and settings panel', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    if not hasattr(args, 'shots'):
        args.shots = os.environ.get('PLAYER_SHOTS')
    try:
        from playwright.sync_api import sync_playwright
    except ModuleNotFoundError:
        sys.exit('Player smoke requires Python Playwright.')
    with sync_playwright() as driver:
        run(args, driver)
