#!/usr/bin/env python3
"""Verify NAS track probing, extraction, and synchronized playback in Chromium."""

import re
import subprocess
from array import array
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

from smoke import Client, arguments, setup

TITLE = 'NAS audio fixture.mp4'


def make_media(path):
    subprocess.run([
        'ffmpeg', '-nostdin', '-loglevel', 'error', '-f', 'lavfi',
        '-i', 'color=size=320x180:rate=16', '-f', 'lavfi', '-i', 'sine=frequency=440',
        '-f', 'lavfi', '-i', 'sine=frequency=660:duration=5', '-f', 'lavfi', '-i', 'sine=frequency=880',
        '-filter_complex', '[2:a][3:a]concat=n=2:v=0:a=1[alternate]',
        '-t', '16', '-map', '0:v', '-map', '1:a', '-map', '[alternate]',
        '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac',
        '-metadata:s:a:0', 'language=eng', '-metadata:s:a:1', 'language=jpn',
        '-movflags', '+faststart', str(path),
    ], check=True)


def frequency(response):
    result = subprocess.run([
        'ffmpeg', '-nostdin', '-loglevel', 'error', '-f', 'mp3', '-i', 'pipe:0',
        '-ss', '0.15', '-t', '0.5', '-ac', '1', '-ar', '8000', '-f', 's16le', 'pipe:1',
    ], input=response.read(32_768), capture_output=True, check=True)
    samples = array('h', result.stdout)
    crossings = sum(a <= 0 < b for a, b in zip(samples, samples[1:]))
    return crossings * 8000 / len(samples)


