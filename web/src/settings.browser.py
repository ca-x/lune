import os
import sys
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


def exercise(browser, origin, width, locale):
    page = browser.new_page(locale=locale, viewport={"width": width, "height": 820},
                            color_scheme="dark" if width < 400 else "light")
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(5000)
    config = {"SiteConfig": {"SiteName": "Lune"}}

    def handle(route):
        nonlocal config
        path = urlsplit(route.request.url).path
        if path == "/api/admin/config_file" and route.request.method == "PUT":
            config = route.request.post_data_json
        route.fulfill(headers={"etag": '"test"'}, json={
            "/api/session": dict(username="root", role="owner", admin=True),
            "/api/license/site": {"status": "ok"},
            "/api/server-config": {"SiteName": "Lune"},
            "/api/user/profile": dict(username="root", loginName="root", canRename=True,
                                      usernameSuggestions=[], nickname="", avatar=None),
            "/api/admin/config_file": config,
            "/api/plugins": {"plugins": []},
            "/api/sources": [],
        }.get(path, {}))

    page.route("**/api/**", handle)
    page.goto(f"{origin}/admin?section=config")
    group = page.locator(".admin-settings-section")
    playback = group.get_by_role("tab", name="视频播放" if locale == "zh-CN" else "Playback", exact=True)
    playback.click()
    slider = group.locator('input[type="range"]').first
    expect(slider).to_be_visible()
    assert page.evaluate("""() => {
        const root = document.documentElement;
        const viewport = document.querySelector('.workspace-scroll');
        return getComputedStyle(root).overflowY === 'hidden' &&
            root.clientWidth === innerWidth && viewport.scrollHeight > viewport.clientHeight;
    }""")
    group.get_by_label("看完剧集后清理" if locale == "zh-CN" else "Clear watched episodes").check()
    group.get_by_label("剧集保留时长" if locale == "zh-CN" else "Episode retention", exact=True).fill("3")
    group.get_by_label("剧集时间单位" if locale == "zh-CN" else "Episode time unit").select_option("days")
    slider.press("ArrowRight")
    expect(slider).to_have_attribute("aria-valuetext", "91%")
    save = group.locator('.admin-settings-save[data-dirty] button[type="submit"]')
    expect(save).to_be_in_viewport()
    for checkbox in group.locator('.check-label input[type="checkbox"]').all():
        if checkbox.is_visible():
            bounds = checkbox.bounding_box()
            assert 14 <= bounds["width"] <= 24 and 14 <= bounds["height"] <= 24, bounds
    with page.expect_request(lambda request: request.method == "PUT" and
                             urlsplit(request.url).path == "/api/admin/config_file") as update:
        save.click()
    assert update.value.headers.get("if-match") == '"test"'
    expect(save).to_have_count(0)
    assert config["VideoCacheConfig"]["watchedEpisode"] == {"enabled": True, "amount": 3, "unit": "days"}
    assert config["SiteConfig"]["EpisodeWatchedPercent"] == 91
    assert config["SiteConfig"]["SiteName"] == "Lune"
    page.reload()
    playback.click()
    expect(slider).to_have_attribute("aria-valuetext", "91%")
    for section in ["account", "settings"]:
        page.goto(f"{origin}/play-stats?section={section}")
        expect(page.locator(".account-fields" if section == "account" else ".local-routes").first).to_be_visible()
        expect(page.locator(".profile-nav a[aria-current]")).to_be_in_viewport(ratio=0.98)
        assert page.locator(".lune-profile").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
        if section == "account":
            tabs = page.locator(".lune-profile [role=tab]")
            expect(tabs).to_have_count(4)
            for tab in tabs.all():
                assert tab.bounding_box()["height"] >= 44
    assert not errors, errors
    page.close()


with sync_playwright() as runner:
    browser = runner.chromium.launch(executable_path=os.getenv("CHROME_BIN"))
    for size, language in [(1280, "en-US"), (390, "zh-CN"), (320, "en-US")]:
        exercise(browser, sys.argv[1], size, language)
