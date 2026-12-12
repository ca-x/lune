"""Verify smart playback preferences and server-side episode caching with local media.

uv run --with playwright python web/src/player-tools/smart-download.browser.py BINARY --dist DIST --chromium CHROME
"""

import argparse
import hashlib
import json
import runpy
import subprocess
import time
from pathlib import Path
from urllib.parse import urlencode, urljoin, urlsplit

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).with_name('aggregate.browser.py')))


class MediaOrigins(shared['FixtureHandler']):
    def do_GET(self):
        lane, _, name = urlsplit(self.path).path[1:].partition('/')
        if lane == 'cms':
            base = self.server.origin + '/primary/'
            row = {'vod_id': 71, 'vod_name': 'Lunar Orbit', 'vod_year': '2026',
                   'vod_play_url': f'01${base}master.m3u8#02${base}film.mp4'}
            self.reply(json.dumps({'list': [row], 'page': 1, 'pagecount': 1}).encode(), 'application/json')
        elif lane in {'primary', 'replica'}:
            self.server.reads.append((lane, name))
            self.media(self.server.media_dir / lane / name)
        else:
            super().do_GET()


def configure(app, upstream):
    primary = upstream.media_dir / 'primary'
    replica = upstream.media_dir / 'replica'
    primary.mkdir()
    replica.mkdir()
    subprocess.run([
        'ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=s=640x360:r=24', '-t', '4',
        '-c:v', 'libx264', '-threads', '1', '-g', '48', '-sc_threshold', '0', '-b:v', '3M',
        '-movflags', '+faststart', str(primary / 'film.mp4'),
    ], check=True)
    subprocess.run([
        'ffmpeg', '-v', 'error', '-i', str(primary / 'film.mp4'), '-c', 'copy', '-hls_time', '2',
        '-hls_list_size', '0', '-hls_segment_filename', str(primary / 'part%d.ts'), str(primary / 'media.m3u8'),
    ], check=True)
    (primary / 'master.m3u8').write_text('#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=3200000\nmedia.m3u8\n')
    chunks = {path.name: path.read_bytes() for path in sorted(primary.glob('part*.ts'))}
    assert len(chunks) == 2 and all(262144 <= len(data) <= 4194304 for data in chunks.values())
    for name, data in chunks.items():
        (replica / name).write_bytes(data)
    origin = upstream.origin
    config = upstream.config()
    config['api_site'] = {'verified': {'name': 'Verified', 'api': origin + '/cms/verified'}}
    config['VideoCacheConfig'] = {'playbackCache': False}
    config['VerifiedHlsMirrors'] = {'verified': {
        'enabled': True, 'playlists': [origin + '/primary/master.m3u8'],
        'segments': {origin + '/primary/' + name: {
            'mirrors': [origin + '/replica/' + name], 'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest(),
        } for name, data in chunks.items()},
    }}
    app.login().close()
    app.client.json(shared['CONFIG'], method='PUT', data=config)
    app.client.json('/api/plugins', method='PUT', data={'id': 'server-video-download', 'enabled': True})
    return chunks


def preferences(app, page, options, zh):
    page.goto(app.client.origin + '/plugins')
    settings = page.get_by_role('button', name='智能选源设置' if zh else 'Smart source selection settings')
    settings.press('Enter')
    expect(settings).to_have_attribute('aria-expanded', 'true')
    expect(settings).to_be_focused()
    frame = page.frame_locator('.smart-source-settings iframe')
    switches = [frame.get_by_role('switch', name=name) for name in (
        '并行准备候选片源' if zh else 'Prepare sources in parallel',
        '默认使用已验证分段镜像' if zh else 'Use verified segment mirrors by default')]
    for switch in switches:
        expect(switch).not_to_be_checked()
        switch.press('Space')
        expect(switch).to_be_checked()
    page.reload()
    settings.press('Enter')
    for switch in switches:
        expect(switch).to_be_checked()
    if zh:
        expect(frame.get_by_text('当前网络为省流或 2G，镜像已暂停。', exact=False)).to_be_visible()
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    assert frame.locator('body').evaluate('body => body.scrollWidth <= innerWidth')
    if options.evidence:
        name = 'smart-settings-narrow-zh.png' if zh else 'smart-settings-desktop-en.png'
        page.locator('li').filter(has=settings).screenshot(path=options.evidence / name)
    print('PASS persisted keyboard preferences', 'zh/320px' if zh else 'en/desktop', flush=True)


def verify_playback(app, upstream, page):
    page.goto(app.client.origin + '/play?source=verified&id=71&episode=1')
    page.wait_for_function("document.querySelector('video')?.readyState >= 2")
    video = page.locator('video')
    if video.evaluate('video => video.paused'):
        video.press('Space')
    assert shared['frames'](page)[1] > 2
    assert any(lane == 'replica' for lane, _ in upstream.reads), upstream.reads
    page.locator('.art-video-player').hover()
    page.get_by_role('button', name='Playback and buffering', exact=True).click()
    playback = page.get_by_role('checkbox', name='Verified segment mirrors', exact=True)
    expect(playback).to_be_checked()
    video.evaluate('video => { video.pause(); video.currentTime = 1.25 }')
    page.wait_for_function("!document.querySelector('video')?.seeking")
    playback.uncheck()
    page.wait_for_function("""() => {
        const video = document.querySelector('video');
        return video?.readyState >= 2 && video.paused && Math.abs(video.currentTime - 1.25) < 0.15;
    }""")
    page.get_by_role('button', name='Restore device default').click()
    expect(playback).to_be_focused()
    expect(playback).to_be_checked()
    print('PASS verified mirror playback, paused position and override reset', flush=True)


