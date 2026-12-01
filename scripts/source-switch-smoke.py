#!/usr/bin/env python3
"""Verify episode matching and navigation on two real CMS sources with different lineups."""
import json
import subprocess
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright
from smoke import CONFIG, FixtureHandler, arguments, check, setup


class Series(FixtureHandler):
    def cms(self, source, _query):
        labels = ['Episode 1', 'Episode 2'] if source == 'fast' else self.server.alternatives
        url = self.server.origin + '/media/film.mp4'
        row = {'vod_id': 91, 'vod_name': 'Lunar Orbit', 'vod_year': '2026',
               'vod_play_url': '#'.join(label + '$' + url for label in labels)}
        self.reply(json.dumps({'list': [row], 'page': 1, 'pagecount': 1}).encode(), 'application/json')


def verify(browser, binary, lang, matched):
    with setup(binary) as (app, upstream):
        upstream.RequestHandlerClass = Series
        upstream.alternatives = ['第02集', '第01集'] if matched else ['Part A', 'Part B']
        subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-nostdin', '-y', '-f', 'lavfi',
                        '-i', 'color=c=black:s=96x64:r=8', '-t', '12', '-c:v', 'libx264', '-threads', '1',
                        '-pix_fmt', 'yuv420p', '-movflags', '+faststart', str(upstream.media_dir / 'film.mp4')], check=True)
        app.login().close()
        cfg = upstream.config()
        cfg['api_site'].pop('broken')
        app.client.json(CONFIG, method='PUT', data=cfg)
        context = browser.new_context(locale=lang, base_url=app.client.origin, reduced_motion='reduce',
                                      viewport={'width': 1280 if matched else 320, 'height': 820})
        context.add_cookies([{'name': c.name, 'value': c.value, 'url': app.client.origin} for c in app.client.cookies])
        try:
            page = context.new_page()
            page.goto('/play?source=fast&id=91&episode=2&t=5')
            video = page.locator('video')
            page.wait_for_function('document.querySelector("video")?.currentTime >= 4.9')
            video.evaluate('v => v.pause()')
            zh = lang.startswith('zh')
            trigger = page.get_by_role('button', name='切换片源' if zh else 'Switch source', exact=True)
            trigger.click()
            dialog = page.get_by_role('dialog')
            candidate = dialog.get_by_role('button', name='Archive', exact=False)
            expect(candidate).to_be_visible()
            expect(dialog.get_by_text('当前片源' if zh else 'Current source')).to_be_visible()
            check(page.evaluate('document.documentElement.scrollWidth <= innerWidth'), 'source sheet overflow')
            page.keyboard.press('Escape')
            expect(trigger).to_be_focused()
            trigger.click()
            candidate.click()
            if not matched:
                expect(dialog.get_by_role('button', name='Part A')).to_be_visible()
                check('source=fast' in page.url and video.evaluate('v => v.currentTime >= 4.9'), 'source changed before episode choice')
                dialog.get_by_role('button', name='Part B').click()
            page.wait_for_url('**source=slow**')
            page.wait_for_function('document.querySelector("video")?.readyState >= 2')
            query = parse_qs(urlsplit(page.url).query)
            check(query['episode'] == (['1'] if matched else ['2']), 'wrong target episode')
            check(video.evaluate('v => v.paused'), 'a paused film started playing on source change')
            if matched:
                page.wait_for_function('document.querySelector("video").currentTime >= 4.9')
            else:
                check(video.evaluate('v => v.currentTime < 1'), 'unknown episode inherited another episode’s time')
        finally:
            context.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium, args=['--no-sandbox'])
        try:
            verify(browser, args.binary, 'en-US', True)
            verify(browser, args.binary, 'zh-CN', False)
        finally:
            browser.close()
    print('PASS  Source switch, preserved pause and position, reordered and unmatched episodes, dialog focus, 320px mobile')