def run(args, playwright):
    with setup(args.binary) as (app, _):
        mount = app.cwd.parent / 'nas'
        mount.mkdir()
        make_media(mount / TITLE)
        series = mount / 'Harbor Stories'
        series.mkdir()
        for number in range(1, 28):
            name = f'Harbor.Stories.S01E{number:02}.mp4' if number < 10 else f'{number:02}.mp4'
            (series / name).hardlink_to(mount / TITLE)
        single = mount / 'Single Audio.mp4'
        subprocess.run(['ffmpeg', '-nostdin', '-loglevel', 'error', '-i', str(mount / TITLE),
                        '-map', '0:v', '-map', '0:a:0', '-c', 'copy', str(single)], check=True)
        app.stop()
        app.env['LUNE_NAS_ROOT'] = str(mount)
        app.start()
        app.login().close()
        client = app.client
        plugins = '/api/plugins?' + urlencode({'expectedUser': app.owner})
        client.json(plugins, method='PUT', data={'id': 'nas-library', 'enabled': True})
        client.json(plugins, method='PUT', data={'id': 'douban-catalog', 'enabled': False})
        source = client.json('/api/nas/admin/sources', method='POST', data={
            'name': 'Cinema', 'kind': 'mount', 'address': '.',
        })['id']
        client.json(f'/api/nas/admin/sources/{source}/scan', method='POST')
        search = urlencode({'source': source})
        items = client.json(f'/api/nas/items?{search}')['items']
        item, = (row for row in items if row['name'] == TITLE)
        show, = (row for row in items if row['name'] == series.name)
        assert show['series']['count'] == 27, show
        detail = client.json(f"/api/nas/items/{show['id']}?{search}")
        episodes = detail['series']['episodes']
        assert [episode['number'] for episode in episodes] == list(range(1, 28)), episodes
        with Client(client.origin).open(f"/api/nas/items/{show['id']}?{search}", status=401):
            pass
        base = f"/api/nas/items/{item['id']}"
        probe = f'{base}/audio-tracks?{search}'
        with Client(client.origin).open(probe, status=401):
            pass
        tracks = client.json(probe)
        assert [track['tags']['language'] for track in tracks] == ['eng', 'jpn'], tracks
        for track, start, expected in [(tracks[0], 7, 440), (tracks[1], 0, 660), (tracks[1], 7, 880)]:
            request = f"{base}/audio?{search}&track={track['index']}&start={start}"
            with client.open(request) as response:
                assert response.headers['Content-Type'] == 'audio/mpeg'
                header = response.peek(2)[:2]
                assert header[0] == 0xff and header[1] & 0xe0 == 0xe0, header
                actual = frequency(response)
            assert abs(actual - expected) < 4, (actual, expected)
        print('PASS  authenticated track probe and FFmpeg extraction after a seek', flush=True)

        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            context = browser.new_context(base_url=client.origin, locale='en-US', service_workers='block')
            context.add_cookies([{'name': c.name, 'value': c.value, 'url': client.origin} for c in client.cookies])
            page = context.new_page()
            page.add_init_script('''
                const AudioElement = window.Audio;
                window.nasTestAudio = [];
                window.Audio = new Proxy(AudioElement, {
                    construct(Audio, args) {
                        const element = Reflect.construct(Audio, args);
                        window.nasTestAudio.push(element);
                        return element;
                    },
                });
            ''')
            errors = []
            requests = []
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.on('request', lambda request: requests.append(request.url)
                    if urlsplit(request.url).path == f'{base}/audio' else None)
            page.goto('/')
            expect(page.get_by_role('link', name='Local library', exact=True).first).to_be_visible()
            expect(page.locator('.library-destinations a[href="/nas"]')).to_have_count(0)
            page.goto('/plugins')
            expect(page.locator('.plugin-row').get_by_text('Local library', exact=True)).to_be_visible()
            page.goto(f'/nas?{search}')
            expect(page.get_by_role('heading', name='Local library', exact=True)).to_be_visible()
            page.get_by_role('button', name=re.compile(r'NAS audio fixture')).click()
            expect(page).to_have_url(re.compile(r'/nas/play\?'))
            assert len(context.pages) == 1
            expect(page.locator('dialog.identity-dialog')).to_have_count(0)
            video = page.locator('video')
            video.wait_for()
            audio_button = page.get_by_role('button', name=re.compile(r'^(Audio track|音轨)$'))
            audio_button.click()
            select = page.get_by_role('combobox', name=re.compile(r'^(Audio track|音轨)$'))
            expect(select).to_be_enabled()
            choose = str(tracks[1]['index'])
            select.select_option(choose)
            play_button = page.locator('.art-control-playAndPause')
            play_button.click()
            page.wait_for_function('nasTestAudio.at(-1)?.currentTime > 0.2')
            assert parse_qs(urlsplit(requests[-1]).query)['track'] == [choose], requests

            video.evaluate('video => { video.currentTime = 8; }')
            page.wait_for_function('''() => {
                const audio = nasTestAudio.at(-1);
                const video = document.querySelector('video');
                const start = Number(new URL(audio.currentSrc).searchParams.get('start'));
                return start >= 8 && !audio.paused && audio.currentTime > 0.2
                    && Math.abs(start + audio.currentTime - video.currentTime) < 0.4;
            }''')
            play_button.click()
            page.wait_for_function('document.querySelector("video").paused && nasTestAudio.at(-1).paused')
            play_button.click()
            page.wait_for_function('!document.querySelector("video").paused && !nasTestAudio.at(-1).paused')
            fullscreen = page.get_by_role('button', name=re.compile(r'^(Web fullscreen|网页全屏)$'))
            fullscreen.click()
            expect(fullscreen).to_have_attribute('aria-pressed', 'true')
            audio_button.click()
            select.focus()
            assert page.evaluate('!!document.activeElement?.closest("[data-web-fullscreen]")')
            select.select_option('original')
            page.wait_for_function('nasTestAudio.at(-1).paused && !nasTestAudio.at(-1).getAttribute("src")')
            assert not video.evaluate('video => video.paused'), 'returning to original interrupted playback'
            page.route(f'**{base}/audio?*', lambda route: route.fulfill(status=502, body='fixture failure'))
            select.select_option(choose)
            expect(select).to_have_value('original')
            expect(page.get_by_text(re.compile(r'^(Could not switch tracks|音轨切换失败)'))).to_be_visible()
            fullscreen.click()
            page.get_by_role('link', name='Back to local library').click()
            expect(page).to_have_url(f'{client.origin}/nas?{search}')
            page.get_by_role('button', name=re.compile('Harbor Stories', re.I)).click()
            expect(page.get_by_role('heading', name='Harbor Stories')).to_be_visible()
            expect(page.get_by_role('button', name='Episode 1', exact=True)).to_have_attribute('aria-current', 'true')
            page.get_by_role('combobox', name='Episode range').select_option('1')
            page.get_by_role('button', name='Episode 26', exact=True).click()
            expect(page.get_by_role('button', name='Episode 26', exact=True)).to_have_attribute('aria-current', 'true')
            assert parse_qs(urlsplit(page.url).query)['ep'] == [episodes[25]['id']], page.url
            expect(page.locator('video')).to_have_attribute('src', re.compile(episodes[25]['id']))
            page.reload()
            expect(page.get_by_role('button', name='Episode 26', exact=True)).to_have_attribute('aria-current', 'true')
            page.get_by_role('link', name='Back to local library').click()
            single_id, = (row['id'] for row in items if row['name'] == single.name)
            with page.expect_response(lambda response: f'/items/{single_id}/audio-tracks' in response.url) as single_probe:
                page.get_by_role('button', name=re.compile('Single Audio', re.I)).click()
            assert len(single_probe.value.json()) == 1
            page.wait_for_function('document.querySelector("video")?.readyState > 0')
            expect(audio_button).to_have_count(0)
            assert not errors, errors
            print('PASS  Same-page NAS playback, a reloadable episode link, and toolbar audio only for multiple tracks', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        run(arguments(__doc__, browser=True), driver)
