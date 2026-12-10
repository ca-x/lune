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


def session(browser, origin, clip, hold_episode=None, locale="en-US"):
    ctx = browser.new_context(locale=locale, service_workers="block")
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

    def serve_api(route):
        url = urlsplit(route.request.url)
        requested_source = parse_qs(url.query).get("source", [None])[0]
        values = {
            "/api/session": {"username": "browser-test", "role": "user"},
            "/api/server-config": {"SiteName": "Lune", "FluidSearch": False},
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
                "episodes": [f"/clip-{i}.mp4" for i in range(1, 4)],
            },
            "/api/player-tools/capabilities": {"danmu": True, "download": True},
            "/api/skipconfigs": {"config": {"title": "Restored without segments"}},
        }
        if url.path == "/api/episode-skip-config":
            episode_id = parse_qs(url.query)["id"][0]
            values[url.path] = (
                {"segments": [{"type": "opening", "start": 0, "end": 6}]}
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
    scroll = page.evaluate("window.scrollY")
    key("Space")
    page.wait_for_function('!document.querySelector("video").paused')
    key("Space")
    page.wait_for_function('document.querySelector("video").paused')
    assert page.evaluate("window.scrollY") == scroll
    position = video.evaluate("v => v.currentTime")
    key("ArrowRight")
    assert abs(video.evaluate("v => v.currentTime") - position - 10) < 0.1
    key("ArrowLeft")
    assert abs(video.evaluate("v => v.currentTime") - position) < 0.1
    key("ArrowDown")
    assert abs(video.evaluate("v => v.volume") - 0.9) < 0.001
    key("ArrowUp")
    assert video.evaluate("v => v.volume") == 1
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


def search_return(browser, origin, clip, zh=False):
    ctx, page, video, errors = session(browser, origin, clip, locale="zh-CN" if zh else "en-US")
    search = "/search?q=Keyboard&source=local"
    page.goto(origin + search)
    card = page.locator('a.film-card[href="/play?source=local&id=1"]')
    card.scroll_into_view_if_needed()
    card.focus()
    scroll, key, idx = page.evaluate("[scrollY, history.state.key, history.state.idx]")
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
    assert abs(page.evaluate("scrollY") - scroll) < 2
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
        search_return(browser, origin, clip)
        search_return(browser, origin, clip, zh=True)
        browser.close()
    print("Passed shortcuts, focus, restored presets, episodes, source switching and search POP.")
