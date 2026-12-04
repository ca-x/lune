"""Verify device exports with real Lune, Chromium, and signed HLS mirrors.

uv run --with playwright python web/src/player-tools/smart-download.browser.py BINARY --dist DIST --chromium CHROME
"""

import argparse
import hashlib
import json
import runpy
import subprocess
import time
import zipfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).with_name("aggregate.browser.py")))
DOWNLOAD_MIRRORS = "Download via verified segment mirrors"


class MediaOrigins(shared["FixtureHandler"]):
    def do_GET(self):
        path = urlsplit(self.path).path
        lane, _, name = path[1:].partition("/")
        if lane == "cms":
            base = self.server.origin + "/primary/"
            master = "master.m3u8" + self.server.mirror_revision
            row = {"vod_id": 71, "vod_name": "Lunar Orbit", "vod_year": "2026",
                   "vod_play_url": "#".join(label + "$" + base + filename for label, filename in [
                       ("01", master), ("02", "film.mp4"), ("03", "partial.m3u8")])}
            self.reply(json.dumps({"list": [row], "page": 1, "pagecount": 1}).encode(), "application/json")
        elif lane in {"primary", "replica"}:
            if name.endswith(".ts"):
                read = {"lane": lane, "name": name, "range": self.headers.get("Range"), "start": time.monotonic()}
                self.server.reads.append(read)
                try:
                    time.sleep(0.10)
                    self.media(self.server.media_dir / lane / name)
                finally:
                    read["end"] = time.monotonic()
            else:
                self.media(self.server.media_dir / lane / name)
        else:
            super().do_GET()


def configure(app, upstream):
    upstream.mirror_revision = ""
    primary = upstream.media_dir / "primary"
    replica = upstream.media_dir / "replica"
    primary.mkdir()
    replica.mkdir()
    subprocess.run([
        "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=24", "-t", "4",
        "-c:v", "libx264", "-threads", "1", "-g", "48", "-sc_threshold", "0", "-b:v", "3M",
        "-movflags", "+faststart", str(primary / "film.mp4"),
    ], check=True)
    subprocess.run([
        "ffmpeg", "-v", "error", "-i", str(primary / "film.mp4"), "-c", "copy", "-hls_time", "2",
        "-hls_list_size", "0", "-hls_segment_filename", str(primary / "part%d.ts"), str(primary / "media.m3u8"),
    ], check=True)
    (primary / "master.m3u8").write_text("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=3200000\nmedia.m3u8\n")
    (primary / "partial.m3u8").write_text((primary / "media.m3u8").read_text().replace("part1.ts", "unlisted.ts"))
    (primary / "unlisted.ts").write_bytes((primary / "part1.ts").read_bytes())
    chunks = {path.name: path.read_bytes() for path in sorted(primary.glob("part*.ts"))}
    assert len(chunks) == 2 and all(262144 <= len(data) <= 4194304 for data in chunks.values())
    for name, data in chunks.items():
        (replica / name).write_bytes(data)
    origin = upstream.origin
    config = upstream.config()
    config["api_site"] = {"verified": {"name": "Verified", "api": origin + "/cms/verified"}}
    config["VerifiedHlsMirrors"] = {"verified": {
        "enabled": True,
        "playlists": [origin + "/primary/partial.m3u8", *[
            origin + "/primary/master.m3u8" + revision
            for revision in ("", "?test=replica", "?test=both", "?test=playback")
        ]],
        "segments": {origin + "/primary/" + name: {
            "mirrors": [origin + "/replica/" + name], "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
        } for name, data in chunks.items()},
    }}
    app.login().close()
    app.client.json(shared["CONFIG"], method="PUT", data=config)
    return chunks


def open_download(app, page, episode, labels, can_save=True):
    page.goto(app.client.origin + f"/play?source=verified&id=71&episode={episode}")
    page.locator(".art-video-player").hover()
    page.get_by_role("button", name=labels[0], exact=True).click()
    page.get_by_role("button", name=labels[1], exact=True).click()
    page.get_by_role("button", name=labels[2], exact=True).click()
    if can_save:
        expect(page.get_by_role("button", name=labels[3], exact=True)).to_be_visible()


def check_zip(download, chunks):
    assert download.suggested_filename.endswith(".zip")
    with zipfile.ZipFile(download.path()) as result:
        assert result.testzip() is None
        manifest = result.read("index.m3u8").decode()
        assert [line for line in manifest.splitlines() if line and not line.startswith("#")] == ["media/1.ts", "media/2.ts"]
        assert "#EXT-X-ENDLIST" in manifest
        for index, (name, data) in enumerate(chunks.items(), 1):
            digest = hashlib.sha256(result.read(f"media/{index}.ts")).hexdigest()
            assert digest == hashlib.sha256(data).hexdigest(), (name, digest)
    return hashlib.sha256(download.path().read_bytes()).hexdigest()


