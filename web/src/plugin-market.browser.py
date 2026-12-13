import os
import sys
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


def exercise(browser, origin, reduced):
    page = browser.new_page(locale="zh-CN", reduced_motion="reduce" if reduced else "no-preference",
                            viewport={"width": 390 if reduced else 1300, "height": 850})
    plugin = dict(id="parental-control", name="家长控制", description="test", repository="ca-x/test",
                  version="1.0.0", supported=True, license="professional")
    settings = dict(schedule=dict(hours=0, selected={}), checked=0, results={})

    def handle(route):
        path = urlsplit(route.request.url).path
        if path.endswith("/updates") and route.request.method == "PUT":
            settings["schedule"] = route.request.post_data_json
        route.fulfill(json={
            "/api/session": dict(username="root", role="owner"),
            "/api/license/site": {"status": "ok"},
            "/api/server-config": {"SiteName": "Lune"},
            "/api/plugins": {"plugins": []},
            "/api/sources": [],
            "/api/plugins/market": dict(plugins=[plugin], installed=[plugin], licensed=True),
            "/api/plugins/market/network": dict(download=[], githubRelease=[]),
            "/api/plugins/market/updates": settings,
        }.get(path, {}))

    page.route("**/api/**", handle)
    page.goto(f"{origin}/plugins?tab=market")
    button = page.locator(".market-refresh")
    button.click()
    expect(button).to_have_attribute("data-pending", "true", timeout=500)
    expect(button.locator("svg")).to_have_css("animation-name", "none" if reduced else "market-refresh", timeout=500)
    expect(button.locator("svg")).to_have_css("animation-name", "none")
    section = page.locator(".market-updates")
    section.locator("summary").click()
    section.locator("select").select_option("6")
    choice = section.locator(".market-update-choice")
    box = choice.locator("input")
    bounds = box.bounding_box()
    assert 14 <= bounds["width"] <= 24 and 14 <= bounds["height"] <= 24, bounds
    text = choice.evaluate('''label => {
        const range = document.createRange();
        range.selectNodeContents(label.querySelector('input').nextSibling);
        return range.getBoundingClientRect().toJSON();
    }''')
    assert 0 < text["left"] - bounds["x"] - bounds["width"] <= 20, (text, bounds)
    assert abs(text["top"] + text["height"] / 2 - bounds["y"] - bounds["height"] / 2) < 4
    choice.click()
    expect(box).to_be_checked()
    section.locator("button").click()
    expect(section.get_by_role("status")).to_be_visible()
    assert settings["schedule"] == dict(hours=6, selected={"parental-control": "ca-x/test"})
    page.close()


with sync_playwright() as runner:
    browser = runner.chromium.launch(executable_path=os.getenv("CHROME_BIN"))
    for reduced in (False, True):
        exercise(browser, sys.argv[1], reduced)
