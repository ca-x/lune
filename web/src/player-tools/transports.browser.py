"""Signed playback transport and smart-source access regressions using real Chrome and Lune.

uv run --with playwright python web/src/player-tools/transports.browser.py BINARY --dist DIST --chromium CHROME
"""

import argparse
import hashlib
import json
import runpy
import subprocess
import time
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).with_name("aggregate.browser.py")))
TITLE = shared["TITLE"]


class Streams(shared["FixtureHandler"]):
    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "HEAD, GET, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "*")
        self.end_headers()

    def do_HEAD(self):
        time.sleep(0.12 if self.path.endswith(".mp4") else 0.02)
        self.send_response(200)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        path = urlsplit(self.path).path
        if path.startswith("/cms/"):
            source = path.split("/")[-1]
            root = self.server.origin + "/media/"
            row = {
                "vod_id": 71,
                "vod_name": TITLE,
                "vod_year": "2026",
                "vod_play_url": "01$"
                + root
                + ("film.mp4" if source == "original" else "master.m3u8")
                + "#02$"
                + root
                + "film.mp4",
            }
            self.reply(
                json.dumps({"list": [row], "page": 1, "pagecount": 1}).encode(),
                "application/json",
            )
        elif path.startswith("/replica/"):
            self.server.replica.append(path)
            self.media(self.server.media_dir / path.split("/")[-1])
        elif path == "/media/master.m3u8":
            self.reply(
                b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=180000,RESOLUTION=160x90\nlive.m3u8\n",
                "application/vnd.apple.mpegurl",
            )
        else:
            if path.endswith(".ts"):
                time.sleep(0.39)
            super().do_GET()


def stalled_direct(app, browser, opts, engine, pause=False, switch=False):
    ctx, page, errors, _ = shared["launch"](app, browser, opts, "en-US", 1280)
    if engine == "mse":
        ctx.add_init_script(
            "const old=HTMLMediaElement.prototype.canPlayType; HTMLMediaElement.prototype.canPlayType=function(t){return /mpegurl/i.test(t)?'':old.call(this,t)}"
        )
    held, responses = [], []
    ctx.route("**/media/master.m3u8", lambda r: held.append(r))
    page.on(
        "response",
        lambda r: (
            responses.append((urlsplit(r.url).path.split(".")[-1], r.status))
            if "/api/media/relay/" in r.url
            else None
        ),
    )
    try:
        page.goto(
            app.client.origin
            + "/play?source="
            + ("original" if switch else "hls")
            + "&id=71&episode=1",
            wait_until="domcontentloaded",
        )
        v = page.locator("video")
        v.wait_for()
        if switch:
            # The new source inherits a real play/pause decision from the original media.
            v.press("Space")
            shared["frames"](page)
            v.evaluate("v=>{v.currentTime=3}")
            if pause:
                v.press("Space")
            page.get_by_role("button", name="Switch source", exact=True).click()
            page.get_by_role("dialog").get_by_role(
                "button", name="Hls", exact=False
            ).click()
        else:
            v.press("Space")
            if pause:
                v.press("Space")
        for _ in range(80):
            if held:
                break
            page.wait_for_timeout(25)
        assert held, engine
        held[0].fulfill(
            status=403, content_type="text/html", body="<html>Unavailable</html>"
        )
        page.wait_for_function(
            "document.querySelector('video')?.readyState>=3", timeout=13000
        )
        if pause:
            page.wait_for_timeout(500)
            assert v.evaluate("v=>v.paused")
        else:
            shared["frames"](page)
            old = v.evaluate("v=>v.currentTime")
            page.wait_for_timeout(500)
            assert v.evaluate("v=>v.currentTime") > old + 0.2
        if switch:
            assert v.evaluate("v=>v.currentTime") >= 2.9
        assert sum(x[0] == "m3u8" and x[1] == 200 for x in responses) >= 2 and any(
            x[0] == "ts" and x[1] in [200, 206] for x in responses
        ), responses
        assert not errors, errors
        print(
            "PASS",
            engine,
            "manual switch" if switch else "direct",
            "paused" if pause else "one gesture played through relay",
            responses[:3],
            flush=True,
        )
    finally:
        ctx.close()


