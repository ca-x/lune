"""Run against a local built Lune site or Vite, in an isolated browser context.

uv run --with playwright python playback.browser.py http://localhost:5173
Set CHROME_BIN to use an installed Chromium. FFmpeg generates a local sample.
"""

import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright


def make_clip(path):
    subprocess.run(
        [
            "ffmpeg",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=160x90:r=2",
            "-t",
            "90",
            "-c:v",
            "libx264",
            "-movflags",
            "+faststart",
            str(path),
        ],
        check=True,
    )
    return path.read_bytes()


def session(browser, origin, clip, hold_episode=None, locale="en-US", site_defaults=None, view_preferences=None,
            context_options=None, init_script=None, detail_patch=None, watch_together=False, manual_intro=False):
    ctx = browser.new_context(locale=locale, service_workers="block", **(context_options or {}))
    if init_script:
        ctx.add_init_script(init_script)
    page = ctx.new_page()
    page.set_default_timeout(5000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    # Put the playable title well below the fold so returning via POP can be
    # distinguished from re-creating the same search URL at the top.
    films = [
        {"source": "local", "id": str(n), "source_name": "Fixture", "title": f"Result {n}"}
        for n in range(40, 0, -1)
    ]
    films[-1]["title"] = "Keyboard fixture"
    films.append({**films[-1], "source": "archive", "source_name": "Archive"})
    if view_preferences is None:
        view_preferences = {"catalogView": None, "playerView": None}
    series = {}

    def serve_api(route):
        url = urlsplit(route.request.url)
        requested_source = parse_qs(url.query).get("source", [None])[0]
        values = {
            "/api/session": {"username": "browser-test", "role": "user"},
            "/api/server-config": {"SiteName": "Lune", "FluidSearch": False, "viewDefaults": site_defaults},
            "/api/plugins": {"plugins": [{"id": "cms:local", "kind":"playback", "name":"Fixture", "enabled":True}, {"id":"cms:archive", "kind":"playback", "name":"Archive", "enabled":True}, {"id":"smart-source", "kind":"tool", "enabled":True}]},
            "/api/sources": [{"key": "local", "name": "Fixture"}, {"key": "archive", "name": "Archive"}],
            "/api/search": {"results": [f for f in films if not requested_source or f["source"] == requested_source]},
            "/api/searchhistory": [],
            "/api/detail": {
                "source": parse_qs(url.query).get("source", ["local"])[0],
                "source_name": "Archive" if "source=archive" in url.query else "Fixture",
                "episodes_titles": ["01", "02", "03"],
                "id": "1",
                "title": "Keyboard fixture",
                "desc": "Playback layout test description.",
                "episodes": [f"/clip-{i}.mp4" for i in range(1, 4)],
            },
            "/api/player-tools/capabilities": {"danmu": True, "download": True},
            "/api/skipconfigs": {"config": {"title": "Restored without segments"}},
            "/api/video-cache": {"jobs": []},
            "/api/user/view-preferences": view_preferences,
            "/api/tracking": {"series": series, "releases": {}, "notifications": {}},
        }
        if url.path == "/api/tracking/series":
            fields = parse_qs(url.query)
            assert fields.get("expectedUser") == ["browser-test"]
            key = fields["key"][0]
            assert key == "local+1"
            if route.request.method == "PUT":
                assert not route.request.post_data
                series[key] = {"title": values["/api/detail"]["title"], "episodes": 3}
            elif route.request.method == "DELETE":
                del series[key]
            else:
                raise AssertionError(route.request.method)
            values[url.path] = {"success": True}
        if url.path == "/api/detail" and detail_patch:
            values[url.path].update(detail_patch)
        if url.path == "/api/plugins" and watch_together:
            values[url.path]["plugins"].append({"id": "watch-together", "kind": "tool", "enabled": True})
        if url.path == "/api/user/view-preferences":
            assert parse_qs(url.query).get("expectedUser") == ["browser-test"]
            if route.request.method == "PATCH":
                change = route.request.post_data_json
                view_preferences[change["setting"]] = change["mode"]
        if url.path == "/api/episode-skip-config":
            episode_id = parse_qs(url.query)["id"][0]
            segments = [{"type": "opening", "start": 0, "end": 6, "autoSkip": not manual_intro}]
            if manual_intro:
                segments.append({"type": "ending", "start": 70, "end": 90, "autoSkip": False})
            values[url.path] = (
                {"segments": segments}
                if episode_id == "1"
                else {"title": "Old episode"}
            )
        route.fulfill(json=values.get(url.path, {}))

    held_requests = []

    def serve_media(route):
        if route.request.url.endswith(f"/clip-{hold_episode}.mp4"):
            # Keep metadata pending so the initial link still carries its seek.
            held_requests.append(route)
            return
        # The other episode is mounting. Release the deliberately stalled
        # request so Playwright can finish its route handler before teardown.
        while held_requests:
            held_requests.pop().abort()
        header = route.request.headers.get("range")
        start = int(header.split("=")[1].split("-")[0]) if header else 0
        headers = {"Accept-Ranges": "bytes"}
        if header:
            headers["Content-Range"] = f"bytes {start}-{len(clip) - 1}/{len(clip)}"
        route.fulfill(
            status=206 if header else 200,
            headers=headers,
            content_type="video/mp4",
            body=clip[start:],
        )

    ctx.route("**/api/**", serve_api)
    ctx.route("**/clip-*.mp4", serve_media)
    legacy = (
        "" if not hold_episode else f"&index={hold_episode - 1}&t=39&time=55&tag=kept"
    )
    page.goto(f"{origin}/play?source=local&id=1{legacy}", wait_until="domcontentloaded")
    video = page.locator("video[tabindex]")
    expect(video).to_be_visible()
    return ctx, page, video, errors


def page_shortcuts(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip)
    key = page.keyboard.press
    page.wait_for_function('document.querySelector("video").seekable.length > 0')
    # The restored series and episode records have no segments. The older
    # collection still has a valid opening and should populate both scopes.
    page.get_by_role("button", name="Intro & outro", exact=True).click()
    intro = page.get_by_label("Intro (seconds)")
    expect(intro).to_have_value("6")
    scope = page.get_by_role("combobox", name="Apply to", exact=True)
    scope.select_option("episode")
    expect(intro).to_have_value("6")
    expect(
        page.get_by_text("This episode follows the series settings.")
    ).to_be_visible()
    scope.focus()
    scope.press("ArrowUp")
    expect(scope).to_have_value("series")
    title = page.get_by_role("heading", name="Keyboard fixture")
    title.click()
    assert page.evaluate("document.activeElement.matches('main#content, body')")
    video.evaluate("v => { v.currentTime = 20; v.pause() }")
    page.wait_for_function('!document.querySelector("video").seeking')
    scroll = page.locator(".workspace-scroll").evaluate("el => el.scrollTop")
    key("Space")
    page.wait_for_function('!document.querySelector("video").paused')
    key("Space")
    page.wait_for_function('document.querySelector("video").paused')
    assert page.locator(".workspace-scroll").evaluate("el => el.scrollTop") == scroll
    position = video.evaluate("v => v.currentTime")
    key("ArrowRight")
    assert abs(video.evaluate("v => v.currentTime") - position - 5) < 0.1
    key("ArrowLeft")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    key("l")
    assert abs(video.evaluate("v => v.currentTime") - position - 10) < 0.1
    key("j")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    key("5")
    assert video.evaluate("v => Math.abs(v.currentTime - v.duration / 2) < 0.1")
    key("0")
    assert video.evaluate("v => v.currentTime < 0.1")
    video.evaluate("(v, position) => { v.currentTime = position; }", position)
    key("ArrowDown")
    assert abs(video.evaluate("v => v.volume") - 0.9) < 0.001
    key("ArrowUp")
    assert video.evaluate("v => v.volume") == 1
    volume = page.locator(".art-control-volume")
    video.evaluate("v => { v.volume = 0.5; v.muted = true; }")
    volume.hover()
    wheel_position = page.evaluate("document.querySelector('.workspace-scroll')?.scrollTop || scrollY")
    page.mouse.wheel(0, -120)
    expect(video).to_have_js_property("volume", 0.55)
    expect(video).to_have_js_property("muted", False)
    page.mouse.wheel(0, 120)
    expect(video).to_have_js_property("volume", 0.5)
    assert page.evaluate("document.querySelector('.workspace-scroll')?.scrollTop || scrollY") == wheel_position
    title.hover()
    page.mouse.wheel(0, 120)
    page.wait_for_function("(document.querySelector('.workspace-scroll')?.scrollTop || scrollY) > 0")
    expect(video).to_have_js_property("volume", 0.5)
    title.click()
    key("f")
    page.wait_for_function(
        'document.fullscreenElement === document.querySelector(".cinema-stage")'
    )
    key("f")
    page.wait_for_function("!document.fullscreenElement")

    title.dblclick()
    assert page.evaluate("getSelection().toString().length > 0")
    key("f")
    key("Space")
    key("ArrowRight")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    assert video.evaluate("v => v.paused && !document.fullscreenElement")
    page.get_by_role("button", name="Danmu", exact=True).click()
    box = page.get_by_role("searchbox")
    box.fill("f")
    box.press("Space")
    box.press("ArrowLeft")
    box.press("f")
    expect(box).to_have_value("ff ")
    assert video.evaluate("v => v.paused && !document.fullscreenElement")

    page.get_by_role("button", name="Switch source").click()
    expect(page.get_by_role("dialog")).to_be_visible()
    key("f")
    key("ArrowRight")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    assert not page.evaluate("!!document.fullscreenElement")
    key("Escape")
    expect(page.get_by_role("dialog")).to_have_count(0)
    # A native manual popover can open while focus remains on the page.
    title.click()
    page.evaluate("""() => {const p = document.createElement('div'); p.popover = 'manual';
      p.textContent = 'Open popover'; document.body.append(p); p.showPopover()}""")
    assert page.evaluate("document.activeElement.matches('main#content, body')")
    key("f")
    key("Space")
    assert video.evaluate("v => v.paused && !document.fullscreenElement")
    page.evaluate("document.querySelector('[popover]').remove()")

    playback = page.get_by_role("button", name="Playback and buffering", exact=True)
    playback.focus()
    key("Space")
    expect(playback).to_have_attribute("aria-expanded", "true")
    slider = page.locator('.art-lune-panel input[type="range"]')
    slider.focus()
    key("Home")
    key("ArrowRight")
    expect(page.get_by_role("button", name="Forward 4 s")).to_be_visible()
    assert video.evaluate("v => v.paused")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    video.focus()
    key("ArrowRight")
    assert abs(video.evaluate("v => v.currentTime") - position - 4) < 0.1
    # The player exposes its timeline and play button to keyboard users.
    key("Tab")
    expect(page.get_by_role("slider", name="Playback position", exact=True)).to_be_focused()
    page.get_by_role("button", name="Play", exact=True).focus()
    key("Space")
    page.wait_for_function('!document.querySelector("video").paused')
    assert not errors, errors
    ctx.close()


def change_episode(browser, origin, clip, start, key, end):
    ctx, page, video, errors = session(browser, origin, clip, hold_episode=start)
    video.focus()
    assert "time=55" in page.url
    page.keyboard.press(key)
    page.wait_for_url(f"**episode={end}")
    assert parse_qs(urlsplit(page.url).query) == {
        "source": ["local"],
        "id": ["1"],
        "tag": ["kept"],
        "episode": [str(end)],
    }
    page.wait_for_function('document.querySelector("video").readyState >= 2')
    assert video.evaluate("v => v.currentTime") == 0
    assert not errors, errors
    ctx.close()


def appearance_layouts(browser, origin, clip):
    saved = {"catalogView": None, "playerView": None}
    ctx, page, video, errors = session(browser, origin, clip, view_preferences=saved)
    toggle = page.get_by_role("button", name="Compact playback", exact=True)
    expect(toggle).to_have_attribute("aria-pressed", "false")
    page.wait_for_function('document.querySelector("video").seekable.length > 0')
    video.evaluate("v => { window.layoutTestVideo = v; v.currentTime = 20; v.pause(); }")
    page.wait_for_function('!document.querySelector("video").seeking')
    toggle.press("Space")
    expect(toggle).to_have_attribute("aria-pressed", "true")
    assert video.evaluate("v => v === window.layoutTestVideo && v.paused && Math.abs(v.currentTime - 20) < 0.2")
    description = page.get_by_text("Playback layout test description.")
    expect(description).to_be_hidden()
    page.locator(".cinema-about summary").press("Enter")
    expect(description).to_be_visible()
    expect(page.get_by_role("button", name="Episode 2", exact=True)).to_be_visible()

    page.goto(f"{origin}/search?q=Keyboard&source=local")
    posters = page.get_by_role("button", name="Poster wall", exact=True)
    expect(posters).to_have_attribute("aria-pressed", "false")
    grid = page.locator(".search-results .poster-grid").first
    before = grid.evaluate("grid => getComputedStyle(grid).gridTemplateColumns")
    posters.press("Space")
    expect(posters).to_have_attribute("aria-pressed", "true")
    assert grid.evaluate("grid => getComputedStyle(grid).gridTemplateColumns") != before
    page.reload()
    expect(posters).to_have_attribute("aria-pressed", "true")

    page.goto(f"{origin}/play?source=local&id=1")
    expect(toggle).to_have_attribute("aria-pressed", "true")
    toggle.click()
    expect(description).to_be_visible()
    assert saved == {"catalogView": "posters", "playerView": "standard"}
    assert not errors, errors
    ctx.close()

    ctx, page, _, errors = session(browser, origin, clip, site_defaults={"catalogView": "standard", "playerView": "compact"}, view_preferences=saved)
    expect(page.get_by_role("button", name="Compact playback", exact=True)).to_have_attribute("aria-pressed", "false")
    page.get_by_role("button", name="Account menu", exact=True).click()
    page.get_by_role("button", name="Appearance", exact=True).click()
    layout = page.get_by_role("group", name="Player layout", exact=True)
    expect(layout.get_by_role("radio", name="Standard", exact=True)).to_be_checked()
    layout.get_by_role("radio", name="Follow site", exact=True).press("Space")
    expect(layout.get_by_role("radio", name="Follow site", exact=True)).to_be_checked()
    assert saved == {"catalogView": "posters", "playerView": None}
    page.keyboard.press("Escape")
    expect(page.get_by_role("button", name="Compact playback", exact=True)).to_have_attribute("aria-pressed", "true")
    assert not errors, errors
    ctx.close()


def lazycat_device_levels(browser, origin, clip):
    bridge = """
        window.levelCalls = [];
        window.nativeVolume = .42;
        window.nativeBrightness = .35;
        window.webkit = {messageHandlers: {
          GetDeviceVolume: {postMessage: async () => {
            levelCalls.push(['read volume']);
            return nativeVolume;
          }},
          SetDeviceVolume: {postMessage: ({params: [next]}) => {
            levelCalls.push(['write volume', next]);
            nativeVolume = next;
          }},
          GetScreenBrightness: {postMessage: ({funcUniqueID}) => {
            levelCalls.push(['read brightness']);
            setTimeout(() => window.lzcAppSdk_sendCallBackFunc(funcUniqueID, nativeBrightness), 0);
          }},
          SetScreenBrightness: {postMessage: async ({params: [next]}) => {
            levelCalls.push(['write brightness', next]);
            throw new Error('Host rejected brightness change');
          }},
        }};
    """
    for suffix in ("Lazycat_103", "Lazycat_101", ""):
        ctx, page, video, errors = session(browser, origin, clip, context_options={
            "user_agent": f"Mozilla/5.0 {suffix}", "is_mobile": True, "has_touch": True,
            "viewport": {"width": 390, "height": 844},
        }, init_script=bridge)
        assert page.evaluate("levelCalls") == []
        settings = page.get_by_role("button", name="Player settings", exact=True)
        settings.click()
        picture = page.get_by_role("region", name="Picture and sound", exact=True)
        expect(picture).to_be_visible()
        volume = picture.get_by_role("group", name="System volume", exact=True)
        brightness = picture.get_by_role("group", name="Screen brightness", exact=True)
        if suffix == "Lazycat_103":
            expect(volume.locator("output")).to_have_text("42%")
            expect(brightness.locator("output")).to_have_text("35%")
            assert sorted(page.evaluate("levelCalls")) == [["read brightness"], ["read volume"]]
            video_volume = video.evaluate("v => v.volume")
            increase = volume.get_by_role("button", name="Increase system volume")
            assert increase.bounding_box()["width"] >= 44
            assert increase.bounding_box()["height"] >= 44
            increase.press("Space")
            expect(volume.locator("output")).to_have_text("47%")
            assert page.evaluate("nativeVolume") == 0.47
            assert video.evaluate("v => v.volume") == video_volume
            brightness.get_by_role("button", name="Decrease screen brightness").click()
            expect(brightness.get_by_role("status").filter(has_text="Could not confirm")).to_be_visible()
            expect(brightness.locator("output")).to_have_text("35%")
            page.get_by_role("button", name="Close settings", exact=True).click()
            page.evaluate("nativeVolume = 1; delete window.webkit.messageHandlers.SetScreenBrightness")
            settings.click()
            expect(volume.locator("output")).to_have_text("100%")
            expect(increase).to_be_disabled()
            expect(brightness).to_have_count(0)
            assert page.evaluate("levelCalls.filter(([name]) => name.startsWith('write'))") == [
                ["write volume", 0.47], ["write brightness", 0.3],
            ]
        else:
            expect(volume).to_have_count(0)
            expect(brightness).to_have_count(0)
            assert page.evaluate("levelCalls") == []
        assert not errors, errors
        ctx.close()


def phone_playback(browser, origin, clip):
    title = "A very long film title stays inside the phone screen"
    detail = {
        "title": title,
        "source_name": "A source with a long display name",
        "episodes": [f"/clip-{n}.mp4" for n in range(1, 31)],
        "episodes_titles": [f"A longer episode title with room to wrap {n}" for n in range(1, 31)],
    }
    ctx, page, video, errors = session(browser, origin, clip, detail_patch=detail, watch_together=True,
                                      context_options={"viewport": {"width": 320, "height": 720},
                                                       "is_mobile": True, "has_touch": True})
    expect(page.get_by_role("heading", name=title, exact=True)).to_be_visible()
    for action in page.get_by_role("navigation", name="Title actions").locator("a, button").all():
        bounds = action.bounding_box()
        assert bounds and bounds["width"] >= 44 and bounds["height"] >= 44
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert page.locator(".cinema-episode-grid").evaluate("grid => getComputedStyle(grid).gridTemplateColumns.split(' ').length") == 1
    switch = page.get_by_role("button", name="Switch source", exact=True)
    switch.click()
    expect(page.get_by_role("dialog")).to_be_visible()
    page.keyboard.press("Escape")
    expect(switch).to_be_focused()

    page.wait_for_function('document.querySelector("video").seekable.length > 0')
    video.evaluate("v => { window.phoneVideo = v; v.pause(); v.currentTime = 15; }")
    page.wait_for_function('!document.querySelector("video").seeking')
    compact = page.get_by_role("button", name="Compact playback", exact=True)
    compact.click()
    expect(compact).to_have_attribute("aria-pressed", "true")
    assert video.evaluate("v => v === window.phoneVideo && v.paused && Math.abs(v.currentTime - 15) < 0.2")
    follow = page.get_by_role("button", name="Follow episodes", exact=True)
    expect(follow).to_have_attribute("aria-pressed", "false")
    follow.press("Enter")
    expect(follow).to_have_attribute("aria-pressed", "true")
    expect(follow).to_have_attribute("aria-disabled", "false")
    expect(follow).to_be_focused()
    follow.press("Space")
    expect(follow).to_have_attribute("aria-pressed", "false")
    assert video.evaluate("v => v === window.phoneVideo && v.paused && Math.abs(v.currentTime - 15) < 0.2")

    page.get_by_role("button", name="Player settings", exact=True).click()
    tabs = page.get_by_role("group", name="Player settings", exact=True)
    for tab in ("Skip", "Downloads", "Comments", "Playback"):
        control = tabs.get_by_role("button", name=tab, exact=True)
        control.click()
        expect(control).to_have_attribute("aria-pressed", "true")
        bounds = control.bounding_box()
        assert bounds and bounds["width"] >= 44 and bounds["height"] >= 44
    page.get_by_role("button", name="Close settings", exact=True).click()

    page.get_by_role("button", name="Next episode 02", exact=True).click()
    page.wait_for_url("**episode=2")
    page.get_by_role("combobox", name="Episode range", exact=True).select_option("1")
    later_episode = page.get_by_role("button", name="Episode 25 · A longer episode title with room to wrap 25", exact=True)
    later_episode.click()
    page.wait_for_url("**episode=25")
    expect(later_episode).to_have_attribute("aria-current", "true")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not errors, errors
    ctx.close()


def episode_prompts(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip, manual_intro=True,
                                      context_options={"viewport": {"width": 390, "height": 750},
                                                       "is_mobile": True, "has_touch": True})
    page.wait_for_function('document.querySelector("video").seekable.length > 0')
    expect(page.locator('.cinema-chapter-mark[data-kind="opening"]')).to_be_visible()
    intro = page.get_by_role("button", name="Skip intro", exact=True)
    bounds = intro.bounding_box()
    assert bounds and bounds["height"] >= 44
    intro.press("Enter")
    expect(video).to_be_focused()
    expect(intro).to_have_count(0)
    assert abs(video.evaluate("v => v.currentTime") - 6) < 0.1
    video.evaluate("v => { v.currentTime = 75; }")
    outro = page.get_by_role("button", name="Skip outro", exact=True)
    expect(outro).to_be_visible()
    outro.press("Enter")
    expect(outro).to_have_count(0)
    assert video.evaluate("v => v.currentTime == v.duration")

    def near_end():
        video.evaluate("v => { v.currentTime = v.duration - 6; return v.play(); }")
        prompt = page.get_by_role("complementary", name="Up next")
        expect(prompt).to_be_visible()
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        return prompt

    prompt = near_end()
    prompt.get_by_role("button", name="Stay here").press("Enter")
    expect(prompt).to_have_count(0)
    expect(video).to_be_focused()
    video.evaluate("v => { v.currentTime = v.duration; }")
    page.wait_for_function('document.querySelector("video").ended')
    expect(page).to_have_url(origin + "/play?source=local&id=1")

    auto_next = page.get_by_role("checkbox", name="Play next episode")
    auto_next.uncheck()
    auto_next.check()
    near_end().get_by_role("button", name="Play now").click()
    page.wait_for_url("**episode=2")
    page.wait_for_function('!document.querySelector("video").paused')
    assert not errors, errors
    ctx.close()


def timeline_and_audio(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip)
    video.evaluate("""v => {
        v.addEventListener('seeking', () => window.seekEvents++);
        window.seekEvents = 0;
    }""")
    page.wait_for_function('document.querySelector("video").seekable.length > 0')
    track = page.get_by_role("slider", name="Playback position")
    track.scroll_into_view_if_needed()
    rect = track.bounding_box()
    x, y, width = rect["x"], rect["y"] + rect["height"] / 2, rect["width"]
    page.mouse.move(x + width * 0.25, y)
    page.mouse.down()
    page.mouse.move(x + width * 0.65, y, steps=10)
    expect(track.locator(".cinema-scrub-preview")).to_be_visible()
    assert page.evaluate("seekEvents") == 0
    page.mouse.up()
    page.wait_for_function("seekEvents === 1")
    expect(track.locator(".cinema-scrub-preview")).to_be_hidden()
    assert abs(video.evaluate("v => v.currentTime / v.duration") - 0.65) < 0.02

    clock = page.get_by_role("button", name="Show remaining time")
    clock.press("Enter")
    remaining = page.get_by_role("button", name="Show elapsed time")
    expect(remaining).to_contain_text("−")

    video.evaluate("""v => {
        v.volume = 0.35;
        window.volumeSamples = [];
        v.addEventListener('volumechange', () => volumeSamples.push(v.volume));
    }""")
    page.wait_for_function("localStorage.getItem('lune.playbackVolume') === '0.35'")
    rect = video.bounding_box()
    x, y = rect["x"] + rect["width"] * 0.25, rect["y"] + rect["height"] * 0.35
    page.mouse.dblclick(rect["x"] + rect["width"] * 0.5, rect["y"] + rect["height"] * 0.5, delay=60)
    page.wait_for_function("document.fullscreenElement !== null")
    assert video.evaluate("v => v.paused")
    video.focus()
    video.press("f")
    page.wait_for_function("document.fullscreenElement === null")
    page.mouse.click(x, y)
    assert video.evaluate("v => v.paused")
    page.wait_for_function("!document.querySelector('video').paused")
    expect(video).to_have_js_property("volume", 0.35)
    assert page.evaluate("volumeSamples.some(volume => volume < 0.35)")
    page.evaluate("volumeSamples.length = 0")
    video.focus()
    video.press("Space")
    expect(video).to_have_js_property("paused", True)
    expect(video).to_have_js_property("volume", 0.35)
    assert page.evaluate("volumeSamples.some(volume => volume < 0.35)")

    video.evaluate("v => { v.muted = true; }")
    page.wait_for_function("localStorage.getItem('lune.playbackMuted') === 'true'")
    page.reload()
    expect(video).to_have_js_property("volume", 0.35)
    expect(video).to_have_js_property("muted", True)
    expect(page.get_by_role("button", name="Show elapsed time")).to_be_visible()
    assert not errors, errors
    ctx.close()


def theater_mode(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip, context_options={"viewport": {"width": 1440, "height": 900}})
    stage = page.locator(".cinema-stage")
    before = stage.bounding_box()["width"]
    video.evaluate("v => { window.theaterVideo = v; v.currentTime = 15; }")
    theater = page.get_by_role("button", name="Theater mode", exact=True)
    theater.click()
    expect(theater).to_have_attribute("aria-pressed", "true")
    assert stage.bounding_box()["width"] > before
    assert video.evaluate("v => v === window.theaterVideo && v.paused && Math.abs(v.currentTime - 15) < 0.2")
    theater.click()
    expect(theater).to_have_attribute("aria-pressed", "false")
    assert stage.bounding_box()["width"] == before
    assert not errors, errors
    ctx.close()


def search_return(browser, origin, clip, zh=False):
    ctx, page, video, errors = session(browser, origin, clip, locale="zh-CN" if zh else "en-US")
    search = "/search?q=Keyboard&source=local"
    page.goto(origin + search)
    card = page.locator('a.film-card[href="/play?source=local&id=1"]')
    card.scroll_into_view_if_needed()
    card.focus()
    scroll, key, idx = page.evaluate("[document.querySelector('.workspace-scroll').scrollTop, history.state.key, history.state.idx]")
    assert scroll > 0
    card.press("Enter")
    back = page.get_by_role("link", name="返回搜索" if zh else "Back to search")
    expect(back).to_have_attribute("href", search)
    next_episode = page.get_by_role("button", name="下一集 02" if zh else "Next episode 02")
    if zh:
        next_episode.press("Enter")
    else:
        next_episode.click()
    expect(page.get_by_role("button", name="第 2 集" if zh else "Episode 2", exact=True)).to_have_attribute("aria-current", "true")
    video.focus()
    video.press("Alt+ArrowRight")
    page.wait_for_url("**episode=3")
    expect(page.get_by_role("button", name="下一集" if zh else "Next episode", exact=False)).to_have_count(0)
    expect(back).to_have_attribute("href", search)
    page.get_by_role("button", name="切换片源" if zh else "Switch source").press("Enter")
    page.get_by_role("dialog").get_by_role("button", name="Archive", exact=False).press("Enter")
    page.wait_for_url("**source=archive&id=1&episode=3")
    expect(back).to_have_attribute("href", search)
    back.press("Enter")
    page.wait_for_url(origin + search)
    expect(card).to_be_focused()
    assert page.evaluate("[history.state.key, history.state.idx]") == [key, idx]
    assert abs(page.locator(".workspace-scroll").evaluate("el => el.scrollTop") - scroll) < 2
    # An external or non-search route in link state never becomes a return link.
    card.press("Enter")
    for path in ["//example.org/search?q=x", "/searching?q=x", "/search?q=x#other"]:
        page.evaluate("path => history.replaceState({...history.state, usr:{searchFrom:path}}, '')", path)
        page.reload()
        expect(page.locator(".cinema-nav .back")).to_have_attribute("href", "/")
    assert not errors, errors
    ctx.close()


if __name__ == "__main__":
    origin = sys.argv[1].rstrip("/")
    with TemporaryDirectory() as directory, sync_playwright() as pw:
        clip = make_clip(Path(directory) / "fixture.mp4")
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        page_shortcuts(browser, origin, clip)
        change_episode(browser, origin, clip, 1, "Alt+ArrowRight", 2)
        change_episode(browser, origin, clip, 2, "Alt+ArrowLeft", 1)
        appearance_layouts(browser, origin, clip)
        lazycat_device_levels(browser, origin, clip)
        phone_playback(browser, origin, clip)
        episode_prompts(browser, origin, clip)
        timeline_and_audio(browser, origin, clip)
        theater_mode(browser, origin, clip)
        search_return(browser, origin, clip)
        search_return(browser, origin, clip, zh=True)
        browser.close()
    print("Passed playback shortcuts, scrubbing, audio, focus, layouts, LazyCat controls, episode prompts, theater mode and search POP.")
