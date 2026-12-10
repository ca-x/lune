#!/usr/bin/env python3
"""Run against Vite or an embedded LUNE build using Chromium and Playwright."""

import os
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


def open_home(browser, origin, suffix, script=""):
    context = browser.new_context(
        user_agent=f"Mozilla/5.0 {suffix}",
        locale="zh-CN",
        viewport={"width": 390, "height": 844},
        is_mobile=True,
        has_touch=True,
        color_scheme="light",
        service_workers="block",
    )
    context.add_init_script(script)
    api = {
        "/api/session": {"username": "mobile-test", "role": "user"},
        "/api/server-config": {"SiteName": "月白"},
        "/api/plugins": {"plugins": [
            {"id": "nas-library", "enabled": True},
            {"id": "cms:local", "kind": "playback", "name": "Fixture", "enabled": True},
        ]},
        "/api/sources": [{"key": "local", "name": "Fixture"}],
        "/api/detail": {
            "source": "local", "source_name": "Fixture", "id": "1", "title": "Fullscreen fixture",
            "episodes_titles": ["01"], "episodes": ["/lazycat-fixture.mp4"],
        },
    }
    context.route("**/api/**", lambda route: route.fulfill(json=api.get(urlsplit(route.request.url).path, {})))
    page = context.new_page()
    page.set_default_timeout(8000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(origin)
    expect(page.locator(".top")).to_be_visible()
    return context, page, errors


def ios(browser, origin):
    context, page, errors = open_home(browser, origin, "Lazycat_103", """
      addEventListener('DOMContentLoaded', () => {
        for (const [name, size] of Object.entries({top:61, right:20, height:32, width:32})) {
          document.documentElement.style.setProperty(`--lzc-client-safearea-view-${name}`, `${size}px`);
        }
      });
    """)
    cdp = context.new_cdp_session(page)
    cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {"top": 59, "bottom": 34, "left": 0, "right": 0}})
    expect(page.locator("html")).to_have_attribute("data-lazycat-mobile", "ios")
    expect(page.locator('meta[name="lzcapp-navigation-bar-scheme"]')).to_have_attribute("content", "statusBarOnly")
    expect(page.locator(".top")).to_have_css("padding-top", "59px")
    expect(page.locator(".bottom-nav")).to_have_css("padding-bottom", "39px")
    toolbar = page.locator(".toolbar").bounding_box()
    assert toolbar["x"] + toolbar["width"] <= 390 - (20 + 32 + 8)
    header = page.locator(".top").bounding_box()
    assert header["y"] == 0 and header["height"] == 112
    assert toolbar["y"] < 61 + 32 and toolbar["y"] + toolbar["height"] > 61
    assert page.locator(".workspace").bounding_box()["y"] >= header["height"]
    search_field = page.locator(".library-intro .search-box").bounding_box()
    submit = page.get_by_role("button", name="提交搜索").bounding_box()
    assert search_field["y"] <= submit["y"] and submit["y"] + submit["height"] <= search_field["y"] + search_field["height"]
    page.get_by_role("button", name="快捷搜索").click()
    search = page.locator(".quick-search-dialog")
    expect(search).to_be_visible()
    assert search.bounding_box()["y"] >= 61 + 32 + 8
    page.keyboard.press("Escape")
    expect(search).to_be_hidden()

    # A WebView already inset below the status bar needs no extra blank row.
    cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {"top": 0}})
    page.evaluate("document.documentElement.style.setProperty('--lzc-client-safearea-view-top', '10px')")
    expect(page.locator(".top")).to_have_css("height", "53px")
    expect(page.locator("html")).to_have_css("scroll-padding-top", "53px")
    toolbar = page.locator(".toolbar").bounding_box()
    assert toolbar["x"] + toolbar["width"] <= 390 - (20 + 32 + 8)

    page.evaluate("document.documentElement.style.setProperty('--lzc-client-safearea-view-top', '34px')")
    expect(page.locator(".top")).to_have_css("height", "67px")
    expect(page.locator("html")).to_have_css("scroll-padding-top", "67px")
    page.evaluate("document.documentElement.style.setProperty('--lzc-client-safearea-view-top', '10px')")

    page.set_viewport_size({"width": 320, "height": 700})
    links = page.locator(".bottom-nav").get_by_role("link")
    expect(links).to_have_count(6)
    targets = links.evaluate_all("links => links.map(link => [link.offsetWidth, link.offsetHeight])")
    assert all(width >= 44 and height >= 48 for width, height in targets)
    assert max(width for width, _ in targets) - min(width for width, _ in targets) <= 1

    page.set_viewport_size({"width": 844, "height": 390})
    cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {"top": 0, "bottom": 21, "left": 44, "right": 44}})
    page.evaluate("""() => {
      document.documentElement.style.setProperty('--lzc-client-safearea-view-top','0px');
      document.documentElement.style.setProperty('--lzc-client-safearea-view-right','44px');
    }""")
    expect(page.locator(".workspace")).to_have_css("padding-left", "44px")
    expect(page.locator(".workspace")).to_have_css("padding-right", "44px")
    toolbar = page.locator(".toolbar").bounding_box()
    assert toolbar["x"] + toolbar["width"] <= 844 - (44 + 32 + 8)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not errors, errors
    context.close()