def play_on_transport_error(app, browser, opts):
    ctx, page, errors, _ = shared["launch"](app, browser, opts, "en-US", 1280)
    ctx.route("**/media/film.mp4", lambda route: route.abort())
    ctx.add_init_script("""document.addEventListener('error', ({target}) => {
        if (!(target instanceof HTMLVideoElement) || !target.currentSrc.endsWith('/media/film.mp4')) return;
        target.focus();
        window.playDuringFailure = !target.dispatchEvent(new KeyboardEvent('keydown', {
          key: ' ', code: 'Space', bubbles: true, cancelable: true,
        }));
      }, true);""")
    try:
        page.goto(app.client.origin + "/play?source=original&id=71&episode=1")
        page.wait_for_function("window.playDuringFailure === true")
        shared["frames"](page)
        assert "/api/media/relay/" in page.locator("video").evaluate("video => video.currentSrc")
        assert not errors, errors
        print("PASS Play requested during a transport error starts the signed fallback", flush=True)
    finally:
        ctx.close()


def play_before_source(app, browser, opts, gesture):
    ctx, page, errors, _ = shared["launch"](app, browser, opts, "en-US", 1280)
    ctx.add_init_script("""const open = IDBFactory.prototype.open;
        IDBFactory.prototype.open = function(name, ...args) {
          if (name === 'lune-offline-folders') {
            window.waitingForLocalVideo = true;
            return {};
          }
          return open.call(this, name, ...args);
        };""")
    try:
        page.goto(app.client.origin + "/play?source=original&id=71&episode=1")
        video = page.locator("video")
        page.wait_for_function("window.waitingForLocalVideo && document.querySelector('video')")
        assert not video.evaluate("video => video.currentSrc")
        if gesture == "click":
            page.get_by_role("button", name="Play", exact=True).click()
        else:
            video.press("Space")
        if gesture == "cancel":
            video.press("Space")
            page.wait_for_function("document.querySelector('video')?.readyState >= 3")
            assert video.evaluate("video => video.paused && video.currentTime === 0")
        else:
            shared["frames"](page)
        assert not errors, errors
        print(f"PASS {gesture} while finding a local copy controls the eventual source", flush=True)
    finally:
        ctx.close()


def mirrors(app, upstream, browser, opts):
    ctx, page, errors, _ = shared["launch"](
        app, browser, opts, "en-US", 1200, save_data=False
    )
    # This test exercises the normal connection policy independently of the low-data matching tests.
    ctx.add_init_script(
        "Object.defineProperty(Navigator.prototype,'connection',{configurable:true,value:{saveData:false,effectiveType:'4g'}})"
    )
    try:
        page.goto(app.client.origin + "/play?source=hls&id=71&episode=1")
        v = page.locator("video")
        v.wait_for()
        v.press("Space")
        shared["frames"](page)
        page.locator(".art-video-player").hover()
        page.get_by_role("button", name="Player settings", exact=True).click()
        toggle = page.get_by_role("checkbox", name="Verified segment mirrors")
        expect(toggle).not_to_be_checked()
        expect(
            page.get_by_role("checkbox", name="Prepare sources in parallel")
        ).not_to_be_checked()
        if opts.evidence:
            page.locator(".player-tools").screenshot(
                path=opts.evidence / "lune-player-settings-en.png"
            )
        assert not upstream.replica
        v.evaluate("v=>{v.pause();v.currentTime=2.75}")
        page.wait_for_function("!document.querySelector('video').seeking")
        toggle.check()
        page.wait_for_function(
            "document.querySelector('video')?.readyState>=3 && Math.abs(document.querySelector('video').currentTime-2.75)<0.15"
        )
        assert v.evaluate("v=>v.paused") and upstream.replica
        v.press("Space")
        shared["frames"](page)
        pos = v.evaluate("v=>v.currentTime")
        toggle.uncheck()
        page.wait_for_function(
            "p=>document.querySelector('video')?.currentTime>p+.3", arg=pos
        )
        count = len(upstream.replica)
        page.wait_for_timeout(700)
        assert len(upstream.replica) == count
        page.get_by_role("button", name="Next episode 02").click()
        page.locator(".art-video-player").hover()
        page.get_by_role("button", name="Player settings", exact=True).click()
        expect(toggle).to_have_count(0)
        assert not errors, errors
        print(
            "PASS actual signed mirror checkbox: default canonical, paused at 2.75s through opt-in, replica observed, opt-out while playing, no later replica, unsupported episode hidden",
            flush=True,
        )
    finally:
        ctx.close()


