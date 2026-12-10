"""Run the comment timeline checks against Vite or a local build with Chromium."""

import os
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright

fixture = runpy.run_path(str(Path(__file__).with_name("playback.browser.py")))


def exercise(browser, origin, clip):
    context, page, video, errors = fixture["session"](
        browser,
        origin,
        clip,
        context_options={
            "viewport": {"width": 320, "height": 760},
            "is_mobile": True,
            "has_touch": True,
            "reduced_motion": "reduce",
        },
    )
    comments = [{"time": i, "text": f"Comment {i}", "mode": 0, "color": "#fff"} for i in range(4, 17)]
    comments += [
        {"time": 25, "text": "Filtered term", "mode": 0, "color": "#fff"},
        {"time": 200, "text": "Outside the clip", "mode": 0, "color": "#fff"},
    ]
    context.route("**/api/danmu-external?*", lambda route: route.fulfill(json={"danmu": comments, "episode_id": 1}))
    page.wait_for_function("document.querySelector('video').seekable.length > 0")
    progress = page.get_by_role("slider", name="Playback position")
    density = progress.locator(".art-danmu-density")
    expect(density).to_have_count(0)

    page.get_by_role("button", name="Player settings", exact=True).click()
    settings = page.get_by_role("group", name="Player settings", exact=True)
    settings.get_by_role("button", name="Comments", exact=True).click()
    page.get_by_role("button", name="Match this episode", exact=True).click()
    expect(density.locator("span")).to_have_count(48)
    expect(density).to_have_css("pointer-events", "none")
    expect(density).to_have_attribute("aria-hidden", "true")
    assert density.locator("span").evaluate_all("bins => bins.some(bin => bin.offsetHeight > 0)")
    expect(progress.locator(".art-progress-loaded")).to_have_count(1)
    expect(progress.locator(".art-progress-played")).to_have_count(1)

    timeline = page.locator(".art-danmu-timeline")
    timeline.locator("summary").click()
    expect(timeline.get_by_role("listitem")).to_have_count(12)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    jump = timeline.get_by_role("button", name="Seek to 00:04", exact=True)
    assert jump.bounding_box()["height"] >= 44
    jump.press("Enter")
    page.wait_for_function("Math.abs(document.querySelector('video').currentTime - 4) < 0.25")
    expect(jump).to_be_focused()
    timeline.get_by_role("button", name="Next", exact=True).click()
    expect(timeline.get_by_role("listitem")).to_have_count(2)
    expect(timeline.get_by_text("Page 2 of 2", exact=True)).to_be_visible()
    expect(timeline.get_by_text("Outside the clip", exact=True)).to_have_count(0)
    bin_at_25_seconds = density.locator("span").nth(13)
    assert bin_at_25_seconds.evaluate("bin => bin.offsetHeight") > 0

    page.get_by_text("Comment style and filters", exact=True).click()
    page.get_by_label("Blocked keywords (one per line)").fill("Filtered term")
    page.get_by_role("button", name="Save filters", exact=True).click()
    expect(timeline.get_by_text("Page 1 of 2", exact=True)).to_be_visible()
    expect(bin_at_25_seconds).to_have_css("height", "0px")

    show = page.get_by_label("Show comments", exact=True)
    show.uncheck()
    expect(density).to_have_count(0)
    show.check()
    page.get_by_role("button", name="Close settings", exact=True).click()
    expect(density).to_be_attached()
    progress.press("ArrowRight")
    page.wait_for_function("Math.abs(document.querySelector('video').currentTime - 9) < 0.25")
    assert not errors, errors
    context.close()
    print("PASS comment timestamps, filters, pagination, density and keyboard seeking at 320px with reduced motion")


if __name__ == "__main__":
    with TemporaryDirectory() as tmp, sync_playwright() as playwright:
        clip = fixture["make_clip"](Path(tmp) / "fixture.mp4")
        browser = playwright.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        exercise(browser, sys.argv[1], clip)
        browser.close()
