"""Exercise cached source selection and cache-manager playback using a real player and decoded video.

uv run --with playwright python web/src/player-tools/cache-affinity.browser.py BINARY --dist web/dist
"""
import argparse
import runpy
import subprocess
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

fixture = runpy.run_path(str(Path(__file__).with_name('aggregate.browser.py')))


def manual_source(app, upstream, browser, options, accept, partial=False):
    ctx, page, errors, reads = fixture['launch'](app, browser, options, 'en-US', 1280)
    job = dict(id='a' * 32, source='late', sourceName='Late', videoId='71', episode=1,
               title=fixture['TITLE'], year='2026', episodeIdentity='label:e2', status='ready',
               bytes=100, extension='mp4', quality='highest', accessed=1)
    if partial:
        job.update(status='running', extension='hls', durationSeconds=18, playableRanges=[[0, 13.32]], currentFilter=True)
        config = app.client.json('/api/server-config')
        config['videoCache'] = {'playbackEligible': True, 'autoCache': False}
        ctx.route('**/api/server-config', lambda route: route.fulfill(json=config))
    stale = {**job, 'id': 'd' * 32, 'source': 'fast', 'episode': 2, 'episodeIdentity': 'label:e1',
             'extension': 'mp4', 'status': 'ready'}
    ctx.route('**/api/video-cache?*', lambda route: route.fulfill(json={'quality': 'highest', 'jobs': [stale, job]}))
    media = []
    def cached_file(route):
        media.append(route.request.url)
        response = route.fetch(url=upstream.origin + '/media/film.mp4')
        route.fulfill(response=response)
    ctx.route('**/api/video-cache/*/asset/1.mp4?*', cached_file)
    try:
        page.goto(fixture['address'](app, source='fast', id=71, episode=2, t=4))
        video = page.locator('video')
        page.wait_for_function('document.querySelector("video")?.currentTime >= 3.9')
        video.evaluate('v => v.pause()')
        position = video.evaluate('v => v.currentTime')
        suggestion = page.locator('.cache-suggestion')
        expect(suggestion).to_contain_text(f'Late is {74 if partial else 100}% cached')
        assert not media and reads == ['fast'], (reads, media)
        if accept:
            suggestion.get_by_role('button', name='Switch to Late').click()
            fixture['stable'](page, 'late')
            page.wait_for_function('document.querySelector("video")?.currentTime >= 3.9 && document.querySelector("video").readyState >= 2')
            assert parse_qs(urlsplit(page.url).query)['episode'] == ['1']
            if partial:
                assert not media and '/api/media/relay/' in video.evaluate('v => v.currentSrc')
            else:
                assert media
            assert abs(video.evaluate('v => v.currentTime') - position) < 1.1
            assert video.evaluate('v => v.paused')
        else:
            suggestion.get_by_role('button', name='Stay on Fast').click()
            expect(suggestion).to_have_count(0)
            expect(page.get_by_role('button', name='Switch source', exact=True)).to_be_focused()
            assert reads == ['fast'] and not media and 'source=fast' in page.url
        assert not errors, errors
    except Exception:
        print('Player state:', page.url, reads, media, errors, video.evaluate('v => [v.currentSrc, v.currentTime, v.readyState, v.error?.message]'), flush=True)
        raise
    finally:
        ctx.close()


def automatic_source(app, browser, options, fail_cached, first_status=200, gap=False):
    state = {'fromCatalog': True, 'resolvedSource': fixture['hint']('fast'), 'candidates': [fixture['hint']('late')]}
    ctx, page, errors, reads = fixture['launch'](app, browser, options, 'en-US', 1280, state)
    job = dict(id='a' * 32, source='late', sourceName='Late', videoId='71', episode=2,
               title=fixture['TITLE'], year='2026', episodeIdentity='label:e1', status='running',
               bytes=74000, extension='hls', quality='highest', accessed=1, currentFilter=True,
               durationSeconds=18, playableRanges=[[0, 13.32]])
    if gap:
        job['playableRanges'] = [[4, 17.32]]
    config = app.client.json('/api/server-config')
    config['videoCache'] = {'playbackEligible': True, 'autoCache': True}
    ctx.route('**/api/server-config', lambda route: route.fulfill(json=config))
    posts = []
    def cache(route):
        if route.request.method == 'POST':
            posts.append((route.request.post_data_json['source'], parse_qs(urlsplit(route.request.url).query)))
            if 'playback' in posts[-1][1] and sum('playback' in params for _, params in posts) == 1 and first_status != 200:
                route.fulfill(status=first_status, json={'error': 'test cache failure'})
                return
            route.fulfill(json=job)
        else:
            route.fulfill(json={'quality': 'highest', 'jobs': [job]})
    ctx.route('**/api/video-cache?*', cache)
    # The fixture decodes an MP4 through the real signed canonical route. The
    # scheduler and HLS checkpoint tests cover the on-disk partial playlist.
    if fail_cached:
        def detail(route):
            response = route.fetch()
            body = response.json()
            body['playback_urls'] = ['/api/media/relay/failing.mp4'] * 2
            route.fulfill(response=response, json=body)
        ctx.route('**/api/detail?source=late&*', detail)
        ctx.route('**/api/media/relay/failing.mp4', lambda route: route.fulfill(status=503))
    try:
        page.goto(fixture['address'](app, episode=1, t=2))
        selected = 'fast' if fail_cached or gap else 'late'
        fixture['stable'](page, selected)
        fixture['frames'](page)
        page.wait_for_timeout(900 if first_status != 200 else 150)
        if gap:
            assert 'late' not in reads, reads
        else:
            assert reads[0:2] == ['fast', 'late'], reads
        assert parse_qs(urlsplit(page.url).query)['episode'] == (['1'] if selected == 'fast' else ['2'])
        playback = [(source, query) for source, query in posts if 'playback' in query]
        assert len(playback) == (2 if first_status == 503 else 1) and playback[0][0] == selected, posts
        assert all(entry == playback[0] for entry in playback), posts
        assert playback[0][1].get('failedCacheId') == ([job['id']] if fail_cached else None), posts
        assert playback[0][1].get('preferredCacheId') == ([job['id']] if selected == 'late' else None), posts
        assert not errors, errors
    finally:
        ctx.close()


