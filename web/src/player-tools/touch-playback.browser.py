"""Run the touch playback checks against Vite or a local build with Chromium.

CHROME_BIN=/path/to/chrome python touch-playback.browser.py http://127.0.0.1:5173
"""

import os
import re
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright

fixture = runpy.run_path(str(Path(__file__).with_name("playback.browser.py")))


def exercise(browser, origin, clip, width, reduced_motion):
    context, page, video, errors = fixture["session"](
        browser,
        origin,
        clip,
        context_options={
            "viewport": {"width": width, "height": 760},
            "is_mobile": True,
            "has_touch": True,
            "reduced_motion": reduced_motion,
        },
        init_script="""
          localStorage.setItem('lune.speed', '1.5');
          localStorage.setItem('lune.autoHidePlayerTools', 'false');
        """,
    )
    client = context.new_cdp_session(page)
    page.wait_for_function("document.querySelector('video').seekable.length > 0")
    video.scroll_into_view_if_needed()
    video.evaluate("""async video => {
      video.muted = true;
      video.currentTime = 20;
      await video.play();
      window.touchRates = [];
      video.addEventListener('ratechange', () => touchRates.push(video.playbackRate));
    }""")
    expect(video).to_have_js_property("playbackRate", 1.5)
    feedback = page.locator(".art-lune-touch-feedback")
    feedback.evaluate("""node => {
      new MutationObserver(() => {
        window.touchPulseCount = node.firstElementChild.getAnimations().length;
      }).observe(node, {attributes: true, attributeFilter: ['data-kind']});
    }""")

    def touch(event, x=None, y=None):
        client.send("Input.dispatchTouchEvent", {
            "type": event,
            "touchPoints": [] if x is None else [{"x": x, "y": y}],
        })

    def position(fraction, center=False):
        bounds = video.bounding_box()
        assert bounds
        x = bounds["x"] + fraction * bounds["width"]
        y = bounds["y"] + bounds["height"] * (0.5 if center else 0.3)
        # A recent seek may still have ArtPlayer's loading overlay over the video.
        page.wait_for_function("([x, y, selector]) => !!document.elementFromPoint(x, y)?.closest(selector)",
                               arg=[x, y, "video, .art-state" if center else "video"])
        return x, y

    for zone, fraction, name, delta in [("forward", 0.84, "Forward", 5), ("back", 0.16, "Back", -5)]:
        point = position(fraction)
        before = video.evaluate("v => v.currentTime")
        for _ in range(2):
            touch("touchStart", *point)
            touch("touchEnd")
        expect(feedback).to_have_attribute("data-kind", zone)
        expect(feedback).to_have_text(f"{name} 5 s")
        actual = video.evaluate("v => v.currentTime") - before
        assert delta - 0.2 <= actual <= delta + 0.8, actual
        expected_animations = 0 if reduced_motion == "reduce" else 1
        assert page.evaluate("touchPulseCount") == expected_animations
        badge = feedback.locator("span:last-child").bounding_box()
        clock_top = page.locator(".art-control-time").evaluate("""node => {
          const text = document.createRange();
          text.selectNodeContents(node);
          return text.getBoundingClientRect().top;
        }""")
        assert badge and badge["y"] + badge["height"] <= clock_top

    for finish in ("touchEnd", "touchCancel"):
        touch("touchStart", *position(0.5))
        expect(video).to_have_js_property("playbackRate", 2)
        expect(feedback).to_have_text("2× fast forward")
        touch(finish)
        expect(video).to_have_js_property("playbackRate", 1.5)
        expect(feedback).to_have_text("")
        expect(video).to_have_js_property("paused", False)
    assert page.evaluate("localStorage.getItem('lune.speed')") == "1.5"

    x, y = position(0.5)
    page.evaluate("touchRates.length = 0")
    touch("touchStart", x, y)
    touch("touchMove", x, y - 40)
    page.wait_for_timeout(550)
    touch("touchEnd")
    assert page.evaluate("!touchRates.includes(2)")

    settings = page.get_by_role("button", name="Player settings", exact=True)
    settings.click()
    group = page.get_by_role("group", name="Player settings", exact=True)
    group.get_by_role("button", name="Skip", exact=True).click()
    field = page.get_by_label("Intro (seconds)")
    expect(field).to_be_visible()
    bounds = field.bounding_box()
    assert bounds
    touch("touchStart", bounds["x"] + bounds["width"] / 2, bounds["y"] + bounds["height"] / 2)
    page.wait_for_timeout(550)
    touch("touchEnd")
    assert page.evaluate("!touchRates.includes(2)")
    page.keyboard.press("Escape")
    expect(group).to_be_hidden()

    video.evaluate("v => v.pause()")
    touch("touchStart", *position(0.84))
    page.wait_for_timeout(550)
    touch("touchEnd")
    expect(video).to_have_js_property("paused", True)
    assert page.evaluate("!touchRates.includes(2)")

    video.evaluate("v => v.currentTime = 20")
    page.wait_for_function("!document.querySelector('video').seeking")
    clock = page.get_by_role("button", name="Show remaining time", exact=True)
    bounds = clock.bounding_box()
    assert bounds
    clock_point = [bounds["x"] + bounds["width"] / 2, bounds["y"] + bounds["height"] / 2]
    page.wait_for_function("([x, y]) => !!document.elementFromPoint(x, y)?.closest('.art-control-time')", arg=clock_point)
    touch("touchStart", *clock_point)
    touch("touchEnd")
    remaining = page.get_by_role("button", name="Show elapsed time", exact=True)
    expect(remaining).to_have_text("−01:10 / 01:30")
    touch("touchStart", *clock_point)
    touch("touchEnd")
    expect(clock).to_have_text("00:20 / 01:30")
    expect(video).to_have_js_property("currentTime", 20)

    slider = page.get_by_role("slider", name="Playback position")
    rail = slider.locator(".art-control-progress-inner")
    bounds = rail.bounding_box()
    assert bounds
    left, rail_width = bounds["x"], bounds["width"]
    y = bounds["y"] + bounds["height"] / 2
    video.evaluate("v => { window.railSeeks = 0; v.addEventListener('seeking', () => railSeeks++); }")
    touch("touchStart", left + rail_width * 0.3, y)
    expect(slider).to_have_attribute("data-scrubbing", "")
    touch("touchMove", left + rail_width * 0.68, y)
    expect(rail.locator(".cinema-scrub-preview")).to_have_text("01:01")
    expect(video).to_have_js_property("currentTime", 20)
    assert page.evaluate("railSeeks") == 0
    touch("touchEnd")
    page.wait_for_function("railSeeks === 1 && Math.abs(document.querySelector('video').currentTime - 61.2) < 0.5")

    touch("touchStart", left + rail_width * 0.68, y)
    touch("touchMove", left + rail_width * 0.4, y)
    expect(slider).to_have_attribute("data-scrubbing", "")
    touch("touchCancel")
    expect(slider).not_to_have_attribute("data-scrubbing", "")
    assert page.evaluate("railSeeks") == 1

    for fullscreen in (True, False):
        point = position(0.5, center=True)
        for _ in range(2):
            touch("touchStart", *point)
            touch("touchEnd")
        page.wait_for_function("active => !!document.fullscreenElement === active", arg=fullscreen)
        page.wait_for_timeout(300)
        expect(video).to_have_js_property("paused", True)

    for paused in (False, True):
        touch("touchStart", *position(0.5, center=True))
        touch("touchEnd")
        expect(video).to_have_js_property("paused", paused)
        assert page.evaluate("document.fullscreenElement === null")

    assert not errors, errors
    context.close()
    print(f"PASS {width}px ({reduced_motion}): touch seeks, hold/release/cancel, scroll, settings, clock, progress scrub, and center fullscreen")


