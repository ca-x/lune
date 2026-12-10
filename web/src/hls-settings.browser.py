"""Run against Vite or built LUNE with Playwright and CHROME_BIN set if needed."""

import os
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright


def exercise(browser, origin, mobile=False, screenshots=None):
    locale = "zh-CN" if mobile else "en-US"
    ctx = browser.new_context(
        viewport={"width": 390 if mobile else 1366, "height": 844 if mobile else 900},
        is_mobile=mobile,
        has_touch=mobile,
        locale=locale,
        color_scheme="dark" if mobile else "light",
        service_workers="block",
    )
    page = ctx.new_page()
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    plugins = [
        {"id": "hls-ad-filter", "enabled": True, "kind": "tool"},
        {"id": "hls-ad-fingerprint", "enabled": False, "kind": "tool"},
    ]
    settings = {"automatic": True, "keywordPreset": False, "keywordPresetSupported": True, "rules": [], "manualSupported": True}

    def text(en, zh):
        return zh if mobile else en

    def route_api(route):
        request = route.request
        url = urlsplit(request.url)
        if url.path == "/api/plugins" and request.method == "PUT":
            change = request.post_data_json
            next(item for item in plugins if item["id"] == change["id"]).update(change)
            return route.fulfill(json=change)
        if url.path == "/api/hls-ad-filter/settings":
            assert parse_qs(url.query)["expectedUser"] == ["hls-test"]
            if request.method == "PUT":
                reply = request.post_data_json
                assert set(reply) == {"automatic", "keywordPreset", "rules"}
                if any(rule["pattern"] == "[" for rule in reply["rules"]):
                    return route.fulfill(status=400, json={"error": "Invalid regular expression in ad rule 1"})
                settings.update(reply)
            return route.fulfill(json=settings)
        data = {
            "/api/session": {"username": "hls-test", "role": "user"},
            "/api/license/site": {"status": "ok"},
            "/api/server-config": {"SiteName": "Lune"},
            "/api/user/view-preferences": {"catalogView": None, "playerView": None},
            "/api/plugins": {"plugins": plugins},
            "/api/sources": [{"key": "fixture", "name": text("Example films", "演示片库")}],
        }
        route.fulfill(json=data.get(url.path, {}))

    ctx.route("**/api/**", route_api)
    page.goto(f"{origin}/plugins")
    page.get_by_role("link", name=text("HLS ad filter settings", "HLS 去广告设置"), exact=True).click()
    expect(page).to_have_url(f"{origin}/hls-ad-filter")
    master = page.get_by_role("switch", name=text("Enable HLS ad filtering", "启用 HLS 去广告"))
    learning = page.get_by_role("switch", name=text("Learn ad fingerprints automatically", "自动学习广告指纹"))
    automatic = page.get_by_role("switch", name=text("Detect ads automatically", "自动识别广告"))
    keywords = page.get_by_role("switch", name=text("Built-in ad keywords", "内置广告关键词"))
    add_rule = page.get_by_role("button", name=text("Add rule", "添加规则"))
    save = page.get_by_role("button", name=text("Save settings", "保存设置"))
    expect(master).to_be_checked()
    master.press("Space")
    expect(master).to_be_checked(checked=False)
    expect(learning).to_be_disabled()
    expect(keywords).to_be_checked(checked=False)
    keywords.press("Space")
    expect(keywords).to_be_checked()
    master.press("Space")
    expect(learning).to_be_enabled()
    learning.press("Space")
    expect(learning).to_be_checked()
    automatic.press("Space")
    expect(automatic).to_be_checked(checked=False)
    expect(learning).to_be_checked()
    expect(learning).to_be_disabled()

    add_rule.click()
    source = page.get_by_role("combobox", name=text("Source", "片源"), exact=True)
    kind = page.get_by_role("combobox", name=text("Match type", "匹配方式"), exact=True)
    pattern = page.get_by_role("textbox", name=text("Pattern", "匹配内容"), exact=True)
    expect(source).to_be_focused()
    expect(source).to_have_value("fixture")
    kind.select_option("regex")
    pattern.fill("测" * 86)
    save.click()
    expect(pattern).to_be_focused()
    expect(pattern).to_have_attribute("aria-invalid", "true")
    assert not settings["rules"]
    pattern.fill("[")
    save.click()
    expect(page.get_by_role("alert")).to_contain_text(text("The regular expression is invalid.", "正则表达式无效"))
    expect(pattern).to_be_focused()
    expect(pattern).to_have_value("[")
    assert not settings["rules"]
    pattern.fill(r"/ad_[0-9]+\.ts$")
    if screenshots:
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        pattern.blur()
        page.evaluate("window.scrollTo(0, 0)")
        page.screenshot(path=screenshots / ("hls-settings-mobile.png" if mobile else "hls-settings-desktop.png"), animations="disabled")
        if mobile:
            page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)")
            page.screenshot(path=screenshots / "hls-settings-mobile-rules.png", animations="disabled")
    save.click()
    expect(page.get_by_text(text("Settings saved.", "设置已保存。"))).to_be_visible()
    assert settings["automatic"] is False
    assert settings["keywordPreset"] is True
    assert settings["rules"] == [{"source": "fixture", "kind": "regex", "pattern": r"/ad_[0-9]+\.ts$"}]

    page.reload()
    expect(pattern).to_have_value(settings["rules"][0]["pattern"])
    expect(keywords).to_be_checked()
    page.get_by_role("button", name=text("Remove rule 1", "删除规则 1")).click()
    expect(add_rule).to_be_focused()
    save.click()
    expect(page.get_by_text(text("Settings saved.", "设置已保存。"))).to_be_visible()
    assert settings["rules"] == []

    settings["manualSupported"] = False
    settings["keywordPresetSupported"] = False
    settings["rules"] = [{"source": "retired", "kind": "contains", "pattern": "/ads/"}]
    page.reload()
    expect(page.get_by_role("link", name=text("Open plugin market", "打开插件市场"))).to_be_visible()
    expect(pattern).to_be_disabled()
    expect(source).to_have_value("retired")
    expect(add_rule).to_have_count(0)
    expect(keywords).to_have_count(0)
    automatic.press("Space")
    save.click()
    expect(page.get_by_text(text("Settings saved.", "设置已保存。"))).to_be_visible()
    assert settings["automatic"] and settings["rules"][0]["source"] == "retired"
    expect(learning).to_be_checked()
    expect(learning).to_be_enabled()

    plugins.clear()
    page.reload()
    expect(page.get_by_role("heading", name=text("HLS ad filter unavailable", "HLS 去广告插件不可用"))).to_be_visible()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not errors, errors
    ctx.close()


if __name__ == "__main__":
    origin = sys.argv[1].rstrip("/")
    screenshots = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        for mobile in (False, True):
            exercise(browser, origin, mobile, screenshots)
        browser.close()
    print("Passed HLS settings navigation, switches, manual validation, save, deletion, and older plugin handling on desktop and mobile.")
