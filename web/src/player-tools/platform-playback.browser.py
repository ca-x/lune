"""Run against Vite or built Lune with Playwright and CHROME_BIN set if needed."""

import os
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


fixtures = runpy.run_path(str(Path(__file__).with_name("playback.browser.py")))
session = fixtures["session"]
make_clip = fixtures["make_clip"]

# Keep the browser's Media Session implementation. Capture the callbacks so a
# test can invoke the same actions OS surfaces dispatch.
capture_actions = """
    const session = navigator.mediaSession;
    const register = session.setActionHandler.bind(session);
    const position = session.setPositionState.bind(session);
    window.mediaActions = {};
    window.mediaPosition = undefined;
    session.setActionHandler = (name, handler) => {
        register(name, handler);
        if (handler) mediaActions[name] = handler;
        else delete mediaActions[name];
    };
    session.setPositionState = (state) => {
        position(state);
        window.mediaPosition = state;
    };
"""


def platform_controls(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip, init_script=capture_actions,
        detail_patch={"poster": origin + "/icon-512.png"})
    page.wait_for_function("document.querySelector('video')?.videoWidth > 0")
    video.dblclick(position={"x": 30, "y": 30})
    page.wait_for_function("document.fullscreenElement === document.querySelector('.cinema-stage')")
    assert video.evaluate("el => el.paused")
    page.get_by_role("button", name="Fullscreen", exact=True).press("Enter")
    page.wait_for_function("!document.fullscreenElement")
    video.press("Space")
    page.wait_for_function("navigator.mediaSession.playbackState === 'playing' && mediaPosition?.duration === 90")
    assert page.evaluate("navigator.mediaSession.metadata.title.includes('Keyboard fixture · Episode 1')")
    assert page.evaluate("navigator.mediaSession.metadata.artwork[0].src") == origin + "/icon-512.png"
    assert page.evaluate("!!mediaActions.nexttrack && !mediaActions.previoustrack")
    video.dblclick(position={"x": 30, "y": 30})
    page.wait_for_function("document.fullscreenElement === document.querySelector('.cinema-stage')")
    assert not video.evaluate("el => el.paused")
    page.get_by_role("button", name="Fullscreen", exact=True).press("Enter")
    page.wait_for_function("!document.fullscreenElement")

    pip = page.get_by_role("button", name="Picture-in-picture", exact=True)
    expect(pip).to_be_enabled()
    pip.press("Enter")
    page.wait_for_function("document.pictureInPictureElement === document.querySelector('video')")
    expect(pip).to_have_attribute("aria-pressed", "true")
    page.evaluate("document.exitPictureInPicture()")
    expect(pip).to_have_attribute("aria-pressed", "false")

    page.evaluate("mediaActions.pause({action:'pause'})")
    page.wait_for_function("navigator.mediaSession.playbackState === 'paused'")
    page.evaluate("mediaActions.seekto({action:'seekto', seekTime:24})")
    page.wait_for_function("mediaPosition?.position === 24")
    page.evaluate("mediaActions.seekforward({action:'seekforward', seekOffset:8})")
    page.wait_for_function("mediaPosition?.position === 32")
    page.evaluate("mediaActions.seekbackward({action:'seekbackward', seekOffset:60})")
    page.wait_for_function("mediaPosition?.position === 0")
    page.evaluate("mediaActions.play({action:'play'})")
    page.wait_for_function("navigator.mediaSession.playbackState === 'playing'")

    page.evaluate("mediaActions.nexttrack({action:'nexttrack'})")
    page.wait_for_url("**episode=2")
    page.wait_for_function("navigator.mediaSession.metadata?.title.includes('Episode 2')")
    assert page.evaluate("!!mediaActions.nexttrack && !!mediaActions.previoustrack")
    page.evaluate("mediaActions.previoustrack({action:'previoustrack'})")
    page.wait_for_url("**episode=1")
    page.wait_for_function("navigator.mediaSession.metadata?.title.includes('Episode 1')")

    pip.press("Enter")
    expect(pip).to_have_attribute("aria-pressed", "true")
    page.locator(".cinema-nav .back").click()
    page.wait_for_url(origin + "/")
    page.wait_for_function("!document.pictureInPictureElement && !navigator.mediaSession.metadata")
    assert page.evaluate("Object.keys(mediaActions).length === 0 && mediaPosition === undefined")
    assert not errors, errors
    ctx.close()


