"""Run against local LUNE or Vite with Playwright and FFmpeg installed.

CHROME_BIN=/path/to/chrome uv run --with playwright python child-playback.browser.py http://127.0.0.1:5173
"""

import os
import re
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import Error as BrowserError, expect, sync_playwright


KID, OTHER, ADULT = "fixture+kid", "fixture_other", "fixture_adult"
TIMER = "/api/parental-control/"
RELAY = "/api/media/relay/c.fixture/"
TITLE = "Playback lease fixture"


def milliseconds():
    return time.monotonic_ns() // 1_000_000


def make_media(directory):
    clip = directory / "stream.mp4"
    subprocess.run([
        "ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "color=s=160x90:r=6",
        "-t", "24", "-c:v", "libx264", "-g", "6", "-sc_threshold", "0",
        "-movflags", "+faststart", str(clip),
    ], check=True)
    subprocess.run([
        "ffmpeg", "-loglevel", "error", "-i", str(clip), "-c", "copy", "-hls_time", "1",
        "-hls_list_size", "0", "-hls_segment_filename", str(directory / "part%02d.ts"),
        str(directory / "stream.m3u8"),
    ], check=True)


class Fixture:
    def __init__(self, browser, origin, directory, user=KID, budget=90, action='rest'):
        self.origin = origin
        self.directory = directory
        self.budget = round(budget * 1_000)
        self.action = action
        self.balance = {}
        self.leases = {}
        self.sequence = {}
        self.calls = []
        self.signals = []
        self.errors = []
        self.busy = False
        self.fail_next = 0
        self.delay_signals = False
        self.delay_segments = False
        self.held_signals = []
        self.held_segments = []
        self.context = browser.new_context(locale="en-US", service_workers="block", reduced_motion="reduce")
        self.context.add_init_script("localStorage.setItem('lune.language', 'en')")
        self.sign_in(user)
        self.context.route("**/api/**", self.route)
        self.page = self.new_page()

    def new_page(self):
        page = self.context.new_page()
        page.set_default_timeout(8_000)
        page.on("pageerror", lambda error: self.errors.append(str(error)))
        return page

    def sign_in(self, user):
        self.context.add_cookies([{"name": "lune_fixture", "value": user, "url": self.origin}])

    def remaining(self, user):
        now = milliseconds()
        if user in self.leases:
            player, start, end = self.leases[user]
            through = min(now, end)
            self.balance[user] = max(0, self.balance.get(user, self.budget) - (through - start))
            if now >= end:
                del self.leases[user]
            else:
                self.leases[user] = (player, through, end)
        return self.balance.get(user, self.budget)

    def route(self, route):
        request = route.request
        url = urlsplit(request.url)
        if url.path == "/api/license/site":
            route.fulfill(json={"status": "ok", "currentDomain": url.hostname, "domain": None})
            return
        cookie = request.header_value("cookie") or ""
        user = re.search(r"(?:^|; )lune_fixture=([^;]+)", cookie)[1]
        expected = parse_qs(url.query).get("expectedUser", [None])[0]
        self.calls.append((url.path, request.method, expected, user))
        if url.path in (TIMER + "time", TIMER + "playback"):
            self.timer(route, user, expected, url.path)
        elif url.path == TIMER + 'login' and request.method == 'POST' and self.action == 'logout':
            route.fulfill(status=403, json={'error': '今天的观看时间用完了'})
        elif url.path.startswith(RELAY):
            name = url.path.removeprefix(RELAY)
            if self.delay_segments and name.startswith("part") and name >= "part04.ts":
                self.held_segments.append((route, name))
            else:
                self.media(route, name)
        else:
            episodes = [RELAY + "stream.m3u8", RELAY + "stream.mp4"]
            sources = [{"key": "cms", "name": "Fixture CMS"}]
            body = {
                "/api/session": {"username": user, "role": "member" if user == ADULT else "child", "admin": False},
                "/api/server-config": {"SiteName": "LUNE"},
                TIMER + "login": {"enabled": True, "children": [{"id": "test", "displayName": "Little Bear"}]},
                TIMER + "content": {"allowedTypes": ["series"], "suggestedKeywords": [], "revision": "fixture"},
                "/api/sources": sources,
                "/api/plugins": {"plugins": [
                    {"id": "cms:cms", "enabled": True, "kind": "playback", "name": "Fixture CMS"},
                    {"id": "watch-together", "enabled": True, "kind": "tool"},
                ]},
                "/api/detail": {"source": "cms", "source_name": "Fixture CMS", "id": "one", "title": TITLE,
                                "episodes": episodes, "playback_urls": episodes, "episodes_titles": ["HLS", "MP4"]},
                "/api/playrecords": {"record": None, "revision": "r1"},
                "/api/favorites": {"record": None, "revision": "r1"},
                "/api/source-browser/list": {"items": [], "source": sources[0], "meta": {"page": 1, "pagecount": 1}},
            }.get(url.path, {})
            route.fulfill(json=body)

    def timer(self, route, user, expected, path):
        signal = route.request.post_data_json if path.endswith("/playback") else None
        if signal:
            assert set(signal) == {"playerId", "sequence", "playing"}
            assert re.fullmatch(r"[0-9a-f]{32}", signal["playerId"])
            assert type(signal["sequence"]) is int and type(signal["playing"]) is bool
            self.signals.append((user, expected, signal, time.monotonic()))
        if expected != user:
            route.fulfill(status=409, json={"error": "Active account changed"})
            return
        left = self.remaining(user)
        if not left and self.action == 'logout':
            route.fulfill(status=401, json={"error": "Unauthorized"})
            return
        result = {"remainingSeconds": (left + 999) // 1_000}
        if self.action == 'logout':
            result['exhaustionAction'] = 'logout'
        if signal:
            player, sequence, playing = signal["playerId"], signal["sequence"], signal["playing"]
            if playing and self.fail_next:
                self.fail_next -= 1
                route.fulfill(status=503, json={})
                return
            if playing and self.delay_signals:
                self.held_signals.append(route)
                return
            key = (user, player)
            previous = self.sequence.get(key, 0)
            held = self.leases.get(user, (None,))[0] == player
            allowed = left > 0 and (held or user not in self.leases) and not self.busy
            if sequence > previous:
                self.sequence[key] = sequence
                if playing and allowed:
                    now = milliseconds()
                    self.leases[user] = (player, now, now + min(8_000, left))
                elif held:
                    del self.leases[user]
            result["permitted"] = playing and allowed and (sequence > previous or sequence == previous and held)
        route.fulfill(json=result)

    def media(self, route, name):
        media = (self.directory / name).read_bytes()
        content_type = {".mp4": "video/mp4", ".ts": "video/mp2t", ".m3u8": "application/vnd.apple.mpegurl"}[Path(name).suffix]
        bounds = re.fullmatch(r"bytes=(\d+)-(\d*)", route.request.header_value("range") or "")
        if bounds:
            lo = int(bounds[1])
            hi = min(len(media) - 1, int(bounds[2]) if bounds[2] else len(media) - 1)
            route.fulfill(status=206, body=media[lo:hi + 1], content_type=content_type,
                          headers={"Content-Range": f"bytes {lo}-{hi}/{len(media)}", "Accept-Ranges": "bytes"})
        else:
            route.fulfill(body=media, content_type=content_type)

    def open(self, episode=2, *, page=None, adult=False):
        target = page or self.page
        target.goto(self.origin + ("/play" if adult else "/kids/play") + f"?source=cms&id=one&episode={episode}")
        expect(target.get_by_role("heading", name=TITLE)).to_be_visible()
        target.wait_for_function("document.querySelector('video')?.readyState >= 2")
        return target.locator("video")

    def close(self):
        self.context.close()
        assert not self.errors, self.errors


def play(page):
    page.locator(".art-video-player").hover()
    page.get_by_role("button", name="Play", exact=True).click()


def is_signal(request, playing):
    return urlsplit(request.url).path == TIMER + "playback" and request.post_data_json["playing"] is playing


def assert_frozen(fixture, *, seconds=3_300):
    page = fixture.page
    # A silent interval longer than the renewal cadence detects an extra heartbeat.
    page.wait_for_timeout(100)
    assert KID not in fixture.leases
    mark = len(fixture.signals)
    balance = fixture.remaining(KID)
    timer = page.get_by_role("timer")
    label = timer.text_content() if timer.count() else None
    page.wait_for_timeout(seconds)
    assert len(fixture.signals) == mark
    assert fixture.remaining(KID) == balance
    if label is not None:
        expect(timer).to_have_text(label)


def play_and_pause(fixture):
    page = fixture.page
    video = fixture.open()
    timer = page.get_by_role("timer")
    expect(timer).to_have_attribute("aria-live", "off")
    expect(timer).to_have_text("Time left 1:30")
    expect(page.get_by_role("button", name="Save", exact=True)).to_be_enabled()
    expect(page.get_by_role("button", name="Fullscreen", exact=True)).to_have_count(1)
    expect(page.get_by_role("link", name="Watch together")).to_have_count(0)
    expect(page.get_by_role("button", name="Player settings")).to_have_count(0)
    expect(video).to_have_attribute("controlslist", "nodownload noremoteplayback")

    fixture.fail_next = 1
    with page.expect_response(lambda response: is_signal(response.request, True)
                              and response.request.post_data_json["sequence"] == 2):
        play(page)
    first, retry, pulse = fixture.signals[:3]
    assert [entry[2]["sequence"] for entry in (first, retry, pulse)] == [1, 1, 2]
    assert all(user == expected == KID for user, expected, _, _ in fixture.signals)
    assert 2.5 < pulse[3] - first[3] < 4, fixture.signals
    assert first[2]["playerId"] == pulse[2]["playerId"]
    assert video.evaluate("el => el.currentTime") >= 1
    video.evaluate("el => { el.currentTime = 8; }")
    page.wait_for_function("document.querySelector('video').currentTime > 8.2")

    with page.expect_response(lambda response: is_signal(response.request, False)):
        page.get_by_role("button", name="Pause", exact=True).click()
    expect(video).to_have_js_property("paused", True)
    assert_frozen(fixture)
    assert any(path == "/api/playrecords" and method == "POST" for path, method, _, _ in fixture.calls)

    with page.expect_response(lambda response: is_signal(response.request, True)):
        play(page)
    fixture.delay_signals = True
    with page.expect_request(lambda request: is_signal(request, True)):
        pass
    started = time.monotonic()
    with page.expect_response(lambda response: is_signal(response.request, False)):
        page.get_by_role("button", name="Pause", exact=True).click()
    assert time.monotonic() - started < 1, "Pause waited for the pending request"
    assert fixture.signals[-1][2]["sequence"] > fixture.signals[-2][2]["sequence"]
    assert_frozen(fixture, seconds=1_400)
    fixture.delay_signals = False
    for route in fixture.held_signals:
        try:
            route.fulfill(json={"remainingSeconds": 90, "permitted": True})
        except BrowserError:
            pass
    expect(video).to_have_js_property("paused", True)
    assert not any(path == "/api/plugins" for path, _, _, _ in fixture.calls)
    assert any(path == TIMER + "time" and expected == KID for path, _, expected, _ in fixture.calls)
    print("PASS MP4 heartbeat, same-sequence retry, progress, pause and canceled in-flight renewal")


def buffer_and_resume(fixture):
    page = fixture.page
    previous = fixture.signals[-1][2]["playerId"]
    fixture.delay_segments = True
    video = fixture.open(episode=1)
    with page.expect_response(lambda response: is_signal(response.request, False)):
        play(page)
    assert not video.evaluate("el => el.paused"), "Expected an actual buffer underrun"
    assert fixture.held_segments and fixture.signals[-1][2]["playerId"] != previous
    assert_frozen(fixture)
    mark = video.evaluate("el => el.currentTime")
    fixture.delay_segments = False
    with page.expect_response(lambda response: is_signal(response.request, True)):
        for route, name in fixture.held_segments:
            fixture.media(route, name)
    page.wait_for_function("mark => document.querySelector('video').currentTime > mark + 0.1", arg=mark)
    with page.expect_response(lambda response: is_signal(response.request, False)):
        page.get_by_role("link", name="Library", exact=True).last.click()
    expect(page.get_by_role("timer")).to_have_count(0)
    assert_frozen(fixture, seconds=200)
    print("PASS real HLS underrun stops charging, refilled buffer renews, leaving releases")


def check_account_and_errors(fixture):
    page = fixture.page
    video = fixture.open()
    fixture.busy = True
    play(page)
    expect(page.get_by_text("This account is playing on another page.", exact=False)).to_be_visible()
    expect(video).to_have_js_property("paused", True)

    fixture.busy = False
    fixture.fail_next = 2
    play(page)
    expect(page.get_by_text("Viewing time could not be checked.", exact=False)).to_be_visible()
    expect(video).to_have_js_property("paused", True)

    with page.expect_response(lambda response: is_signal(response.request, True)):
        play(page)
    expect(page.get_by_text("Viewing time could not be checked.", exact=False)).to_have_count(0)
    fixture.context.set_offline(True)
    expect(video).to_have_js_property("paused", True)
    expect(page.get_by_text("Viewing time could not be checked.", exact=False)).to_be_visible()
    fixture.context.set_offline(False)

    fixture.sign_in(OTHER)
    page.evaluate("window.dispatchEvent(new Event('online'))")
    expect(page.get_by_text("The signed-in account changed.", exact=False)).to_be_visible()
    with page.expect_response(lambda response: is_signal(response.request, True) and response.status == 409):
        play(page)
    expect(video).to_have_js_property("paused", True)
    assert fixture.calls[-1][3] == OTHER
    assert (TIMER + "time", "GET", KID, OTHER) in fixture.calls
    assert (TIMER + "playback", "POST", KID, OTHER) in fixture.calls
    assert fixture.remaining(OTHER) == fixture.budget

    second = fixture.new_page()
    fixture.open(page=second)
    expect(second.get_by_role("timer")).to_have_text("Time left 1:30")
    assert (TIMER + "time", "GET", OTHER, OTHER) in fixture.calls
    print("PASS occupied, network failure, offline pause, and stale GET/POST bound to the old tab's username")


def run(origin):
    with TemporaryDirectory() as scratch, sync_playwright() as pw:
        directory = Path(scratch)
        make_media(directory)
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        fixture = Fixture(browser, origin, directory)
        try:
            play_and_pause(fixture)
            buffer_and_resume(fixture)
            check_account_and_errors(fixture)
        finally:
            fixture.close()

        short = Fixture(browser, origin, directory, budget=0.8)
        try:
            video = short.open()
            video.evaluate("video => { video.muted = true; }")
            play(short.page)
            rest = short.page.get_by_role('heading', name='Take a break with Little Crab!')
            expect(rest).to_be_visible()
            expect(video).to_have_count(0)
            short.page.set_viewport_size({'width': 320, 'height': 780})
            short.page.reload()
            expect(rest).to_be_visible()
            expect(video).to_have_count(0)
            assert short.page.evaluate('document.documentElement.scrollWidth <= innerWidth')
            short.page.get_by_role('button', name='Say hello to the little crab').press('Enter')
            assert_frozen(short, seconds=200)
            short.balance[KID] = 30_000
            short.page.get_by_role('button', name='Check viewing time').press('Enter')
            expect(short.page.get_by_role('timer')).to_have_text('Time left 0:30')
            print('PASS rest at zero keeps the session, survives reload and recovers after a time extension')
        finally:
            short.close()

        logout = Fixture(browser, origin, directory, budget=0.8, action='logout')
        try:
            logout.open()
            play(logout.page)
            expect(logout.page.get_by_role('heading', name='Kids sign-in')).to_be_visible()
            expect(logout.page.locator('video')).to_have_count(0)
            assert not any(path == '/api/logout' for path, *_ in logout.calls)
            logout.page.get_by_role('button', name='Little Bear').press('Enter')
            logout.page.locator('.kids-login-field input').fill('test')
            logout.page.get_by_role('button', name='Go to the library').press('Enter')
            expect(logout.page.get_by_role('alert')).to_contain_text('Come back tomorrow!')
            print('PASS logout at zero clears the child session without signing out another viewer')
        finally:
            logout.close()

        adult = Fixture(browser, origin, directory, user=ADULT)
        try:
            adult.open(adult=True)
            play(adult.page)
            adult.page.wait_for_function("document.querySelector('video').currentTime >= 1")
            expect(adult.page.get_by_role("timer")).to_have_count(0)
            assert not any(path in (TIMER + "time", TIMER + "playback") for path, _, _, _ in adult.calls)
            print("PASS adult MP4 plays without parental-control time or playback requests")
        finally:
            adult.close()


if __name__ == "__main__":
    run(sys.argv[1].rstrip("/"))