def mobile_ping(app, browser, opts):
    hints = [shared["hint"](s) for s in ["original", "hls"]]
    ctx, page, errors, _ = shared["launch"](
        app, browser, opts, "en-US", 390, {"candidates": hints}, save_data=False
    )
    # The synthetic CMS endpoints live on other loopback ports; model a viewer that
    # explicitly granted Chrome local-network access. Public HTTPS sources do not use this grant.
    ctx.grant_permissions(["local-network-access"], origin=app.client.origin)
    ctx.add_init_script(
        "Object.defineProperty(navigator,'connection',{value:{effectiveType:'3g'}})"
    )
    ranks = []
    page.on(
        "request",
        lambda r: (
            ranks.append(r.post_data_json)
            if r.url.endswith("/smart-source/rank")
            else None
        ),
    )
    try:
        page.goto(shared["address"](app))
        shared["stable"](page, "hls")
        shared["frames"](page)
        samples = ranks[-1]["candidates"]
        assert ranks[-1]["mode"] == "mobile" and all(
            s.get("latencyMs", 0) > 0 and "bytesPerSecond" not in s for s in samples
        ), samples
        assert samples[0]["latencyMs"] > samples[1]["latencyMs"] and not errors, (
            samples,
            errors,
        )
        print(
            "PASS equal-weight mobile sources, real serial HEAD requests and lower latency wins",
            samples,
            flush=True,
        )
    finally:
        ctx.close()


def cancellation(app, browser, opts):
    hints = [shared["hint"](source) for source in ["original", "hls"]]
    ctx, page, errors, _ = shared["launch"](
        app, browser, opts, "en-US", 1200, {"candidates": hints}, save_data=False
    )
    ctx.add_init_script("""localStorage.setItem('lune.parallelSources','true');
      // Held requests may change Chromium's network estimate during this desktop case.
      Object.defineProperty(navigator, 'connection', {value:{saveData:false,effectiveType:'4g'}});
      window.samples=[]; const fetchOriginal=window.fetch; window.fetch=function(url,options){
        if (typeof url==='string' && url.endsWith('/smart-source/probe')) {
          const sample={aborted:false}; samples.push(sample);
          options.signal.addEventListener('abort',()=>sample.aborted=true,{once:true});
        }
        return fetchOriginal.call(this,url,options);
      }""")
    held = []

    def handle(route):
        if len(held) < 2:
            held.append(route)
        else:
            route.continue_()

    ctx.route("**/api/plugins/smart-source/probe", handle)
    try:
        page.goto(shared["address"](app), wait_until="domcontentloaded")
        page.wait_for_function("samples.length===2 && samples.every(sample=>!sample.aborted)")
        page.get_by_role("checkbox", name="Prepare sources in parallel").uncheck()
        page.wait_for_function("samples.slice(0,2).every(s=>s.aborted)")
        for route in held:
            route.abort()
        shared["frames"](page)
        assert not errors, errors
        print(
            "PASS changing parallel to sequential cancels both pending probe fetches and plays a single selected source",
            flush=True,
        )
    finally:
        ctx.close()


def retry_settings(app, browser, opts):
    ctx, page, errors, reads = shared["launch"](app, browser, opts, "en-US", 1000)
    ctx.route(
        "**/api/plugins?*",
        lambda r: r.fulfill(status=503, content_type="application/json", body="{}"),
    )
    try:
        page.goto(app.client.origin + "/play?source=original&id=71")
        expect(page.get_by_text("Source settings could not be loaded.")).to_be_visible(
            timeout=12000
        )
        assert not reads
        ctx.unroute("**/api/plugins?*")
        page.get_by_role("button", name="Retry").click()
        page.wait_for_function("document.querySelector('video')?.readyState >= 2")
        assert reads == ["original"] and not errors
        print(
            "PASS plugin list 503 defers the detail request; retry obtains grants and media",
            flush=True,
        )
    finally:
        ctx.close()