def presentation_fallback(browser, origin, clip):
    safari_api = """
        const proto = HTMLVideoElement.prototype;
        Object.defineProperty(proto, 'requestPictureInPicture', {value: undefined});
        proto.webkitSupportsPresentationMode = function(mode) {
            return this.videoWidth > 0 && mode === 'picture-in-picture';
        };
        proto.webkitSetPresentationMode = function(mode) {
            this.webkitPresentationMode = mode;
            this.dispatchEvent(new Event('webkitpresentationmodechanged'));
        };
    """
    ctx, page, video, errors = session(browser, origin, clip, init_script=safari_api,
        context_options={"viewport": {"width": 320, "height": 740}, "is_mobile": True, "has_touch": True})
    video.press("Space")
    pip = page.get_by_role("button", name="Picture-in-picture", exact=True)
    pip.press("Enter")
    expect(pip).to_have_attribute("aria-pressed", "true")
    assert video.evaluate("el => el.webkitPresentationMode === 'picture-in-picture'")
    assert page.evaluate("""() => {
        const player = document.querySelector('.art-video-player').getBoundingClientRect();
        const buttons = Array.from(document.querySelectorAll('.art-lune-buttons button'));
        return buttons.every(el => !el.getClientRects().length || el.getBoundingClientRect().right <= player.right);
    }""")
    pip.press("Enter")
    expect(pip).to_have_attribute("aria-pressed", "false")
    assert not errors, errors
    ctx.close()

    unavailable = """
        Object.defineProperty(document, 'pictureInPictureEnabled', {value: false});
        Object.defineProperty(navigator, 'mediaSession', {value: undefined});
    """
    ctx, page, video, errors = session(browser, origin, clip, init_script=unavailable)
    video.press("Space")
    page.wait_for_function("!document.querySelector('video').paused")
    expect(page.get_by_role("button", name="Picture-in-picture")).to_have_count(0)
    assert not errors, errors
    ctx.close()


