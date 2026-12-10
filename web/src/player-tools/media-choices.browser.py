"""Verify HLS quality, alternate audio, WebVTT, and browser captions in the Lune player.

uv run --with playwright python web/src/player-tools/media-choices.browser.py BINARY --dist DIST --chromium CHROME
"""

import argparse
import json
import runpy
import subprocess
import time
from pathlib import Path
from threading import Event
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).with_name("aggregate.browser.py")))


class Streams(shared["FixtureHandler"]):
    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/cms/variants":
            root = self.server.origin + "/media/"
            title = {
                "vod_id": 71,
                "vod_name": shared["TITLE"],
                "vod_year": "2026",
                "vod_play_url": f"01${root}variants.m3u8#02${root}film.mp4",
            }
            self.reply(json.dumps({"list": [title], "page": 1, "pagecount": 1}).encode(), "application/json")
        elif path in {
            "/media/variants.m3u8", "/media/subtitles.m3u8", "/media/sharp.m3u8",
        } or path.startswith("/media/sound-") or (path.startswith("/media/sharp-") and path.endswith(".ts")):
            self.media(self.server.media_dir / Path(path).name)
            if path.startswith("/media/sound-fr-"):
                self.server.french_audio_requested.set()
        elif path == "/media/english.vtt":
            self.reply(b"WEBVTT\n\n00:00:00.000 --> 00:00:12.000\nEnglish fixture subtitle\n", "text/vtt")
        else:
            super().do_GET()


def selection_media(base):
    subprocess.run(
        [
            "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=160x90:r=24",
            "-t", "12", "-c:v", "libx264", "-g", "24", "-threads", "1", "film.mp4",
        ],
        cwd=base,
        check=True,
    )
    subprocess.run(
        [
            "ffmpeg", "-v", "error", "-i", "film.mp4", "-c", "copy",
            "-hls_time", "1", "-hls_list_size", "0", "-hls_segment_filename", "part%d.ts", "live.m3u8",
        ],
        cwd=base,
        check=True,
    )
    subprocess.run(
        [
            "ffmpeg", "-v", "error", "-i", str(base / "film.mp4"),
            "-vf", "scale=320:180", "-c:v", "libx264", "-g", "24", "-threads", "1",
            "-hls_time", "1", "-hls_list_size", "0",
            "-hls_segment_filename", str(base / "sharp-%d.ts"), str(base / "sharp.m3u8"),
        ],
        check=True,
    )
    for language, frequency in [("en", 440), ("fr", 880)]:
        subprocess.run([
            "ffmpeg", "-v", "error", "-f", "lavfi", "-i", f"sine=frequency={frequency}",
            "-t", "12", "-c:a", "aac", "-hls_time", "1", "-hls_list_size", "0",
            "-hls_segment_filename", f"sound-{language}-%d.ts", f"sound-{language}.m3u8",
        ], cwd=base, check=True)
    (base / "variants.m3u8").write_text(
        '#EXTM3U\n#EXT-X-VERSION:3\n'
        '#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="sound",NAME="English",LANGUAGE="en",'
        'DEFAULT=YES,AUTOSELECT=YES,URI="sound-en.m3u8"\n'
        '#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="sound",NAME="French",LANGUAGE="fr",'
        'DEFAULT=NO,AUTOSELECT=YES,URI="sound-fr.m3u8"\n'
        '#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="text",NAME="English",LANGUAGE="en",'
        'DEFAULT=NO,AUTOSELECT=NO,URI="subtitles.m3u8"\n'
        '#EXT-X-STREAM-INF:BANDWIDTH=340000,RESOLUTION=160x90,AUDIO="sound",SUBTITLES="text"\n'
        'live.m3u8\n'
        '#EXT-X-STREAM-INF:BANDWIDTH=1060000,RESOLUTION=320x180,AUDIO="sound",SUBTITLES="text"\n'
        'sharp.m3u8\n'
    )
    (base / "subtitles.m3u8").write_text(
        "#EXTM3U\n#EXT-X-TARGETDURATION:12\n#EXTINF:12,\nenglish.vtt\n#EXT-X-ENDLIST\n"
    )


