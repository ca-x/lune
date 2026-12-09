#!/usr/bin/env python3
"""Exercise the progressive HLS cache and fallback paths in Chromium."""

import json
import re
import subprocess
import time
from urllib.parse import urlencode, urlsplit
from smoke import CONFIG, FixtureHandler, arguments, setup
from playwright.sync_api import expect, sync_playwright

class Episodes(FixtureHandler):
    def cms(self, source, query):
        payload = {'list': [{'vod_id': 91, 'vod_name': 'Cache Observatory', 'vod_year': '2026',
                            'vod_play_url': '#'.join(f'Episode {i}${self.server.origin}/hls/{source}/{i}.m3u8' for i in range(1, 5))}]}
        if query.get('ac') == ['list']:
            payload = {'class': [{'type_id': 7, 'type_name': 'Series'}]}
        self.reply(json.dumps(payload).encode(), 'application/json')

    def do_GET(self):
        request = urlsplit(self.path)
        if request.path.startswith('/hls/'):
            _, _, source, name = request.path.split('/')
            self.server.events.append((source, name, time.monotonic(), self.headers.get('Range')))
            if name.endswith('.m3u8'):
                delay = self.server.delays.pop(name, 0)
                if delay:
                    time.sleep(delay)
                target = self.server.media_dir / 'index.m3u8'
                manifest = target.read_text().replace('part', name.removesuffix('.m3u8') + '-part')
                self.reply(manifest.encode(), 'application/vnd.apple.mpegurl')
            else:
                i = int(re.search(r'part(\d+)', name)[1])
                time.sleep(self.server.delays.pop(name, self.server.segment_delay))
                self.media(self.server.media_dir / f'part{i}.ts')
        else:
            super().do_GET()


def generate(directory):
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi',
                    '-i', 'testsrc2=s=160x96:r=10', '-t', '168', '-threads', '1', '-c:v', 'libx264',
                    '-preset', 'ultrafast', '-g', '60', '-sc_threshold', '0', '-pix_fmt', 'yuv420p',
                    '-hls_time', '6', '-hls_list_size', '0', '-hls_segment_filename', str(directory / 'part%d.ts'), str(directory / 'index.m3u8')], check=True)


def wait_until(predicate, limit=15):
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        if result := predicate():
            return result
        time.sleep(.1)
    raise AssertionError('Timed out waiting for result')


def check_timeline(page, cached):
    page.wait_for_function('document.querySelector("video")?.readyState >= 2')
    page.wait_for_function('''cached => {
        const video = document.querySelector('video');
        const track = document.querySelector('.art-control-progress-inner');
        if (!track?.clientWidth || !video?.buffered.length) return false;
        if (video.buffered.end(video.buffered.length - 1) >= video.duration - 1) return false;
        const loaded = track.querySelector('.art-progress-loaded');
        const played = track.querySelector('.art-progress-played');
        return played.clientWidth < track.clientWidth && (loaded.clientWidth === track.clientWidth) === cached;
    }''', arg=cached, timeout=5000)