DEVICE_LEVELS = """
window.deviceLevels = {brightness: 0.8, volume: 0.4, writes: []};
window.webkit = {messageHandlers: {
  GetDeviceVolume: {postMessage: () => deviceLevels.volume},
  GetScreenBrightness: {postMessage: () => deviceLevels.brightness},
  SetDeviceVolume: {postMessage: ({params: [value]}) => {
    deviceLevels.volume = value;
    deviceLevels.writes.push(['volume', value]);
  }},
  SetScreenBrightness: {postMessage: ({params: [value]}) => {
    deviceLevels.brightness = value;
    deviceLevels.writes.push(['brightness', value]);
  }},
}};
"""


def exercise_fullscreen(browser, origin, clip, mode):
    bridge = mode == "lazycat"
    native = mode == "native"
    context, page, video, errors = fixture["session"](
        browser,
        origin,
        clip,
        context_options={
            "viewport": {"width": 390, "height": 760},
            "is_mobile": True,
            "has_touch": True,
            "reduced_motion": "reduce",
            "user_agent": "Mozilla/5.0 Lazycat_103" if bridge else None,
        },
        init_script=DEVICE_LEVELS if bridge else None,
    )
    stage = page.locator(".cinema-stage")
    client = context.new_cdp_session(page)
    if bridge:
        client.send("Emulation.setSafeAreaInsetsOverride", {
            "insets": {"top": 59, "bottom": 34, "left": 0, "right": 0},
        })
        page.evaluate("""() => {
          for (const [part, size] of Object.entries({top: 61, right: 20, width: 32})) {
            document.documentElement.style.setProperty(`--lzc-client-safearea-view-${part}`, `${size}px`);
          }
        }""")
    page.wait_for_function("document.querySelector('video').seekable.length > 0")
    video.evaluate("""v => {
      v.pause();
      v.currentTime = 20;
      v.volume = 0.4;
      v.muted = false;
      window.seekCount = 0;
      v.addEventListener('seeking', () => seekCount++);
    }""")
    page.wait_for_function("!document.querySelector('video').seeking")
    page.evaluate("seekCount = 0")
    enter = page.get_by_role("button", name="Fullscreen" if native else "Web fullscreen", exact=True)
    enter.click()
    page.wait_for_function("Boolean(document.fullscreenElement || document.querySelector('[data-web-fullscreen]'))")
    feedback = stage.locator(".art-lune-touch-feedback")
    lock = stage.get_by_role("button", name="Enable input lock", exact=True)
    expect(lock).to_be_visible()
    expect(lock).to_have_css("background-color", "rgba(0, 0, 0, 0)")
    if bridge:
        button = lock.bounding_box()
        assert button and button["y"] >= 61 and button["x"] + button["width"] <= 330

    def start(fraction):
        bounds = video.bounding_box()
        assert bounds
        x = bounds["x"] + bounds["width"] * fraction
        y = bounds["y"] + bounds["height"] * 0.4
        page.wait_for_function("([x, y]) => document.elementFromPoint(x, y)?.matches('video')", arg=[x, y])
        client.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
        return x, y

    def move(x, y):
        client.send("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [{"x": x, "y": y}]})

    def end(cancel=False):
        client.send("Input.dispatchTouchEvent", {"type": "touchCancel" if cancel else "touchEnd", "touchPoints": []})

    x, y = start(0.24)
    move(x + 45, y)
    expect(feedback).to_have_attribute("data-kind", "seek")
    expect(feedback).to_contain_text("Seek")
    badge = feedback.locator("span:last-child").bounding_box()
    play = stage.locator(".art-state").bounding_box()
    assert badge and play and badge["y"] + badge["height"] < play["y"]
    expect(video).to_have_js_property("currentTime", 20)
    move(x + 80, y)
    expect(video).to_have_js_property("currentTime", 20)
    assert page.evaluate("seekCount") == 0
    end()
    page.wait_for_function("seekCount === 1 && document.querySelector('video').currentTime > 30")
    expect(video).to_have_js_property("paused", True)

    x, y = start(0.3)
    move(x + 75, y)
    expect(feedback).to_contain_text("Seek")
    end(cancel=True)
    expect(feedback).to_have_text("")
    assert page.evaluate("seekCount") == 1

    x, y = start(0.22)
    move(x, y + 120)
    expect(feedback).to_have_text(re.compile(r"Screen brightness \d+%" if bridge else r"Video brightness \d+%"))
    end()
    if bridge:
        assert page.evaluate("deviceLevels.brightness < 0.8")
        assert video.get_attribute("data-touch-dimmed") is None
    else:
        expect(video).to_have_attribute("data-touch-dimmed", "")
        assert video.evaluate("v => Number(v.style.getPropertyValue('--lune-video-brightness'))") < 1

    x, y = start(0.8)
    move(x, y - 120)
    expect(feedback).to_have_text(re.compile(r"System volume \d+%" if bridge else r"Playback volume \d+%"))
    end()
    if bridge:
        assert page.evaluate("deviceLevels.volume > 0.4 && deviceLevels.writes.length === 2")
        expect(video).to_have_js_property("volume", 0.4)
    else:
        assert video.evaluate("v => v.volume") > 0.4

    if mode == "web":
        video.evaluate("""v => {
          const actual = v.volume;
          Object.defineProperty(v, 'volume', {configurable: true, get: () => actual, set: () => {}});
        }""")
        x, y = start(0.8)
        move(x, y + 110)
        expect(feedback).to_have_text("Use device buttons for volume")
        end()
        video.evaluate("v => delete v.volume")

    lock.click()
    unlock = stage.get_by_role("button", name="Disable input lock", exact=True)
    expect(unlock).to_be_visible()
    x, y = start(0.24)
    move(x + 80, y)
    end()
    expect(feedback).to_have_text("")
    assert page.evaluate("seekCount") == 1
    unlock.click()
    expect(lock).to_be_visible()
    lock.click()
    video.evaluate("v => v.dispatchEvent(new Event('loadstart'))")
    expect(lock).to_be_visible()
    lock.click()
    if native:
        page.evaluate("document.exitFullscreen()")
    else:
        page.keyboard.press("Escape")
    expect(unlock).to_have_count(0)
    expect(stage.locator(".art-lock-on")).to_have_count(0)
    assert not errors, errors
    context.close()
    print(f"PASS {mode} fullscreen: seek preview, release/cancel, brightness, volume, lock and lifecycle")


def desktop_screen_lock(browser, origin, clip):
    context, page, video, errors = fixture["session"](
        browser, origin, clip,
        context_options={"viewport": {"width": 1440, "height": 900}},
    )
    stage = page.locator(".cinema-stage")
    heading = stage.locator(".cinema-heading")
    for label in ("Web fullscreen", "Fullscreen"):
        fullscreen = stage.get_by_role("button", name=label, exact=True)
        stage.locator(".art-video-player").hover()
        fullscreen.click()
        expect(fullscreen).to_have_attribute("aria-pressed", "true")
        video.evaluate("video => {video.pause(); video.currentTime = 20}")
        page.wait_for_function("!document.querySelector('video').seeking")
        page.keyboard.press("ArrowRight")
        assert video.evaluate("video => video.currentTime > 20")
        page.keyboard.press("ArrowLeft")
        assert abs(video.evaluate("video => video.currentTime") - 20) < 0.1
        heading.hover()
        expect(heading).to_have_css("opacity", "1")
        expect(stage.locator(".art-lune-screen-lock")).to_have_count(0)
        assert abs(heading.bounding_box()["width"] - stage.bounding_box()["width"]) < 1
        stage.locator(".art-video-player").hover()
        fullscreen.click()
        expect(fullscreen).to_have_attribute("aria-pressed", "false")
    assert not errors, errors
    context.close()
    print("PASS desktop fullscreen title spans the stage without a touch lock")


if __name__ == "__main__":
    with TemporaryDirectory() as tmp, sync_playwright() as playwright:
        clip = fixture["make_clip"](Path(tmp) / "fixture.mp4")
        browser = playwright.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        for width in (320, 390):
            for motion in ("no-preference", "reduce"):
                exercise(browser, sys.argv[1], clip, width, motion)
        for mode in ("web", "native", "lazycat"):
            exercise_fullscreen(browser, sys.argv[1], clip, mode)
        desktop_screen_lock(browser, sys.argv[1], clip)
        browser.close()