def run(app, upstream, browser, options, chunks):
    def download_only(route):
        if route.request.resource_type == "fetch":
            route.continue_()
        else:
            route.abort()

    ctx, page, errors, _ = shared["launch"](app, browser, options, "en-US", 1280, save_data=False)
    ctx.add_init_script("""window.showSaveFilePicker = undefined;
      window.testConnection = Object.assign(new EventTarget(), {saveData: false, effectiveType: '4g'});
      Object.defineProperty(navigator, 'connection', {value: window.testConnection});""")
    # Keep playback requests out of the upstream download counts.
    ctx.route("**/*.ts", download_only)
    labels = ("Player settings", "Video downloads", "Check available formats", "Save to device")
    try:
        page.goto(app.client.origin + "/plugins")
        settings = page.get_by_role("button", name="Smart source selection settings")
        settings.press("Enter")
        expect(settings).to_have_attribute("aria-expanded", "true")
        expect(settings).to_be_focused()
        parallel = page.get_by_role("switch", name="Prepare sources in parallel")
        mirror_default = page.get_by_role("switch", name="Use verified segment mirrors by default")
        expect(parallel).not_to_be_checked()
        expect(mirror_default).not_to_be_checked()
        parallel.press("Space")
        mirror_default.press("Space")
        page.reload()
        settings.click()
        expect(parallel).to_be_checked()
        expect(mirror_default).to_be_checked()
        if options.evidence:
            page.locator("li").filter(has=settings).screenshot(path=options.evidence / "smart-settings-desktop-en.png")
        print("PASS keyboard settings disclosure and both browser preferences persisted", flush=True)

        open_download(app, page, 1, labels)
        route = page.get_by_role("checkbox", name=DOWNLOAD_MIRRORS)
        expect(route).to_be_checked()
        assert not upstream.reads, upstream.reads
        if options.evidence:
            page.locator(".player-tools").screenshot(path=options.evidence / "smart-download-desktop-en.png")
        save = page.get_by_role("button", name=labels[3], exact=True)
        with page.expect_download() as first:
            save.click()
        digest = check_zip(first.value, chunks)
        for name, data in chunks.items():
            requests = [r for r in upstream.reads if r["name"] == name]
            primary = next(r for r in requests if r["lane"] == "primary")
            mirror = next(r for r in requests if r["lane"] == "replica")
            half = len(data) // 2
            assert len(requests) == 2 and primary["range"] == f"bytes=0-{half - 1}"
            assert mirror["range"] == f"bytes={half}-{len(data) - 1}"
            assert max(primary["start"], mirror["start"]) < min(primary["end"], mirror["end"]), requests
            print(f"PASS {name}: concurrent ranges {primary['range']} + {mirror['range']}, SHA-256 {hashlib.sha256(data).hexdigest()}", flush=True)
        expect(page.get_by_text("File saved.")).to_be_visible()
        print(f"PASS browser saved matching ZIP, SHA-256 {digest}", flush=True)

        upstream.reads.clear()
        with page.expect_download() as warm:
            save.click()
        assert check_zip(warm.value, chunks) == digest and not upstream.reads, upstream.reads
        print("PASS a warm export reads verified bytes without segment requests to either origin", flush=True)

        # Each failure case starts with a fresh signed playlist scope and cold segment keys.
        name, data = next(iter(chunks.items()))
        (upstream.media_dir / "replica" / name).write_bytes(bytes(b ^ 0xff for b in data))
        upstream.mirror_revision = "?test=replica"
        open_download(app, page, 1, labels)
        with page.expect_download() as fallback:
            save.click()
        assert check_zip(fallback.value, chunks) == digest
        assert any(r["name"] == name and r["lane"] == "primary" and r["range"] is None for r in upstream.reads)
        print("PASS same-length wrong replica rejected, verified primary recovered identical ZIP", flush=True)

        primary_file = upstream.media_dir / "primary" / name
        published = []
        upstream.mirror_revision = "?test=both"
        open_download(app, page, 1, labels)
        page.on("download", lambda item: published.append(item.suggested_filename))
        try:
            primary_file.write_bytes((upstream.media_dir / "replica" / name).read_bytes())
            save.click()
            expect(page.get_by_text("The connection kept dropping.", exact=False)).to_be_visible(timeout=12000)
            assert not published, published
        finally:
            primary_file.write_bytes(data)
        print("PASS when both lanes return wrong bytes no partial file is published", flush=True)

        upstream.reads.clear()
        expect(route).to_be_enabled()
        route.uncheck()
        with page.expect_download() as ordinary:
            save.click()
        assert check_zip(ordinary.value, chunks) == digest
        assert upstream.reads and all(r["lane"] == "primary" for r in upstream.reads)
        print("PASS explicit original route saves byte-identical content with zero replica reads", flush=True)

        page.evaluate("testConnection.saveData = true; testConnection.dispatchEvent(new Event('change'))")
        expect(route).to_have_count(0)
        expect(page.get_by_role("button", name=labels[2], exact=True)).to_be_visible()
        open_download(app, page, 3, labels)
        expect(route).to_have_count(0)
        expect(page.get_by_text("Verified mirrors are unavailable for this playlist.", exact=False)).to_be_visible()
        open_download(app, page, 2, labels)
        expect(route).to_have_count(0)
        with page.expect_download() as mp4:
            save.click()
        assert mp4.value.suggested_filename.endswith(".mp4")
        assert mp4.value.path().read_bytes() == (upstream.media_dir / "primary" / "film.mp4").read_bytes()
        assert not errors, errors
        print("PASS incomplete verification hides mirror export, ordinary MP4 saves the original bytes", flush=True)

        (upstream.media_dir / "replica" / name).write_bytes(data)
        ctx.unroute("**/*.ts", download_only)
        upstream.reads.clear()
        upstream.mirror_revision = "?test=playback"
        page.goto(app.client.origin + "/play?source=verified&id=71&episode=1")
        page.wait_for_function("document.querySelector('video')?.readyState >= 2")
        video = page.locator("video")
        video.press("Space")
        assert shared["frames"](page)[1] > 2
        assert any(r["lane"] == "replica" for r in upstream.reads)
        page.locator(".art-video-player").hover()
        page.get_by_role("button", name="Player settings", exact=True).click()
        playback = page.get_by_role("checkbox", name="Verified segment mirrors", exact=True)
        expect(playback).to_be_checked()
        video.evaluate("v => { v.pause(); v.currentTime = 1.25 }")
        page.wait_for_function("!document.querySelector('video')?.seeking")
        playback.uncheck()
        page.wait_for_function("""() => {
            const v = document.querySelector('video');
            return v?.readyState >= 2 && v.paused && Math.abs(v.currentTime - 1.25) < 0.15;
        }""")
        page.get_by_role("button", name="Restore device default").click()
        expect(playback).to_be_focused()
        expect(playback).to_be_checked()
        assert not errors, errors
        print("PASS playback uses the same mirror default, keeps its paused position after override and restores the device choice", flush=True)

        ctx.add_init_script("Object.defineProperty(window, 'MediaSource', {value: undefined});")
        open_download(app, page, 1, labels)
        expect(route).to_be_checked()
        page.get_by_role("button", name="Playback", exact=True).click()
        expect(playback).to_have_count(0)
        ctx.add_init_script("window.FileSystemFileHandle = undefined; window.showDirectoryPicker = undefined;")
        open_download(app, page, 1, labels, can_save=False)
        expect(page.get_by_text("Open this page over HTTPS or localhost", exact=False)).to_be_visible()
        expect(route).to_have_count(0)
        assert not errors, errors
        print("PASS MSE gates mirror playback, and a writable filesystem gates mirror device export", flush=True)
    finally:
        ctx.close()

    ctx, page, errors, _ = shared["launch"](app, browser, options, "zh-CN", 320, save_data=False)
    ctx.add_init_script("""window.showSaveFilePicker = undefined;
      window.testConnection = Object.assign(new EventTarget(), {saveData: true, effectiveType: '4g'});
      Object.defineProperty(navigator, 'connection', {value: window.testConnection});""")
    ctx.route("**/*.ts", download_only)
    try:
        page.goto(app.client.origin + "/plugins")
        settings = page.get_by_role("button", name="智能选源设置")
        settings.click()
        expect(page.get_by_text("当前网络为省流或 2G，镜像已暂停。", exact=False)).to_be_visible()
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        if options.evidence:
            page.locator("li").filter(has=settings).screenshot(path=options.evidence / "smart-settings-narrow-zh.png")
        for name in ("并行准备候选片源", "默认使用已验证分段镜像"):
            page.locator(".smart-source-settings").get_by_text(name, exact=True).click()
            expect(page.get_by_role("switch", name=name)).to_be_checked()
        upstream.reads.clear()
        open_download(app, page, 1, ("播放器设置", "视频下载", "检查可用格式", "保存到设备"))
        expect(page.get_by_role("checkbox", name="通过已验证分段镜像下载")).to_have_count(0)
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        with page.expect_download() as low_data:
            page.get_by_role("button", name="保存到设备", exact=True).click()
        assert check_zip(low_data.value, chunks) == digest
        assert upstream.reads and all(r["lane"] == "primary" for r in upstream.reads)
        assert not errors, errors
        print("PASS 320px Chinese UI, Data Saver overrides both preferences and download reads only the original", flush=True)
    finally:
        ctx.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--chromium", type=Path)
    parser.add_argument("--evidence", type=Path)
    options = parser.parse_args()
    if options.evidence:
        options.evidence.mkdir(parents=True, exist_ok=True)
    with shared["setup"](options.binary.resolve()) as (app, upstream), sync_playwright() as playwright:
        upstream.RequestHandlerClass = MediaOrigins
        upstream.reads = []
        chunks = configure(app, upstream)
        browser = playwright.chromium.launch(executable_path=options.chromium)
        try:
            run(app, upstream, browser, options, chunks)
        finally:
            browser.close()
