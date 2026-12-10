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
        item, = client.json(f'/api/nas/items?{search}')['items']
        assert item['name'] == TITLE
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
            page.goto(f'/nas?{search}')
            page.get_by_role('button', name=re.compile(r'NAS audio fixture')).click()
            video = page.locator('video')
            video.wait_for()
            select = page.get_by_label(re.compile(r'^(Audio track|音轨)$'))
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
            select.focus()
            assert page.evaluate('!!document.activeElement?.closest("[data-web-fullscreen]")')
            select.select_option('original')
            page.wait_for_function('nasTestAudio.at(-1).paused && !nasTestAudio.at(-1).getAttribute("src")')
            assert not video.evaluate('video => video.paused'), 'returning to original interrupted playback'
            page.route(f'**{base}/audio?*', lambda route: route.fulfill(status=502, body='fixture failure'))
            select.select_option(choose)
            expect(select).to_have_value('original')
            expect(page.get_by_text(re.compile(r'^(Could not switch tracks|音轨切换失败)'))).to_be_visible()
            assert not errors, errors
            print('PASS  Chromium alternate audio, seek alignment, pause/resume, fullscreen, and fallback', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        run(arguments(__doc__, browser=True), driver)