def run(binary, chromium):
    with setup(binary) as (app, fixture), sync_playwright() as chrome:
        generate(fixture.media_dir)
        fixture.RequestHandlerClass = Episodes
        fixture.events, fixture.delays, fixture.segment_delay = [], {}, 1.25
        app.login().close()
        cfg = fixture.config()
        cfg['api_site'].pop('broken')
        cfg['SiteConfig']['VerifiedHlsConcurrency'] = 'low'
        cfg['VideoCacheConfig'] = {'maxParallelPerUser': 1}
        app.client.json(CONFIG, method='PUT', data=cfg)
        app.client.json('/api/plugins', method='PUT', data={'id': 'server-video-download', 'enabled': True})
        endpoint = '/api/video-cache'
        def jobs():
            return app.client.json(endpoint + '?expectedUser=' + app.owner)['jobs']
        def job(ep):
            return next((item for item in jobs() if item['episode'] == ep), None)
        def playback(ep):
            return '/play?' + urlencode(dict(source='fast', id='91', episode=ep))
        def set_job(ep, suffix='', status=200, method='POST'):
            request = endpoint + suffix if suffix else endpoint
            return app.client.open(request + '?expectedUser=' + app.owner, method=method, status=status,
                                   data=None if suffix else dict(source='fast', videoId='91', episode=ep))
        with chrome.chromium.launch(executable_path=chromium) as browser:
            ctx = browser.new_context(base_url=app.client.origin, locale='zh-CN', service_workers='block')
            ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': app.client.origin} for c in app.client.cookies])
            ctx.add_init_script(f'localStorage.setItem({json.dumps("lune.streamStrategy:" + app.owner)}, "saving")')
            page = ctx.new_page()
            page.set_default_timeout(12000)
            access = app.client.json('/api/server-config')['videoCache']
            if not access['playbackEligible']:
                assert access == {'playbackEligible': False, 'autoCache': False, 'taskLimit': 2}
                settings = ctx.new_page()
                settings.goto('/admin?section=about')
                settings.get_by_role('button', name='授权信息', exact=True).click()
                settings.get_by_role('tab', name='版本差异', exact=True).click()
                expect(settings.get_by_text(re.compile('不支持边下边播和自动缓存'))).to_be_visible()
                expect(settings.get_by_text(re.compile('最多同时运行 8 个缓存任务'))).to_be_visible()
                expect(settings.get_by_text(re.compile('不设授权并发上限'))).to_be_visible()
                settings.goto('/admin')
                settings.get_by_role('tab', name='站点配置', exact=True).click()
                settings.get_by_role('tab', name='视频播放', exact=True).click()
                expect(settings.get_by_role('checkbox', name='播放时自动缓存')).to_be_disabled()
                expect(settings.get_by_role('spinbutton', name='单账号并行缓存数')).to_have_attribute('max', '2')
                settings.close()

                page.goto(playback(1))
                check_timeline(page, cached=False)
                assert not jobs(), jobs()
                selection = {'source': 'fast', 'videoId': '91', 'episode': 1}
                for automatic in ('playback', 'prefetch'):
                    app.client.open(endpoint + '?expectedUser=' + app.owner + f'&{automatic}=true',
                                    method='POST', status=403, data=selection).close()

                cfg['VideoCacheConfig']['maxParallelPerUser'] = 2
                app.client.json(CONFIG, method='PUT', data=cfg)
                page.locator('.art-video-player').hover()
                page.get_by_role('button', name='视频下载', exact=True).click()
                page.get_by_role('button', name='缓存所选', exact=True).click()
                wait_until(lambda: job(1))
                for episode in (2, 3):
                    set_job(episode).close()
                wait_until(lambda: job(1)['status'] == job(2)['status'] == 'running')
                assert job(3)['status'] == 'queued', jobs()
                queued = job(3)
                set_job(3, f'/{queued["id"]}/pause', 204).close()
                assert job(3)['status'] == 'paused', job(3)
                first = wait_until(lambda: (row := job(1)) and row['parts'] == 28 and row)
                film = app.client.json('/api/detail?source=fast&id=91')
                with app.client.open(film['playback_urls'][0]) as reply:
                    manifest = reply.read().decode()
                assert '/api/media/relay/' in manifest and '/live/' not in manifest, manifest[:500]
                app.client.open(f'{endpoint}/{first["id"]}/live/1.ts?expectedUser={app.owner}', status=403).close()
                fixture.segment_delay = .12
                wait_until(lambda: job(1)['status'] == 'ready', 25)
                expect(page.get_by_role('button', name='第 1 集', exact=True).get_by_text('已缓存')).to_be_visible()
                check_timeline(page, cached=True)
                with page.expect_response(lambda r: re.search(r'/api/video-cache/[^/]+/(?:index.m3u8|asset/)', r.url)):
                    page.reload()
                check_timeline(page, cached=True)
                page.goto(playback(4))
                check_timeline(page, cached=False)
                print('PASS timeline shows full server cache with a partial browser buffer and resets for an uncached episode', flush=True)
                resumed = json.load(set_job(3))
                assert resumed['id'] == queued['id'] and resumed['status'] in ('queued', 'running'), resumed
                wait_until(lambda: all(job(episode)['status'] == 'ready' for episode in (2, 3)), 25)
                pinned = app.client.json(f'{endpoint}/{first["id"]}', method='PATCH',
                                         data={'expectedUser': app.owner, 'pinned': True})
                assert pinned['pinned'] is True
                cleaned = app.client.json(endpoint + '/clear?expectedUser=' + app.owner, method='POST')
                assert cleaned['removed'] == 2 and [row['id'] for row in jobs()] == [first['id']], cleaned
                print('PASS Selfhost edition guide, ordinary playback, manual queue, pause/resume, completed disk playback, pin and cleanup', flush=True)
                return

            assert access['autoCache'] is True
            page.goto(playback(1))
            response = page.wait_for_event('response', lambda r: '/live/' in r.url, timeout=12000)
            assert response.ok, (response.url, response.status)
            print('PASS playback requests partial cache URL', flush=True)
            video = page.locator('video')
            expect(video).to_have_count(1)
            page.wait_for_function('document.querySelector("video")?.readyState >= 2')
            first = wait_until(lambda: (row := job(1)) and row['parts'] == 28 and row)
            assert first['status'] == 'running', (first, fixture.events)
            check_timeline(page, cached=False)
            downloads = ctx.new_page()
            downloads.goto('/downloads')
            downloads.get_by_role('tab', name='媒体缓存').click()
            expect(downloads.get_by_text(re.compile(r'\d+/28')).first).to_be_visible()
            downloads.close()
            print('PASS auto-cache job and browser segment progress', flush=True)
            events = len(fixture.events)
            video.evaluate('video => { video.currentTime = 102; video.play().catch(() => {}); }')
            wait_until(lambda: any(name.startswith('1-part17') for _, name, _, _ in fixture.events[events:]), 12)
            page.wait_for_function('document.querySelector("video")?.currentTime > 102.15')
            timeline = [name for _, name, _, _ in fixture.events[events:] if name.endswith('.ts')][:14]
            assert any(name in timeline for name in ('1-part18.ts', '1-part19.ts')), timeline
            wait_until(lambda: job(2), 12)
            print('PASS seek moves the background worker and queues the next episode', timeline[:8], flush=True)
            fixture.segment_delay = .12
            wait_until(lambda: (current := job(1)) and current['status'] == 'ready', 22)
            check_timeline(page, cached=True)
            with page.expect_response(lambda r: re.search(r'/api/video-cache/[^/]+/(?:index.m3u8|asset/)', r.url)):
                page.reload()
            check_timeline(page, cached=True)
            print('PASS complete cache plays through its original manifest', flush=True)

            if (next_episode := job(2)) and next_episode['status'] != 'ready':
                with set_job(2, f'/{next_episode["id"]}/pause', 204):
                    pass
                wait_until(lambda: job(2)['status'] == 'paused')
            fixture.segment_delay = 1.2
            fixture.delays['3-part0.ts'] = 8
            fixture.delays['3.m3u8'] = 0.4
            with set_job(3):
                pass
            pending = wait_until(lambda: (row := job(3)) and row['parts'] == 28 and row)
            slow_asset = f'{endpoint}/{pending["id"]}/live/1.ts?expectedUser={app.owner}'
            wait_until(lambda: any(name == '3-part0.ts' for _, name, _, _ in fixture.events))
            with app.client.open(slow_asset) as reply:
                assert reply.read()
            requests = [at for _, name, at, _ in fixture.events if name == '3-part0.ts']
            assert len(requests) == 2 and 5.7 <= requests[1] - requests[0] < 8.5, requests
            print(f'PASS slow worker falls back to the origin after {requests[1] - requests[0]:.1f}s', flush=True)
            with set_job(3, f'/{pending["id"]}/pause', 204):
                pass
            wait_until(lambda: job(3)['status'] == 'paused')
            page.goto(playback(3))
            page.wait_for_function('document.querySelector("video")?.readyState >= 2')
            assert job(3)['status'] == 'paused'
            part = job(3)['part']
            # A missing paused segment goes upstream without being saved.
            live = f'{endpoint}/{pending["id"]}/live/25.ts'
            with app.client.open(live + '?expectedUser=' + app.owner) as reply:
                assert reply.read()
            assert job(3)['part'] == part and job(3)['status'] == 'paused'
            print('PASS paused cache does not resume or store relayed misses', flush=True)
            with app.client.open(endpoint + '?expectedUser=' + app.owner + '&prefetch=true', method='POST', data={'source':'fast','videoId':'91','episode':3}) as reply:
                prefetched = json.load(reply)
            assert prefetched['status'] == 'paused', prefetched
            app.client.json('/api/plugins', method='PUT', data={'id': 'server-video-download', 'enabled': False})
            film = app.client.json('/api/detail?source=fast&id=91')
            with app.client.open(film['playback_urls'][2]) as reply:
                manifest = reply.read().decode()
            assert '/live/' not in manifest, manifest[:500]
            print('PASS paused cache stays paused during prefetch, plugin-disabled player uses origin', flush=True)
            app.client.json('/api/plugins', method='PUT', data={'id': 'server-video-download', 'enabled': True})

            app.stop()
            app.start()
            assert job(3)['status'] == 'paused', job(3)
            print('PASS manual pause survives restart', flush=True)

            fixture.delays['4.m3u8'] = 4.0
            page.goto(playback(4))
            page.wait_for_function('document.querySelector("video")?.readyState >= 2')
            requests = [at for _, name, at, _ in fixture.events if name == '4.m3u8']
            assert len(requests) >= 2 and 2.8 <= requests[1] - requests[0] < 4.1, requests
            wait_until(lambda: (row := job(4)) and row['parts'] == 28)
            print('PASS slow segment plan falls back to the original manifest after 3s', flush=True)
            next_job = job(4)
            with set_job(4, f'/{next_job["id"]}/pause', 204):
                pass
            wait_until(lambda: job(4)['status'] != 'running')
            with set_job(4, f'/{next_job["id"]}', 204, 'DELETE'):
                pass

            settings = ctx.new_page()
            settings.goto('/admin')
            settings.get_by_role('tab', name='站点配置', exact=True).click()
            settings.get_by_role('tab', name='视频播放', exact=True).click()
            concurrency = settings.get_by_role('spinbutton', name='单账号并行缓存数')
            if access['taskLimit'] is None:
                assert concurrency.get_attribute('max') is None
            else:
                expect(concurrency).to_have_attribute('max', str(access['taskLimit']))
            auto_cache = settings.get_by_role('checkbox', name='播放时自动缓存', exact=True)
            expect(auto_cache).to_be_checked()
            auto_cache.uncheck()
            settings.get_by_role('button', name='保存配置', exact=True).click()
            wait_until(lambda: app.client.json(CONFIG)['VideoCacheConfig'].get('playbackCache') is False)
            settings.close()
            assert app.client.json('/api/server-config')['videoCache']['autoCache'] is False
            app.client.open(endpoint + '?expectedUser=' + app.owner + '&playback=true', method='POST', status=403,
                            data={'source': 'fast', 'videoId': '91', 'episode': 4}).close()
            page.goto(playback(4))
            page.wait_for_function('document.querySelector("video")?.readyState >= 2')
            assert job(4) is None
            print('PASS switch off leaves playback working without a cache job', flush=True)


if __name__ == '__main__':
    args = arguments('Progressive playback cache browser checks', browser=True)
    run(args.binary, args.chromium)
