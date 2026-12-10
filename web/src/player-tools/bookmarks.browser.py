"""Check bookmark playback, storage isolation and phone panel layout."""

import os
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright


fixture = runpy.run_path(str(Path(__file__).with_name("playback.browser.py")))


def open_bookmarks(page, mobile):
    opener = page.get_by_role("button", name="Player settings" if mobile else "Playback and buffering", exact=True)
    opener.press("Enter")
    page.get_by_role("button", name="Bookmarks", exact=True).press("Enter")
    return page.locator(".pt-bookmarks")


def bookmarks(browser, origin, clip, mobile):
    options = {"viewport": {"width": 320, "height": 740}, "is_mobile": True, "has_touch": True} if mobile else {}
    ctx, page, video, errors = fixture["session"](browser, origin, clip, context_options=options)
    page.wait_for_function("document.querySelector('video')?.seekable.length > 0")
    video.evaluate("el => { el.currentTime = 24; el.pause(); }")
    panel = open_bookmarks(page, mobile)
    panel.get_by_role("button", name="Bookmark current time", exact=True).press("Enter")
    note = panel.get_by_role("textbox", name="Note")
    expect(note).to_be_focused()
    note.fill("这里是重点")
    note.press("Enter")
    expect(panel.get_by_role("status")).to_have_text("Note saved.")
    saved = panel.get_by_role("button", name="Jump to 0:24 这里是重点", exact=True)
    expect(saved).to_be_visible()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert panel.evaluate("el => el.scrollWidth <= el.clientWidth + 1")

    page.reload()
    panel = open_bookmarks(page, mobile)
    expect(saved).to_be_visible()
    page.wait_for_function("document.querySelector('video')?.seekable.length > 0")
    saved.press("Enter")
    page.wait_for_function("Math.abs(document.querySelector('video').currentTime - 24) < 0.5")
    expect(video).to_be_focused()
    expect(panel).to_have_count(0)

    video.press("Alt+ArrowRight")
    page.wait_for_url("**episode=2")
    panel = open_bookmarks(page, mobile)
    expect(panel.get_by_role("button", name="Edit note at 0:24", exact=True)).to_have_count(0)
    page.get_by_role("button", name="Close settings", exact=True).press("Enter")
    video.press("Alt+ArrowLeft")
    page.wait_for_url("**episode=1")
    panel = open_bookmarks(page, mobile)
    panel.get_by_role("button", name="Edit note at 0:24", exact=True).press("Enter")
    expect(note).to_have_value("这里是重点")
    note.fill("Edited note")
    panel.get_by_role("button", name="Save", exact=True).press("Enter")
    expect(panel.get_by_role("button", name="Jump to 0:24 Edited note", exact=True)).to_be_visible()
    panel.get_by_role("button", name="Delete bookmark at 0:24", exact=True).press("Enter")
    expect(panel.get_by_role("status")).to_have_text("Bookmark deleted.")
    assert page.evaluate("!Object.keys(localStorage).some(key => key.startsWith('lune.playbackBookmarks:'))")
    assert not errors, errors
    ctx.close()


if __name__ == "__main__":
    origin = sys.argv[1].rstrip("/")
    with TemporaryDirectory() as directory, sync_playwright() as pw:
        clip = fixture["make_clip"](Path(directory) / "fixture.mp4")
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        for mobile in (False, True):
            bookmarks(browser, origin, clip, mobile)
        browser.close()
    print("Passed desktop and phone bookmark add, note edit, reload, jump, episode isolation and deletion.")
