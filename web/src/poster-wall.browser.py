"""Check poster wall layout and interaction against a local production build.

CHROME_BIN=/path/to/chrome uv run --with playwright python web/src/poster-wall.browser.py http://localhost:4173
"""
import argparse
import os
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


SOURCE = "Independent Film Archive and Restoration Studio"
TITLES = [
    "七月返归",
    "The Long Road Beyond the Mountains and the Forgotten Valley",
    "流浪地球2",
    "没有海报的条目",
    "ExactlyTwentyTwoCharactersWithoutSpaces",
    "风和日丽",
    "Night Coast",
    "旧日风景",
]


def exercise(browser, origin, width, evidence):
    touch = width < 500
    ctx = browser.new_context(
        locale="en-US", viewport={"width": width, "height": 850},
        has_touch=touch, is_mobile=touch, service_workers="block",
    )
    movies = [
        {
            "source": "archive", "id": str(i), "source_name": SOURCE,
            "title": title, "year": "2023", "remarks": "HD国语",
            "poster": "/missing-art.webp" if i == 3 else ("/lune.webp" if i % 2 else "/earthrise.webp"),
        }
        for i, title in enumerate(TITLES)
    ]
    overrides = {"catalogView": "posters"}
    pending = []

    def reply(route):
        path = urlsplit(route.request.url).path
        if path == "/api/user/view-preferences" and route.request.method == "PATCH":
            overrides["catalogView"] = route.request.post_data_json["mode"]
            pending.append(route)
            return
        values = {
            "/api/session": {"username": "poster-test", "role": "user"},
            "/api/server-config": {"SiteName": "Lune", "FluidSearch": False},
            "/api/plugins": {"plugins": [{"id": "cms:archive", "kind": "playback", "name": SOURCE, "enabled": True}]},
            "/api/sources": [{"key": "archive", "name": SOURCE}],
            "/api/search": {"results": movies},
            "/api/searchhistory": [],
            "/api/home/layout": {"sections": ["catalog"], "defaults": ["catalog"]},
            "/api/source-browser/list": {"items": movies, "meta": {"page": 1, "pagecount": 1}},
            "/api/source-browser/categories": {"categories": []},
            "/api/user/view-preferences": overrides,
        }
        route.fulfill(json=values.get(path, {}))

    ctx.route("**/api/**", reply)
    ctx.route("**/missing-art.webp", lambda route: route.fulfill(status=404))
    page = ctx.new_page()
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    try:
        page.goto(origin + "/search?q=films")
        root = page.locator("html")
        expect(root).to_have_attribute("data-catalog-view", "posters")
        grid = page.locator(".poster-grid")
        cards = grid.get_by_role("link")
        expect(cards).to_have_count(len(TITLES))
        first = cards.nth(0)
        second = cards.nth(1)
        expect(second.get_by_text(TITLES[1], exact=True)).to_have_attribute("title", TITLES[1])
        expect(cards.nth(3).locator(".poster-placeholder")).to_be_visible()
        expect(first.locator(".film-meta-source")).to_have_text(SOURCE)
        expect(first.locator(".film-meta-source")).to_have_css("text-overflow", "ellipsis")
        expect(first.locator(".film-meta")).to_have_css("font-size", "13px")
        assert grid.evaluate("g => g.scrollWidth === g.clientWidth")
        assert page.evaluate("document.documentElement.scrollWidth === window.innerWidth")
        columns = grid.evaluate("g => getComputedStyle(g).gridTemplateColumns.split(' ').length")
        assert columns == 2 if touch else columns >= 5
        cover = first.locator(".poster").bounding_box()
        assert abs(cover["height"] - cover["width"] * 1.5) < 1
        assert abs(first.locator(".film-meta").bounding_box()["y"] - second.locator(".film-meta").bounding_box()["y"]) < 1

        toggle = page.get_by_role("button", name="Poster wall", exact=True)
        expect(toggle).to_have_attribute("aria-pressed", "true")
        if touch:
            box = toggle.bounding_box()
            assert box["width"] >= 44 and box["height"] >= 44
        toggle.focus()
        toggle.press("Space")
        expect(toggle).to_have_attribute("aria-disabled", "true")
        expect(toggle).to_be_focused()
        toggle.press("Space")
        assert len(pending) == 1
        pending.pop().fulfill(json=overrides)
        expect(toggle).to_have_attribute("aria-pressed", "false")
        expect(toggle).to_be_focused()
        expect(root).to_have_attribute("data-catalog-view", "standard")
        if touch:
            toggle.tap()
        else:
            toggle.press("Space")
        expect(toggle).to_have_attribute("aria-disabled", "true")
        pending.pop().fulfill(json=overrides)
        expect(toggle).to_have_attribute("aria-pressed", "true")
        toggle.focus()
        page.keyboard.press("Tab")
        expect(first).to_be_focused()
        expect(first).to_have_css("outline-width", "2px")
        expect(first.locator(".poster-play")).to_have_css("opacity", "1")
        if not touch:
            image = first.locator(".poster img")
            first.hover()
            expect(image).not_to_have_css("transform", "none")
            page.emulate_media(reduced_motion="reduce")
            expect(image).to_have_css("transform", "none")
        if evidence:
            page.screenshot(path=evidence / f"poster-wall-{width}.png")

        page.get_by_role("combobox", name="Layout", exact=True).select_option("list")
        expect(page.locator(".results-list").locator(grid)).to_have_css("display", "flex")
        expect(first.locator(".film-meta")).to_have_css("display", "block")

        for path in ("/", "/?source=archive"):
            page.goto(origin + path)
            expect(root).to_have_attribute("data-catalog-view", "posters")
            home_grid = page.locator(".catalog-section .poster-grid")
            home_cards = home_grid.get_by_role("link")
            expect(home_cards).to_have_count(len(TITLES))
            expect(home_cards.first.locator(".film-meta")).to_have_css("font-size", "13px")
            assert home_grid.evaluate("g => g.scrollWidth === g.clientWidth")
            destination = home_cards.first.get_attribute("href")
            assert destination.startswith("/play?title=" if path == "/" else "/play?source=archive&id=")
        assert not errors, errors
    finally:
        for route in pending:
            route.abort()
        ctx.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("origin")
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        for size in (320, 390, 1366):
            exercise(browser, args.origin.rstrip("/"), size, args.evidence)
        browser.close()
    print("PASS poster wall at 320/390/1366 px in home, single-source browse and search: captions, rows, focus, touch and reduced motion")