def media_choices(app, browser, opts, french_audio_requested):
    ctx, page, errors, _ = shared["launch"](app, browser, opts, "en-US", 1280)
    ctx.grant_permissions(["local-network-access"], origin=app.client.origin)
    try:
        page.goto(app.client.origin + "/play?source=variants&id=71&episode=1")
        video = page.locator("video")
        video.press("Space")
        shared["frames"](page)
        page.locator(".art-video-player").hover()
        audio = page.get_by_role("button", name="Audio track", exact=True)
        choices = page.get_by_role("combobox", name="Audio track", exact=True)
        audio.click()
        expect(choices).to_be_focused()
        expect(choices.locator("option")).to_have_text(["English · en", "French · fr"])
        expect(choices).to_have_value("0")
        assert not french_audio_requested.is_set(), "alternate segments loaded before selecting French"
        choices.select_option("1")
        deadline = time.monotonic() + 8
        while not french_audio_requested.is_set() and time.monotonic() < deadline:
            # The independently built frontend intercepts relay requests through Playwright.
            page.wait_for_timeout(50)
        assert french_audio_requested.is_set(), "the HLS switch did not request an alternate audio segment"
        expect(choices).to_have_value("1")
        page.keyboard.press("Escape")
        expect(audio).to_be_focused()
        expect(choices).to_be_hidden()
        settings = page.get_by_role("button", name="Playback and buffering", exact=True)
        settings.click()
        quality = page.get_by_role("combobox", name="Video quality", exact=True)
        subtitles = page.get_by_role("combobox", name="Subtitles", exact=True)
        expect(quality).to_have_value("-1")
        expect(quality.locator("option")).to_have_text(["Automatic", "90p", "180p"])
        expect(subtitles).to_have_value("off")
        expect(subtitles.locator("option")).to_have_text(["Off", "English · en"])
        subtitles.select_option(label="English · en")
        page.wait_for_function("""() => Array.from(document.querySelector('video').textTracks)
            .some(t => t.mode === 'showing' && Array.from(t.cues || [])
                .some(c => c.text === 'English fixture subtitle'))""")
        subtitles.select_option("off")
        page.wait_for_function("""() => Array.from(document.querySelector('video').textTracks)
            .every(t => t.label !== 'English' || t.mode === 'disabled')""")
        height = 90 if video.evaluate("v => v.videoHeight") == 180 else 180
        quality.select_option(label=f"{height}p")
        page.wait_for_function("height => document.querySelector('video').videoHeight === height", arg=height)
        assert video.evaluate("v => !v.paused")
        quality.select_option(label="Automatic")
        expect(quality).to_have_value("-1")

        page.get_by_role("button", name="Next episode 02").click()
        page.wait_for_function("new URLSearchParams(location.search).get('episode') === '2'")
        page.wait_for_function("""() => {
            const video = document.querySelector('video');
            return video?.readyState >= 2 && !video.currentSrc.startsWith('blob:');
        }""")
        if settings.get_attribute("aria-expanded") != "true":
            page.locator(".art-video-player").hover()
            settings.click()
        expect(quality).to_have_count(0)
        expect(subtitles).to_have_count(0)
        expect(audio).to_have_count(0)
        video.evaluate("""video => {
            const danmu = document.createElement('track');
            danmu.kind = 'captions';
            danmu.label = 'Danmu';
            danmu.setAttribute('data-lune-danmu', '');
            video.append(danmu);
            danmu.track.mode = 'showing';
            const chapter = video.addTextTrack('chapters', 'Chapters');
            chapter.mode = 'hidden';
            const captions = video.addTextTrack('captions', 'Native captions', 'en');
            captions.mode = 'showing';
        }""")
        expect(subtitles.locator("option")).to_have_text(["Off", "Native captions · en"])
        expect(subtitles).to_have_value("native:0")
        track_modes = "v => Object.fromEntries(Array.from(v.textTracks, t => [t.label, t.mode]))"
        initial_modes = video.evaluate(track_modes)
        subtitles.select_option("off")
        assert video.evaluate(track_modes) == {**initial_modes, "Native captions": "disabled"}
        subtitles.select_option(label="Native captions · en")
        assert video.evaluate(track_modes) == initial_modes
        assert not errors, errors
        print("PASS multivariant HLS switches audio and quality, renders WebVTT and restores defaults; MP4 only shows available choices", flush=True)
    finally:
        ctx.close()


def touch_fullscreen_audio(app, browser, opts):
    context = browser.new_context(
        locale="en-US", viewport={"width": 390, "height": 844},
        is_mobile=True, has_touch=True, service_workers="block",
    )
    origin = app.client.origin
    context.add_cookies([{"name": c.name, "value": c.value, "url": origin} for c in app.client.cookies])
    context.grant_permissions(["local-network-access"], origin=origin)
    shared["private_assets"](context, origin, opts.dist)
    try:
        page = context.new_page()
        page.goto(origin + "/play?source=variants&id=71&episode=1")
        video = page.locator("video")
        video.press("Space")
        shared["frames"](page)
        video.tap()
        fullscreen = page.get_by_role("button", name="Web fullscreen", exact=True)
        fullscreen.tap()
        expect(fullscreen).to_have_attribute("aria-pressed", "true")
        audio = page.get_by_role("button", name="Audio track", exact=True)
        audio.tap()
        choices = page.get_by_role("combobox", name="Audio track", exact=True)
        expect(choices).to_be_visible()
        bounds = choices.bounding_box()
        assert bounds and bounds["height"] >= 44 and 0 <= bounds["x"] <= 390 - bounds["width"], bounds
        choices.select_option("1")
        expect(choices).to_have_value("1")
        print("PASS 390px touch web fullscreen has a visible 44px audio picker", flush=True)
    finally:
        context.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--chromium", type=Path)
    options = parser.parse_args()
    with shared["setup"](options.binary.resolve()) as (app, upstream), sync_playwright() as pw:
        upstream.RequestHandlerClass = Streams
        upstream.french_audio_requested = Event()
        selection_media(upstream.media_dir)
        app.login().close()
        cfg = upstream.config()
        cfg["api_site"] = {"variants": {"name": "Variants", "api": upstream.origin + "/cms/variants"}}
        app.client.json(shared["CONFIG"], method="PUT", data=cfg)
        browser = pw.chromium.launch(executable_path=options.chromium)
        try:
            media_choices(app, browser, options, upstream.french_audio_requested)
            touch_fullscreen_audio(app, browser, options)
        finally:
            browser.close()
