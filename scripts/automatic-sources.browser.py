#!/usr/bin/env python3
"""Check automatic source sampling and account-scoped recovery in Chromium."""

import contextlib
import json
import re
import subprocess
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit
from smoke import CONFIG, FixtureHandler, arguments, setup
from playwright.sync_api import expect, sync_playwright

class Sources(FixtureHandler):
    def cms(self, source, query):
        if source == "slow" and "wd" in query:
            time.sleep(0.35)
        row = {'vod_id': 91, 'vod_name': 'Probe Observatory', 'vod_year': '2026',
               'vod_play_url': f'Episode 1${self.server.origin}/sample/{source}.mp4'}
        self.reply(json.dumps({'list': [row], 'page': 1, 'pagecount': 1}).encode(), 'application/json')

    def do_GET(self):
        name = urlsplit(self.path).path
        if not name.startswith('/sample/'):
            return super().do_GET()
        source = Path(name).stem
        data = (self.server.media_dir / 'film.mp4').read_bytes()
        bounds = re.fullmatch(r'bytes=(\d+)-(\d*)', self.headers.get('Range') or '')
        start = int(bounds[1]) if bounds else 0
        end = min(int(bounds[2]), len(data) - 1) if bounds and bounds[2] else len(data) - 1
        self.server.ranges.append((source, self.headers.get('Range'), time.monotonic()))
        if self.server.fail == source and not (bounds and bounds[2]):
            return self.reply(b'invalid video', 'text/plain', 502)
        sampling = bounds and bounds[2]
        if not sampling:
            time.sleep(.75)
        elif source == 'fast':
            time.sleep(.36)
        self.send_response(206 if bounds else 200)
        self.send_header('Content-Type', 'video/mp4')
        self.send_header('Accept-Ranges', 'bytes')
        self.send_header('Content-Length', str(end - start + 1))
        if bounds:
            self.send_header('Content-Range', f'bytes {start}-{end}/{len(data)}')
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            for offset in range(start, end + 1, 32768):
                self.wfile.write(data[offset:min(offset + 32768, end + 1)])
                self.wfile.flush()
                if sampling:
                    time.sleep(.027 if source == 'fast' else .044)


def run(binary, chromium):
    with setup(binary) as (app, fixture), sync_playwright() as chrome:
        subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-y','-f','lavfi','-i','testsrc2=s=416x240:r=20', '-t', '24','-threads','1','-c:v','libx264','-preset','ultrafast','-movflags','+faststart',str(fixture.media_dir / 'film.mp4')], check=True)
        fixture.RequestHandlerClass = Sources
        fixture.ranges, fixture.fail = [], None
        app.login().close()
        cfg = fixture.config()
        cfg['api_site'].pop('broken')
        app.client.json(CONFIG, method='PUT', data=cfg)
        url = '/play?' + urlencode(dict(title='Probe Observatory', year=2026))
        with chrome.chromium.launch(executable_path=chromium) as browser:
            def page_for(parallel=False):
                ctx = browser.new_context(base_url=app.client.origin, locale='zh-CN', service_workers='block')
                ctx.add_cookies([{'name':c.name,'value':c.value,'url':app.client.origin} for c in app.client.cookies])
                ctx.add_init_script('localStorage.setItem("lune.parallelSources", ' + json.dumps(str(parallel).lower()) + ')')
                page = ctx.new_page()
                page.set_default_timeout(15000)
                return ctx, page
            def measured(req):
                if '/api/plugins/smart-source/rank' not in req.url or req.method != 'POST':
                    return False
                return all('bytesPerSecond' in row and 'latencyMs' in row for row in req.post_data_json['candidates'])
            for parallel in (False, True):
                fixture.ranges.clear()
                ctx, page = page_for(parallel)
                try:
                    with page.expect_request(measured) as rank:
                        page.goto(url)
                        page.locator('.aggregate-options summary').click()
                    labels = page.locator('.aggregate-options small').filter(has_text=re.compile(r'首包.*千字节/秒'))
                    expect(labels).to_have_count(2)
                    metrics = rank.value.post_data_json['candidates']
                    assert len(metrics) == 2, metrics
                    ranges = [(source, span, ts) for source, span, ts in fixture.ranges if span == 'bytes=0-262143']
                    assert {source for source, _, _ in ranges} == {'fast', 'slow'}, fixture.ranges
                    start_delta = ranges[1][2] - ranges[0][2]
                    print('PASS', 'parallel' if parallel else 'serial', '256 KiB from two sources and ranked metrics', metrics, f'probe delta={start_delta:.2f}s', flush=True)
                    page.wait_for_function('document.querySelector("video")?.readyState >= 2')
                finally:
                    ctx.close()
            ctx, page = page_for(False)
            try:
                health = 'lune.sourceFailures:' + json.dumps(app.owner)
                page.goto('/login')
                page.evaluate('key => localStorage.setItem(key, JSON.stringify({fast: Date.now()}))', health)
                fixture.ranges.clear()
                page.goto(url)
                page.wait_for_function('document.querySelector("video")?.readyState >= 2')
                assert parse_qs(urlsplit(page.url).query)['source'] == ['slow'], page.url
                assert next(source for source,span,_ in fixture.ranges if span == 'bytes=0-262143') == 'slow'
                print('PASS recent failed source moves behind the healthy site', flush=True)
                page.goto('/play?source=fast&id=91')
                page.wait_for_function('document.querySelector("video")?.readyState >= 2')
                page.locator('video').evaluate('video => video.play()')
                page.wait_for_function('key => !JSON.parse(localStorage.getItem(key) || "{}").fast', arg=health)
                print('PASS direct playback success clears the health mark', flush=True)
                fixture.fail = 'fast'
                page.reload()
                page.wait_for_function('key => JSON.parse(localStorage.getItem(key) || "{}").fast', arg=health)
                print('PASS direct playback failure is recorded for the account', flush=True)

            finally:
                ctx.close()

if __name__ == '__main__':
    args = arguments('Smart source browser checks', browser=True)
    run(args.binary, args.chromium)
