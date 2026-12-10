"""Check workspace scrolling and contrast against Vite or the built app."""

import os
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright


fixture = runpy.run_path(str(Path(__file__).with_name("player-tools") / "playback.browser.py"))


def exercise(browser, origin, clip, width):
    ctx, page, _, errors = fixture["session"](browser, origin, clip,
        context_options={"viewport": {"width": width, "height": 800}})
    viewport = page.get_by_role("region", name="Page content", exact=True)
    top = page.locator("header.top")
    page.evaluate("""() => {
        const tail = document.createElement('div');
        tail.style.height = '180vh';
        document.querySelector('#content').append(tail);
    }""")
    geometry = viewport.evaluate("""el => {
        const box = el.getBoundingClientRect();
        return { top: box.top, bottom: box.bottom, gutter: el.offsetWidth - el.clientWidth,
            client: el.clientWidth, scroll: el.scrollWidth };
    }""")
    header = top.bounding_box()
    assert abs(geometry["top"] - header["y"] - header["height"]) < 1
    assert header["width"] == width and abs(geometry["bottom"] - 800) < 1
    assert geometry["gutter"] > 0 and geometry["scroll"] <= geometry["client"]
    assert page.evaluate("document.activeElement === document.body")
    page.keyboard.press("PageDown")
    page.wait_for_function("document.querySelector('.workspace-scroll').scrollTop > 0")
    expect(viewport).to_be_focused()
    assert page.evaluate("document.scrollingElement.scrollTop === 0")
    assert top.bounding_box()["y"] == header["y"]

    before = viewport.evaluate("el => el.scrollTop")
    page.get_by_role("button", name="Quick search", exact=True).click()
    dialog = page.get_by_role("dialog", name="Quick search", exact=True)
    expect(dialog).to_be_visible()
    expect(viewport).to_have_css("overflow-y", "hidden")
    page.get_by_role("button", name="Close", exact=True).click()
    expect(dialog).to_have_count(0)
    expect(viewport).to_have_css("overflow-y", "auto")
    assert viewport.evaluate("el => el.scrollTop") >= before

    contrasts = viewport.evaluate("""el => {
        const root = document.documentElement;
        const canvas = document.createElement('canvas');
        const ctx = canvas.getContext('2d');
        function luminance(css) {
            ctx.clearRect(0, 0, 1, 1);
            ctx.fillStyle = css;
            ctx.fillRect(0, 0, 1, 1);
            const rgb = [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3).map(n => n / 255);
            return rgb.map(n => n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4)
                .reduce((total, n, i) => total + n * [0.2126, 0.7152, 0.0722][i], 0);
        }
        const values = [];
        for (const theme of ['light', 'dark']) {
            root.dataset.theme = theme;
            for (const palette of ['moon', 'tide', 'amber']) {
                root.dataset.palette = palette;
                const css = getComputedStyle(el).scrollbarColor;
                const [thumb, track] = css.match(/(?:rgb|color)\\([^)]+\\)/g);
                const levels = [luminance(thumb), luminance(track)].sort((a, b) => a - b);
                values.push({ css, contrast: (levels[1] + 0.05) / (levels[0] + 0.05) });
            }
        }
        return values;
    }""")
    assert len({item["css"] for item in contrasts}) == 6
    assert min(item["contrast"] for item in contrasts) >= 3, contrasts
    page.emulate_media(forced_colors="active")
    expect(viewport).to_have_css("scrollbar-color", "auto")
    assert not errors, errors
    ctx.close()


if __name__ == "__main__":
    origin = sys.argv[1].rstrip("/")
    with TemporaryDirectory() as directory, sync_playwright() as pw:
        clip = fixture["make_clip"](Path(directory) / "fixture.mp4")
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROME_BIN"))
        for width in (320, 390, 1366):
            exercise(browser, origin, clip, width)
        browser.close()
    print("Passed native scrollbar geometry at 320, 390 and 1366 px, keyboard scrolling, dialog locks and theme contrast.")