def android_or_browser(browser, origin, suffix):
    context, page, errors = open_home(browser, origin, suffix, """
      window.bridgeCalls = [];
      window.lzc_window = {
        EnableWebviewResize: value => bridgeCalls.push(['resize', value]),
        SetStatusBarColor: value => bridgeCalls.push(['color', value]),
      };
    """)
    page.evaluate("""() => {
      localStorage.setItem('lune.theme','dark');
      window.dispatchEvent(new StorageEvent('storage'));
    }""")
    expect(page.locator("html")).to_have_attribute("data-theme", "dark")
    calls = page.evaluate("window.bridgeCalls")
    if suffix == "Lazycat_101":
        expect(page.locator("html")).to_have_attribute("data-lazycat-mobile", "android")
        assert calls.count(["resize", True]) == 1
        assert calls[-1] == ["color", "#141415"]
        cdp = context.new_cdp_session(page)
        cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {"top": 48}})
        expect(page.locator('meta[name="viewport"]')).not_to_have_attribute("content", "width=device-width, initial-scale=1, viewport-fit=cover")
        expect(page.locator(".top")).to_have_css("padding-top", "0px")
        expect(page.locator(".top")).to_have_css("height", "53px")
        expect(page.locator("html")).to_have_css("scroll-padding-top", "53px")
        assert page.locator(".workspace").bounding_box()["y"] >= 53
        for button in page.locator(".top .toolbar .icon-btn").all():
            rect = button.bounding_box()
            assert rect and rect["width"] >= 44 and rect["height"] >= 44
    else:
        assert page.locator("[data-lazycat-mobile]").count() == 0
        assert not calls
    assert not errors, errors
    context.close()


FULLSCREEN_BRIDGE = """
  window.nativeFull = false;
  window.nativeCalls = [];
  window.nativeBridge = {
    GetFullScreenStatus() {
      nativeCalls.push('status');
      return nativeFull;
    },
    SetFullScreen() {
      nativeCalls.push('enter');
      if (window.holdEnter) return new Promise(resolve => {
        window.finishEnter = () => { nativeFull = true; resolve(); };
      });
      nativeFull = true;
    },
    CancelFullScreen() {
      nativeCalls.push('exit');
      nativeFull = false;
    },
  };
  // Older iOS WebShell reports status via the SDK callback and returns void.
  window.webkit = { messageHandlers: {
    GetFullScreenStatus: { postMessage({funcUniqueID}) {
      const status = nativeBridge.GetFullScreenStatus();
      setTimeout(() => window.lzcAppSdk_sendCallBackFunc(funcUniqueID, status), 0);
    } },
    SetFullScreen: { postMessage() { return nativeBridge.SetFullScreen(); } },
    CancelFullScreen: { postMessage() { return nativeBridge.CancelFullScreen(); } },
  } };
  window.android = nativeBridge;
"""


def player_fullscreen(browser, origin, clip, suffix):
    context, page, errors = open_home(browser, origin, suffix, FULLSCREEN_BRIDGE)
    context.route("**/lazycat-fixture.mp4", lambda route: route.fulfill(path=clip, content_type="video/mp4"))
    page.goto(origin + "/play?source=local&id=1")
    button = page.get_by_role("button", name="网页全屏", exact=True)
    stage = page.locator(".cinema-stage")
    expect(button).to_be_visible()

    def toggle(active):
        button.press("Space")
        expect(button).to_have_attribute("aria-pressed", str(active).lower())

    if not suffix:
        toggle(True)
        toggle(False)
        assert page.evaluate("nativeCalls.length === 0")
    else:
        page.evaluate("nativeFull = true")
        toggle(True)
        page.wait_for_function("nativeCalls.includes('status')")
        toggle(False)
        assert page.evaluate("nativeFull && !nativeCalls.includes('exit')")

        page.evaluate("nativeFull = false; nativeCalls.length = 0")
        toggle(True)
        page.wait_for_function("nativeFull && nativeCalls.includes('enter')")
        button.press("Escape")
        expect(button).to_have_attribute("aria-pressed", "false")
        page.wait_for_function("!nativeFull && nativeCalls.includes('exit')")

        page.evaluate("window.holdEnter = true; nativeCalls.length = 0")
        toggle(True)
        page.wait_for_function("typeof window.finishEnter === 'function'")
        page.evaluate("""() => {
          history.pushState(null, '', '/');
          dispatchEvent(new PopStateEvent('popstate'));
        }""")
        expect(stage).to_have_count(0)
        page.evaluate("finishEnter()")
        page.wait_for_function("!nativeFull && nativeCalls.includes('exit')")
        assert page.evaluate("nativeCalls.join(',')") == "status,enter,exit"

        if suffix == "Lazycat_101":
            page.goto(origin + "/play?source=local&id=1")
            page.evaluate("delete window.android")
            toggle(True)
            page.evaluate("window.android = nativeBridge")
            page.wait_for_function("nativeFull && nativeCalls.includes('enter')")
            toggle(False)
            page.wait_for_function("!nativeFull && nativeCalls.includes('exit')")
    assert not errors, errors
    context.close()