def scroll_mini_player(browser, origin, clip):
    ctx, page, video, errors = session(browser, origin, clip,
        context_options={"viewport": {"width": 1280, "height": 840}})
    slot = page.locator(".cinema-playback")
    viewport = page.locator(".workspace-scroll")
    toggle = page.get_by_role("button", name="Mini player on scroll", exact=True)
    restore = page.get_by_role("button", name="Return to player", exact=True)
    page.evaluate("""() => {
        const tail = document.createElement('div');
        tail.style.height = '200vh';
        document.querySelector('.watch-page').append(tail);
        window.originalVideo = document.querySelector('video');
    }""")
    height = slot.evaluate("el => el.getBoundingClientRect().height")
    expect(toggle).to_have_attribute("aria-pressed", "false")
    viewport.evaluate("el => el.scrollBy(0, innerHeight * 1.25)")
    video.evaluate("el => el.play()")
    expect(restore).to_have_count(0)
    video.evaluate("el => el.pause()")
    viewport.evaluate("el => el.scrollTo(0, 0)")
    toggle.press("Enter")
    expect(toggle).to_have_attribute("aria-pressed", "true")
    viewport.evaluate("el => el.scrollBy(0, innerHeight * 1.25)")
    expect(restore).to_have_count(0)
    video.evaluate("el => el.play()")
    expect(restore).to_be_visible()
    assert slot.evaluate("el => el.getBoundingClientRect().bottom") < viewport.evaluate("el => el.getBoundingClientRect().top")
    assert abs(slot.evaluate("el => el.getBoundingClientRect().height") - height) < 1
    assert video.evaluate("el => el === window.originalVideo && !el.paused")
    assert page.locator(".art-media").evaluate("el => getComputedStyle(el).position === 'fixed'")

    video.evaluate("el => el.pause()")
    expect(restore).to_be_visible()
    assert video.evaluate("el => el === window.originalVideo && el.paused")
    video.evaluate("el => el.play()")
    pip = page.get_by_role("button", name="Picture-in-picture", exact=True)
    pip.press("Enter")
    page.wait_for_function("document.pictureInPictureElement === window.originalVideo")
    expect(restore).to_have_count(0)
    page.evaluate("document.exitPictureInPicture()")
    expect(restore).to_be_visible()

    fullscreen = page.get_by_role("button", name="Fullscreen", exact=True)
    fullscreen.press("Enter")
    page.wait_for_function("document.fullscreenElement === document.querySelector('.cinema-stage')")
    expect(restore).to_have_count(0)
    fullscreen.press("Enter")
    expect(restore).to_be_visible()

    web = page.get_by_role("button", name="Web fullscreen", exact=True)
    web.press("Enter")
    expect(page.locator(".cinema-stage")).to_have_attribute("data-web-fullscreen", "true")
    expect(restore).to_have_count(0)
    web.press("Enter")
    expect(restore).to_be_visible()

    restore.press("Enter")
    expect(restore).to_have_count(0)
    expect(video).to_be_focused()
    assert video.evaluate("el => el === window.originalVideo && !el.paused")
    assert slot.evaluate("el => el.getBoundingClientRect().top") >= viewport.evaluate("el => el.getBoundingClientRect().top")
    page.set_viewport_size({"width": 900, "height": 840})
    expect(toggle).to_be_hidden()
    viewport.evaluate("el => el.scrollBy(0, innerHeight * 1.25)")
    expect(restore).to_have_count(0)
    assert not errors, errors
    ctx.close()


def child_mode(browser, origin, clip):
    ctx, page, _, errors = session(browser, origin, clip, init_script=capture_actions)

    def child_api(route):
        path = urlsplit(route.request.url).path
        values = {
            "/api/session": {"username": "browser-test", "role": "child"},
            "/api/parental-control/login": {"enabled": True},
            "/api/parental-control/content": {"allowedTypes": ["movie"], "suggestedKeywords": [], "revision": "test"},
            "/api/parental-control/time": {"remainingSeconds": 120},
            "/api/parental-control/playback": {"remainingSeconds": 120, "permitted": True},
            "/api/detail": {"source": "local", "id": "1", "title": "Child fixture", "episodes": ["/api/media/relay/clip-1.mp4"]},
        }
        if path in values:
            route.fulfill(json=values[path])
        else:
            route.fallback()

    page.route("**/api/**", child_api)
    page.goto(origin + "/kids/play?source=local&id=1")
    video = page.locator("[data-child-playback] video")
    expect(video).to_be_visible()
    expect(page.get_by_role("button", name="Picture-in-picture")).to_have_count(0)
    expect(page.get_by_role("button", name="Mini player on scroll")).to_have_count(0)
    assert video.evaluate("el => el.disablePictureInPicture")
    video.press("Space")
    page.wait_for_function("document.querySelector('video')?.currentTime > 0")
    assert page.evaluate("Object.keys(mediaActions).length === 0 && navigator.mediaSession.metadata === null")
    assert not errors, errors
    ctx.close()


if __name__ == "__main__":
    origin = sys.argv[1].rstrip("/")
    with TemporaryDirectory() as directory, sync_playwright() as pw:
        clip = make_clip(Path(directory) / "fixture.mp4")
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        platform_controls(browser, origin, clip)
        presentation_fallback(browser, origin, clip)
        scroll_mini_player(browser, origin, clip)
        child_mode(browser, origin, clip)
        browser.close()
    print("Passed desktop double-click, native PiP, WebKit presentation fallback, system media actions, scroll mini-player, cleanup and child mode.")