def access(app, browser, opts):
    c = app.client
    key = {"source": "hls", "id": "71"}

    def plugin(name, enabled):
        c.json("/api/plugins", method="PUT", data={"id": name, "enabled": enabled})

    def rank(status):
        return c.json(
            "/api/plugins/smart-source/rank",
            method="POST",
            status=status,
            data={"candidates": [key]},
        )

    def probe(status):
        c.open(
            "/api/plugins/smart-source/probe", method="POST", status=status, data=key
        ).close()

    plugin("smart-source", False)
    rank(403)
    probe(403)
    ctx, page, errors, _ = shared["launch"](
        app, browser, opts, "en-US", 1200, {"candidates": [shared["hint"]("original")]}
    )
    calls = []
    page.on(
        "request",
        lambda r: (
            calls.append(r.url)
            if "/api/search?" in r.url
            or "/api/search/" in r.url
            or "/smart-source/" in r.url
            else None
        ),
    )
    try:
        page.goto(shared["address"](app))
        expect(page.get_by_text("Choose a source to play")).to_be_visible()
        page.wait_for_timeout(250)
        assert not calls, calls
        page.get_by_role("button", name="Original", exact=True).click()
        assert shared["frames"](page)[1] > 2
        assert not calls and not errors, (calls, errors)
    finally:
        ctx.close()
    plugin("smart-source", True)
    plugin("cms:hls", False)
    assert rank(200)["order"] == []
    probe(403)
    ctx, page, errors, reads = shared["launch"](
        app, browser, opts, "en-US", 1200, {"candidates": [shared["hint"]("hls")]}
    )
    try:
        page.goto(app.client.origin + "/play?source=hls&id=71")
        expect(
            page.get_by_text("This source is unavailable. Choose another source.")
        ).to_be_visible()
        assert not reads and not page.locator("video").count()
        page.goto(shared["address"](app))
        shared["stable"](page, "original")
        assert "hls" not in reads and not errors
    finally:
        ctx.close()
    print(
        "PASS smart off: no automatic search/probe/rank, HTTP 403 and manual play; CMS off: rank omitted, probe denied, no direct detail/video and router hints filtered",
        flush=True,
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=Path)
    p.add_argument("--dist", type=Path)
    p.add_argument("--chromium", type=Path)
    p.add_argument("--evidence", type=Path)
    opts = p.parse_args()
    with shared["setup"](opts.binary.resolve()) as (app, up), sync_playwright() as pw:
        up.RequestHandlerClass = Streams
        up.replica = []
        base = up.media_dir
        subprocess.run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=160x90:r=24",
                "-t",
                "12",
                "-c:v",
                "libx264",
                "-g",
                "24",
                "-threads",
                "1",
                "-movflags",
                "+faststart",
                str(base / "film.mp4"),
            ],
            check=True,
        )
        subprocess.run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-i",
                str(base / "film.mp4"),
                "-c",
                "copy",
                "-hls_time",
                "1",
                "-hls_list_size",
                "0",
                "-hls_segment_filename",
                str(base / "part%d.ts"),
                str(base / "live.m3u8"),
            ],
            check=True,
        )
        app.login().close()
        cfg = up.config()
        cfg["api_site"] = {
            k: {"name": k.title(), "api": up.origin + "/cms/" + k}
            for k in ["original", "hls"]
        }
        app.client.json(shared["CONFIG"], method="PUT", data=cfg)
        b = pw.chromium.launch(executable_path=opts.chromium)
        try:
            play_on_transport_error(app, b, opts)
            for gesture in ("keyboard", "click", "cancel"):
                play_before_source(app, b, opts, gesture)
            for engine in ["native", "mse"]:
                for pause, switch in [
                    (False, False),
                    (True, False),
                    (False, True),
                    (True, True),
                ]:
                    stalled_direct(app, b, opts, engine, pause, switch)
            cfg["VerifiedHlsMirrors"] = {
                "hls": {
                    "enabled": True,
                    "playlists": [up.origin + "/media/master.m3u8"],
                    "segments": {
                        up.origin + "/media/" + f.name: {
                            "mirror": up.origin + "/replica/" + f.name,
                            "bytes": f.stat().st_size,
                            "sha256": hashlib.sha256(f.read_bytes()).hexdigest(),
                        }
                        for f in base.glob("*.ts")
                    },
                }
            }
            app.client.json(shared["CONFIG"], method="PUT", data=cfg)
            mirrors(app, up, b, opts)
            mobile_ping(app, b, opts)
            cancellation(app, b, opts)
            retry_settings(app, b, opts)
            access(app, b, opts)
        finally:
            b.close()