def open_downloads(app, page, zh):
    page.goto(app.client.origin + '/play?source=verified&id=71&episode=1')
    page.locator('.art-video-player').hover()
    compact = page.locator('.art-lune-compact-settings')
    if compact.is_visible():
        compact.press('Enter')
        if zh:
            expect(page.get_by_role('checkbox', name='已验证分段镜像')).to_have_count(0)
        page.get_by_role('button', name='下载' if zh else 'Downloads', exact=True).press('Enter')
    else:
        page.get_by_role('button', name='视频下载' if zh else 'Video downloads', exact=True).press('Enter')


def check_progress(app, page, zh):
    data = app.client.json('/api/video-cache?' + urlencode({'expectedUser': app.owner}))
    job = next(item for item in data['jobs'] if item['episode'] == 1)
    job.update(status='running', part=1132, parts=1133, total=None)

    def sample(route):
        job['bytes'] += 1048576
        route.fulfill(json=data)

    page.route('**/api/video-cache?*', sample)
    open_downloads(app, page, zh)
    active = page.locator('.pt-episode[data-state=active]')
    expect(active.locator('small')).to_have_text('99%')
    expect(page.locator('.pt-cache-progress')).to_contain_text('1132/1133')
    expect(page.locator('.pt-cache-speed')).to_contain_text('iB/s')
    assert active.locator('small').evaluate('el => el.offsetWidth <= el.parentElement.clientWidth')
    page.emulate_media(reduced_motion='reduce')
    assert active.locator('.pt-water').evaluate("el => getComputedStyle(el, '::before').animationName === 'none'")
    job['status'] = 'ready'
    expect(page.locator('.pt-episode[data-state=done]')).to_have_count(2)
    expect(page.locator('.pt-cache-speed')).to_have_count(0)
    print('PASS cache water level, speed, reduced motion and completion', flush=True)


def submit(app, page, zh):
    open_downloads(app, page, zh)
    save = page.get_by_role('button', name='缓存所选' if zh else 'Cache selected', exact=True)
    page.get_by_role('button', name='清空选择' if zh else 'Clear selection', exact=True).press('Enter')
    expect(save).to_be_disabled()
    page.get_by_role('button', name='本页全选' if zh else 'Select this page', exact=True).press('Enter')
    expect(page.locator('.pt-episode[aria-pressed=true]')).to_have_count(2)
    save.press('Enter')
    expect(page.get_by_text('已提交，关闭页面后仍会继续。' if zh else 'Submitted. It keeps running after you close the page.')).to_be_visible()
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    page.close()


def verify_cache(app, upstream, chunks):
    deadline = time.monotonic() + 20
    account = '?' + urlencode({'expectedUser': app.owner})
    while True:
        jobs = app.client.json('/api/video-cache' + account)['jobs']
        if len(jobs) == 2 and all(job['status'] == 'ready' for job in jobs):
            break
        assert time.monotonic() < deadline, jobs
        time.sleep(.1)
    ids = {job['episode']: job['id'] for job in jobs}
    def read(path):
        with app.client.open(path if '?' in path else path + account) as response:
            return response.read()
    index = f'/api/video-cache/{ids[1]}/index.m3u8'
    manifest = read(index).decode()
    assert '#EXT-X-ENDLIST' in manifest
    assets = [urljoin(index, line) for line in manifest.splitlines() if line and not line.startswith('#')]
    assert [read(path) for path in assets] == list(chunks.values())
    assert read(f'/api/video-cache/{ids[2]}/asset/1.mp4') == (upstream.media_dir / 'primary/film.mp4').read_bytes()
    return ids


def run(app, upstream, browser, options, chunks):
    for zh in (False, True):
        context, page, errors, _ = shared['launch'](app, browser, options, 'zh-CN' if zh else 'en-US',
                                                    320 if zh else 1280, save_data=zh)
        try:
            preferences(app, page, options, zh)
            if not zh:
                verify_playback(app, upstream, page)
            upstream.reads.clear()
            submit(app, page, zh)
            ids = verify_cache(app, upstream, chunks)
            if zh:
                assert ids == first_ids
                assert not any(name.endswith(('.ts', '.mp4')) for _, name in upstream.reads), upstream.reads
                print('PASS warm batch reuses both jobs and bytes without media origin reads', flush=True)
            else:
                first_ids = ids
                print('PASS HLS and MP4 complete after page close with byte-identical assets', flush=True)
            check_progress(app, context.new_page(), zh)
            assert not errors, errors
        finally:
            context.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('--dist', type=Path)
    parser.add_argument('--chromium', type=Path)
    parser.add_argument('--evidence', type=Path)
    options = parser.parse_args()
    if options.evidence:
        options.evidence.mkdir(parents=True, exist_ok=True)
    with shared['setup'](options.binary.resolve()) as (app, upstream), sync_playwright() as playwright:
        upstream.RequestHandlerClass = MediaOrigins
        upstream.reads = []
        chunks = configure(app, upstream)
        browser = playwright.chromium.launch(executable_path=options.chromium)
        try:
            run(app, upstream, browser, options, chunks)
        finally:
            browser.close()
