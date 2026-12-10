"""Exercise local-library views in Chromium.

uv run --with playwright python web/src/nas/library.browser.py BINARY --dist DIST --chromium CHROME
"""

import argparse
import runpy
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).parents[1] / "player-tools" / "aggregate.browser.py"))


def fixture(app):
    mount = app.cwd.parent / "local-library"
    show = mount / "City Lights (2022)"
    season = show / "Season 02"
    season.mkdir(parents=True)
    (show / "Extras").mkdir()
    for number in range(1, 62):
        (show / f"City.Lights.S01E{number:02}.mp4").touch()
    (season / "City.Lights.S02E01.mp4").touch()
    for name in ("Arrival (2016).mp4", "Moon (2009).mp4", "Soundtrack.flac"):
        (mount / name).touch()
    app.stop()
    app.env["LUNE_NAS_ROOT"] = str(mount)
    app.start()
    app.login().close()
    app.client.json("/api/plugins", method="PUT", data={"id": "nas-library", "enabled": True})
    sources = "/api/nas/admin/sources"
    source = app.client.json(sources, method="POST", data={"name": "Cinema", "kind": "mount", "address": "."})
    assert app.client.json(f"{sources}/{source['id']}/scan", method="POST")["added"] == 68


def library(app, browser, options):
    ctx, page, errors, _ = shared["launch"](app, browser, options, "en-US", 1280)
    try:
        page_requests = []
        page.on("request", lambda request: page_requests.append(request.url))
        page.goto(app.client.origin + "/nas")
        expect(page.get_by_role("heading", name="Local library")).to_be_visible()
        tree_button = page.get_by_role("button", name="Directory tree")
        tree = page.get_by_role("navigation", name="Storage folders")
        expect(tree_button).to_have_attribute("aria-pressed", "false")
        expect(tree).to_have_count(0)
        show = page.locator('.nas-poster:has([data-kind="series"])')
        expect(show).to_have_count(1)
        expect(show).to_contain_text("62 episodes")
        assert not any("folders=true" in address for address in page_requests)
        tree_button.click()
        expect(tree.get_by_role("button", name="City Lights (2022)", exact=True)).to_be_visible()
        page.reload()
        expect(tree_button).to_have_attribute("aria-pressed", "true")
        expect(tree).to_be_visible()
        tree_button.click()
        page.set_viewport_size({"width": 375, "height": 812})
        expect(tree_button).to_have_attribute("aria-pressed", "false")
        expect(tree).to_have_count(0)
        assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
        if options.evidence:
            page.screenshot(path=options.evidence / "local-library-mobile.png", full_page=True)
        page.set_viewport_size({"width": 1280, "height": 840})

        page.get_by_role("button", name="Movies", exact=True).click()
        movies = page.locator(".nas-poster")
        expect(movies).to_have_count(2)
        page.get_by_role("button", name="2010s", exact=True).click()
        expect(movies).to_have_count(1)
        expect(movies).to_have_attribute("title", "Arrival (2016).mp4")
        page.get_by_role("group", name="Decade").get_by_role("button", name="All", exact=True).click()
        page.get_by_role("button", name="TV series", exact=True).click()
        expect(show).to_have_count(1)
        if options.evidence:
            page.screenshot(path=options.evidence / "local-library-series.png", full_page=True)

        page.get_by_role("button", name="File list", exact=True).click()
        page.get_by_role("button", name="City Lights (2022) 62 episodes", exact=True).click()
        entries = page.locator(".nas-files button")
        expect(entries).to_have_count(60)
        page.get_by_role("button", name="Next", exact=True).click()
        expect(entries).to_have_count(2)
        page.get_by_role("button", name="Poster wall", exact=True).click()
        expect(show).to_have_count(1)
        expect(page.get_by_role("button", name="Next", exact=True)).to_have_count(0)
        assert "offset=" not in page.url

        search = page.get_by_role("searchbox", name="Search this source")
        search.fill("City.Lights")
        search.press("Enter")
        expect(show).to_have_count(1)
        expect(page.get_by_role("button", name="Next", exact=True)).to_have_count(0)
        page.get_by_role("button", name="File list", exact=True).click()
        expect(entries).to_have_count(60)
        expect(page.get_by_role("button", name="Next", exact=True)).to_be_enabled()
        assert not errors, errors
    finally:
        ctx.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--chromium", type=Path)
    parser.add_argument("--evidence", type=Path)
    opts = parser.parse_args()
    if opts.evidence:
        opts.evidence.mkdir(parents=True, exist_ok=True)
    with shared["setup"](opts.binary.resolve()) as (app, _), sync_playwright() as playwright:
        fixture(app)
        browser = playwright.chromium.launch(executable_path=opts.chromium)
        try:
            library(app, browser, opts)
        finally:
            browser.close()
    print("PASS local-library filters, directory preference, grouped posters, raw episode pages and recursive search")