def tracking_updates(browser, origin):
    context, page, errors = open_home(browser, origin, "Lazycat_103")
    timestamp = round(time.time() * 1000)
    notice = {
        "title": "更新测试剧集",
        "source_name": "Fixture",
        "type": "episodes",
        "titleKey": "local+series+id",
        "previous": 4,
        "latest": 7,
        "episode": 5,
        "read": False,
        "revision": "episodes:7",
        "time": timestamp,
    }
    legacy = {**notice, "title": "已归档剧集", "time": timestamp - 1000, "read": True}
    del legacy["episode"]
    missing = {
        **notice,
        "title": "已停用片源",
        "titleKey": "offline+id",
        "time": timestamp - 2000,
        "read": True,
    }
    dashboard = {
        "series": {"local+following": {
            "title": "关注测试剧集", "source_name": "Fixture", "episodes": 3, "save_time": timestamp,
        }},
        "releases": {},
        "notifications": {"new": notice, "legacy": legacy, "missing": missing},
    }
    attempts = []

    def read(route):
        assert route.request.method == "PUT"
        attempts.append(route.request.post_data_json)
        if len(attempts) == 1:
            return route.fulfill(status=503, json={"error": "Fixture is temporarily unavailable"})
        notice["read"] = True
        return route.fulfill(json={"success": True})

    def remove_follow(route):
        assert route.request.method == "DELETE"
        del dashboard["series"]["local+following"]
        return route.fulfill(json={"success": True})

    context.route("**/api/tracking", lambda route: route.fulfill(json=dashboard))
    context.route("**/api/tracking/read", read)
    context.route("**/api/tracking/series?*", remove_follow)
    page.set_viewport_size({"width": 320, "height": 700})
    page.reload()
    account = page.get_by_role("button", name="账户菜单", exact=True)
    expect(account).to_have_accessible_description("1 条未读提醒")
    expect(account.locator(".account-unread-dot")).to_be_visible()
    account.press("Enter")
    reminders = page.get_by_role("link", name="追更与提醒 1 条未读提醒", exact=True)
    expect(reminders).to_have_attribute("href", "/play-stats?section=tracking")
    reminders.click()
    updates = page.get_by_role("region", name="更新通知")
    episode = updates.get_by_role("link", name="播放第 5 集 · 更新测试剧集")
    expect(episode).to_have_attribute("href", "/play?source=local&id=series%2Bid&episode=5")
    expect(updates.get_by_role("link", name="查看剧集 · 已归档剧集")).to_have_attribute(
        "href", "/play?source=local&id=series%2Bid"
    )
    disabled = updates.get_by_role("listitem").filter(has_text="已停用片源")
    expect(disabled).to_contain_text("片源不可用")
    expect(disabled.get_by_role("link")).to_have_count(0)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert episode.bounding_box()["height"] >= 44
    unread = page.locator('.profile-nav [aria-current]').get_by_label("1 条未读")
    expect(unread).to_be_visible()

    mark = updates.get_by_role("button", name="标为已读 · 更新测试剧集", exact=True)
    mark.focus()
    page.keyboard.press("Enter")
    expect(updates.get_by_role("alert")).to_contain_text("未能确认更改")
    expect(mark).to_be_focused()
    page.keyboard.press("Enter")
    expect(updates.get_by_role("button", name="已读 · 更新测试剧集", exact=True)).to_be_focused()
    expect(unread).to_have_count(0)
    expect(account.locator(".account-unread-dot")).to_have_count(0)
    assert attempts == [{"key": "new", "revision": "episodes:7"}] * 2
    page.get_by_role("button", name="取消关注 · 关注测试剧集").press("Enter")
    expect(page.get_by_role("heading", name="已关注")).to_be_focused()
    expect(page.get_by_text("关注测试剧集", exact=True)).to_have_count(0)
    episode.click()
    expect(page).to_have_url(origin + "/play?source=local&id=series%2Bid&episode=5")
    assert not errors, errors
    context.close()


if __name__ == "__main__":
    with TemporaryDirectory() as directory, sync_playwright() as playwright:
        clip = Path(directory) / "fixture.mp4"
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "color=s=160x90:r=2",
            "-t", "3", "-c:v", "libx264", "-movflags", "+faststart", str(clip),
        ], check=True)
        browser = playwright.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        ios(browser, sys.argv[1])
        for suffix in ("Lazycat_101", "LazyCatClientDesktop", ""):
            android_or_browser(browser, sys.argv[1], suffix)
        for suffix in ("Lazycat_101", "Lazycat_103", ""):
            player_fullscreen(browser, sys.argv[1], clip, suffix)
        tracking_updates(browser, sys.argv[1])
        browser.close()
    print("LazyCat mobile safe areas, native fullscreen lifecycle, bridge isolation and reminders passed.")