def manager_source(app, upstream, browser, options, partial):
    ctx, page, errors, reads = fixture['launch'](app, browser, options, 'en-US', 1280)
    job = dict(id='b' * 32, source='fast', sourceName='Fast', videoId='71', episode=2,
               title=fixture['TITLE'], year='2026', episodeIdentity='label:e2', canStream=partial,
               extension='hls' if partial else 'mp4', quality='highest', accessed=1, bytes=100,
               status='running' if partial else 'ready', part=3, parts=4, total=None, currentFilter=True,
               durationSeconds=18, playableRanges=[[0, 13.32]])
    other = {**job, 'id': 'c' * 32, 'sourceName': 'Unavailable', 'canStream': False, 'status': 'paused'}
    ctx.route('**/api/video-cache?*', lambda route: route.fulfill(json={'quality':'highest', 'jobs':[other, job]}))
    ctx.route('**/api/detail?*', lambda route: route.fulfill(status=503))
    media = []
    def cached_file(route):
        path = urlsplit(route.request.url).path
        media.append(path)
        if not path.startswith('/api/video-cache/' + job['id'] + '/'):
            return route.fulfill(status=404)
        if path.endswith('/play.m3u8'):
            playlist = (upstream.media_dir / 'cached.m3u8').read_text()
            lines = [f"/api/video-cache/{job['id']}/live/{line}?expectedUser={app.owner}" if line.endswith('.ts') else line for line in playlist.splitlines()]
            return route.fulfill(body='\n'.join(lines) + '\n', content_type='application/vnd.apple.mpegurl')
        if path.endswith('.ts'):
            return route.fulfill(path=upstream.media_dir / Path(path).name, content_type='video/mp2t')
        if path.endswith('/asset/1.mp4'):
            return route.fulfill(response=route.fetch(url=upstream.origin + '/media/film.mp4'))
        route.fulfill(status=404)
    ctx.route('**/api/video-cache/*/**', cached_file)
    try:
        page.goto(app.client.origin + '/downloads?tab=cache')
        rows = page.frame_locator('#video-cache iframe').locator('li')
        row = rows.filter(has_text='Fast')
        expect(rows.filter(has_text='Unavailable').get_by_role('link')).to_have_count(0)
        link = row.get_by_role('link', name='Play while caching' if partial else 'Play', exact=True)
        expect(link).to_be_visible()
        link.click()
        page.wait_for_function('document.querySelector("video")?.readyState >= 2')
        page.locator('video').evaluate('v => { v.muted = true; return v.play() }')
        fixture['frames'](page)
        assert parse_qs(urlsplit(page.url).query)['cacheJob'] == [job['id']]
        assert media and all('/' + job['id'] + '/' in path for path in media), media
        assert any(path.endswith('/play.m3u8' if partial else '/asset/1.mp4') for path in media), media
        assert not reads and not errors, (reads, errors)
    finally:
        ctx.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--dist', type=Path)
    parser.add_argument('--chromium', type=Path)
    options = parser.parse_args()
    with fixture['setup'](options.binary.resolve()) as (app, upstream), sync_playwright() as pw:
        upstream.RequestHandlerClass = fixture['Catalog']
        upstream.delays = {}
        subprocess.run(['ffmpeg', '-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc2=s=160x90:r=24', '-t', '18', '-c:v', 'libx264', '-threads', '1', '-movflags', '+faststart', str(upstream.media_dir / 'film.mp4')], check=True)
        subprocess.run(['ffmpeg', '-loglevel', 'error', '-i', str(upstream.media_dir / 'film.mp4'), '-c', 'copy', '-hls_time', '4', '-hls_list_size', '0', str(upstream.media_dir / 'cached.m3u8')], check=True)
        app.login().close()
        cfg = upstream.config()
        cfg['api_site'] = {s: {'name': s.title(), 'api': upstream.origin + '/cms/' + s} for s in ['fast', 'late']}
        app.client.json(fixture['CONFIG'], method='PUT', data=cfg)
        app.client.json('/api/plugins?expectedUser=' + app.owner, method='PUT', data={'id': 'server-video-download', 'enabled': True})
        with pw.chromium.launch(executable_path=options.chromium) as browser:
            for partial, accept in ((False, False), (False, True), (True, True)):
                manual_source(app, upstream, browser, options, accept, partial)
                print('PASS cache suggestion', '74%' if partial else '100%', 'accept with reordered episode and seek' if accept else 'dismiss keeps manual source', flush=True)
            for fail_cached in (False, True):
                automatic_source(app, browser, options, fail_cached)
                print('PASS automatic cache', 'handoff after failed playback' if fail_cached else 'selects 74% over catalogue source', flush=True)
            for status in (503, 403):
                automatic_source(app, browser, options, False, first_status=status)
                print('PASS automatic cache retry policy', status, flush=True)
            automatic_source(app, browser, options, False, gap=True)
            print('PASS uncovered cache does not preempt the catalogue source', flush=True)
            for partial in (False, True):
                manager_source(app, upstream, browser, options, partial)
                print('PASS cache manager plays exact ID with CMS offline', 'partial' if partial else 'ready', flush=True)
