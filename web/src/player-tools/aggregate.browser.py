"""Exercise title playback with a real Lune server, loopback CMS sites and decoded video.

uv run --with playwright python web/src/player-tools/aggregate.browser.py BINARY --chromium /path/to/chrome
Use --dist DIR for an independently built frontend. --evidence DIR saves screenshots.
"""
import argparse
import json
import mimetypes
import subprocess
import sys
import time
from pathlib import Path
from threading import Event
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'scripts'))
from smoke import CONFIG, FixtureHandler, setup


TITLE = 'Lunar Orbit'


class Catalog(FixtureHandler):
    def do_GET(self):
        url = urlsplit(self.path)
        gates = getattr(self.server, 'recovery_gates', {})
        if url.path.startswith('/cms/'):
            source = url.path.split('/')[-1]
            params = parse_qs(url.query)
            detail = 'ids' in params
            if not detail:
                if source in gates:
                    gates[source].wait(12)
                time.sleep(self.server.delays.get(source, 0))
            elif source == 'ambiguous' and gates:
                gates['mismatched'].set()
            movie = self.server.origin + {
                'damaged': '/missing.mp4', 'interrupted': '/media/interrupted.m3u8',
                'mismatched': '/media/short.mp4',
            }.get(source, '/media/film.mp4')
            labels = ['02', '01'] if source in ('late', 'mismatched') else ['01', '02']
            if source == 'ambiguous':
                labels = ['02', 'Episode 2']
            row = {'vod_id': 71, 'vod_name': TITLE, 'vod_year': '2018' if source == 'remake' else '2026',
                   'vod_play_url': '#'.join(label + '$' + movie for label in labels)}
            if detail and source == 'empty':
                row['vod_play_url'] = ''
            rows = [] if source.startswith('fail') or (source == 'pinned' and not detail) else [row]
            self.reply(json.dumps({'list': rows, 'page': 1, 'pagecount': 1}).encode(), 'application/json')
        elif url.path.startswith('/media/interrupted') or url.path == '/media/short.mp4':
            name = Path(url.path).name
            if name == 'short.mp4' and gates:
                gates['late'].set()
            if name.endswith('.ts') and int(name.removeprefix('interrupted').removesuffix('.ts')) >= 3:
                if self.server.interrupted.wait(20):
                    self.reply(b'segment unavailable', 'text/plain', 503)
                    return
            self.media(self.server.media_dir / name)
        else:
            super().do_GET()


def private_assets(ctx, origin, dist):
    if not dist:
        return
    def handle(route):
        path = urlsplit(route.request.url).path
        if path.startswith('/api/'):
            return route.continue_()
        file = dist / (path.lstrip('/') if Path(path).suffix else 'index.html')
        if file.is_file():
            return route.fulfill(path=file, content_type=mimetypes.guess_type(file.name)[0] or 'application/octet-stream')
        route.continue_()
    ctx.route(origin + '/**', handle)


def launch(app, browser, options, locale, width, state=None, save_data=True):
    ctx = browser.new_context(locale=locale, color_scheme='dark' if width < 500 else 'light',
                              viewport={'width': width, 'height': 840}, service_workers='block')
    # Exercise matching and deadlines separately from active network sampling.
    if save_data:
        ctx.add_init_script("Object.defineProperty(navigator, 'connection', {value: {saveData:true}})")
    origin = app.client.origin
    ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': origin} for c in app.client.cookies])
    if state is not None:
        ctx.add_init_script("if(location.pathname==='/play' && !history.state?.usr) history.replaceState({usr:" + json.dumps(state) + "},'');")
    private_assets(ctx, origin, options.dist)
    page = ctx.new_page()
    errors, reads = [], []
    page.on('pageerror', lambda e: errors.append(str(e)))
    def read(req):
        u = urlsplit(req.url)
        if u.path == '/api/detail':
            reads.append(parse_qs(u.query)['source'][0])
    page.on('request', read)
    return ctx, page, errors, reads


def hint(source):
    return dict(source=source, id='71', source_name=source.title(), title=TITLE, year='2026')


def address(app, **params):
    return app.client.origin + '/play?' + urlencode({'title': TITLE, 'year': '2026', **params})


def stable(page, source):
    page.wait_for_function("s => new URLSearchParams(location.search).get('source') === s", arg=source, timeout=23000)


def frames(page):
    page.wait_for_function("document.querySelector('video')?.getVideoPlaybackQuality().totalVideoFrames > 2 && !document.querySelector('video').paused")
    return page.locator('video').evaluate('v => [v.currentTime, v.getVideoPlaybackQuality().totalVideoFrames, v.muted]')


def english(app, browser, options):
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1280)
    try:
        start = time.monotonic()
        page.goto(address(app, index=1, time=3), wait_until='domcontentloaded')
        progress = page.get_by_role('progressbar', name='Source search progress')
        expect(progress).to_be_visible()
        expect(page.locator('.aggregate-loading-counts')).to_contain_text('Searched')
        assert progress.evaluate('p => p.max > 0 && p.value >= 0 && p.value <= p.max')
        if options.evidence:
            page.screenshot(path=options.evidence / 'lune-aggregate-search-en.png')
        stable(page, 'fast')
        pos, decoded, muted = frames(page)
        elapsed = time.monotonic() - start
        assert pos >= 3 and sorted(reads[:-1]) == ['damaged', 'empty'] and reads[-1] == 'fast', (pos, reads)
        startup_reads = reads.copy()
        assert 'episode=2' in page.url and 'index=' not in page.url and 'time=' not in page.url
        v = page.locator('video')
        v.evaluate('v => { v.pause(); window.originalPlayer = v; }')
        page.get_by_role('button', name='Switch source', exact=True).click()
        dialog = page.get_by_role('dialog')
        other = dialog.get_by_role('button', name='Late', exact=False)
        expect(other).to_be_visible(timeout=12000)
        assert reads == startup_reads and v.evaluate('v => v === window.originalPlayer && v.paused')
        at = v.evaluate('v => v.currentTime')
        other.click()
        stable(page, 'late')
        page.wait_for_function("document.querySelector('video')?.readyState >= 2 && document.querySelector('video').currentTime >= 2.9")
        assert v.evaluate('v => v.paused') and abs(at - v.evaluate('v => v.currentTime')) < 1.1
        assert parse_qs(urlsplit(page.url).query)['episode'] == ['1']
        page.get_by_role('button', name='Next episode 02').click()
        page.wait_for_function("document.querySelector('video')?.readyState >= 2 && document.querySelector('video').currentTime < 1")
        assert not errors, errors
        print(f'PASS no-state URL, search progress, exact year, empty detail, media failure, legacy seek, decoded={decoded}, position={pos:.2f}s, muted={muted}, {elapsed:.2f}s on local CMS; late result retained paused player; reordered manual switch, next episode', flush=True)
    finally:
        ctx.close()


def mobile(app, browser, options):
    state = {'candidates': [None, {**hint('remake'), 'year': '2018'}, hint('pinned'), hint('fast')], 'autoplay': False}
    ctx, page, errors, reads = launch(app, browser, options, 'zh-CN', 320, state)
    held = []
    ctx.route('**/api/detail?source=pinned&*', lambda r: held.append(r))
    try:
        page.emulate_media(reduced_motion='reduce')
        start = time.monotonic()
        page.goto(address(app), wait_until='domcontentloaded')
        expect(page.locator('.aggregate-status')).to_contain_text('正在连接 Pinned')
        assert page.locator('.aggregate-loading .loading-mascot > span').evaluate("el => getComputedStyle(el).animationName") == 'none'
        page.locator('.aggregate-options summary').press('Enter')
        if options.evidence:
            page.screenshot(path=options.evidence / 'lune-aggregate-search-zh.png')
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        stable(page, 'fast')
        elapsed = time.monotonic() - start
        assert elapsed >= 6 and reads == ['pinned', 'fast'], reads
        assert page.locator('video').evaluate('v => v.paused && v.readyState >= 3')
        page.get_by_role('button', name='切换片源', exact=True).press('Enter')
        expect(page.get_by_role('dialog')).to_be_visible()
        page.keyboard.press('Escape')
        expect(page.get_by_role('button', name='切换片源', exact=True)).to_be_focused()
        assert not errors, errors
        for route in held:
            route.abort()
        print(f'PASS zh 375px dark, real {elapsed:.2f}s detail timeout, hint validation and priority, explicit pause, keyboard sheet', flush=True)
    finally:
        ctx.close()


def stalled_media(app, browser, options):
    state = {'candidates': [hint('stalled'), hint('fast')]}
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1080, state)
    # Stall only the first candidate’s media request. All detail and history reads hit Lune.
    held = []
    def stall(r):
        if reads and reads[-1] == 'stalled': held.append(r)
        else: r.continue_()
    ctx.route('**/media/film.mp4', stall)
    ctx.route('**/api/media/relay/**', stall)
    try:
        start = time.monotonic()
        page.goto(address(app), wait_until='domcontentloaded')
        stable(page, 'fast')
        elapsed = time.monotonic() - start
        assert held and elapsed >= 12 and reads == ['stalled', 'fast'], (elapsed, reads)
        assert frames(page)[1] > 2 and not errors, errors
        for route in held:
            route.abort()
        print(f'PASS real {elapsed:.2f}s startup timeout, next source decoded, one detail request per candidate', flush=True)
    finally:
        ctx.close()


def exhausted(app, browser, options):
    state = {'candidates': [hint('fail' + str(i)) for i in range(10)]}
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1280, state)
    try:
        page.goto(address(app), wait_until='domcontentloaded')
        retry = page.get_by_role('button', name='Retry', exact=True)
        expect(retry).to_be_visible()
        expect(page.locator('.aggregate-loading')).to_have_count(0)
        if options.evidence:
            page.screenshot(path=options.evidence / 'lune-aggregate-exhausted-en.png')
        assert reads == ['fail' + str(i) for i in range(8)], reads
        page.wait_for_timeout(500)
        assert len(reads) == 8
        retry.click()
        expect(retry).to_be_visible()
        # Recent failures stay demoted on retry, so the two previously untried sources lead.
        assert reads[8:] == ['fail' + str(i) for i in (8, 9, 0, 1, 2, 3, 4, 5)] and not errors, (reads, errors)
        page.locator('.aggregate-options summary').click()
        page.get_by_role('button', name='Fast', exact=True).click()
        stable(page, 'fast')
        assert frames(page)[1] > 2
        print('PASS eight-attempt cap, stable exhausted state, explicit retry, manual playback after exhaustion', flush=True)
    finally:
        ctx.close()


def search_card(app, browser, options):
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1100)
    try:
        search = app.client.origin + '/search?q=Lunar+Orbit'
        page.goto(search)
        card = page.locator('a.film-card[href*="title=Lunar+Orbit"][href*="year=2026"]').first
        expect(card).to_be_visible()
        entry = page.evaluate('[history.state.key, history.state.idx]')
        card.focus()
        card.press('Enter')
        frames(page)
        assert page.evaluate('Array.isArray(history.state.usr.candidates)')
        page.get_by_role('link', name='Back to search').press('Enter')
        page.wait_for_url(search)
        expect(card).to_be_focused()
        assert page.evaluate('[history.state.key, history.state.idx]') == entry and not errors, errors
        print('PASS actual grouped search card to playing video and POP restoring search entry and focus', flush=True)
    finally:
        ctx.close()


def reload_and_resume(app, browser, options):
    key = 'fast+71'
    revision = app.client.json('/api/playrecords?' + urlencode({'key': key, 'versioned': 'true'}))['revision']
    app.client.json('/api/playrecords', method='POST', data={'key': key, 'revision': revision, 'expectedUser': app.owner,
                    'record': {'title': TITLE, 'source_name': 'Fast', 'index': 2, 'play_time': 7, 'total_time': 18,
                               'total_episodes': 2, 'save_time': int(time.time() * 1000)}})
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1024, {'autoplay': False, 'candidates': [hint('fast'), hint('late')]})
    try:
        page.goto(address(app), wait_until='domcontentloaded')
        stable(page, 'fast')
        v = page.locator('video')
        assert v.evaluate('v => v.paused && Math.abs(v.currentTime - 7) < .1')
        expect(page.get_by_role('button', name='Episode 2', exact=True)).to_have_attribute('aria-current', 'true')
        ctx.route('**/api/detail?source=fast&*', lambda r: r.fulfill(status=503, body='unavailable'))
        page.reload(wait_until='domcontentloaded')
        stable(page, 'late')
        assert reads == ['fast', 'fast', 'late'] and v.evaluate('v => v.paused'), reads
        link = page.url
        ctx2, pasted, other_errors, direct_reads = launch(app, browser, options, 'en-US', 1024)
        try:
            pasted.goto(link, wait_until='domcontentloaded')
            pasted.wait_for_function("document.querySelector('video')?.readyState >= 2")
            assert direct_reads == ['late'] and not pasted.evaluate("performance.getEntriesByType('resource').some(r => r.name.includes('/api/search'))")
            assert not (errors or other_errors), (errors, other_errors)
        finally:
            ctx2.close()
        print('PASS actual versioned resume at episode 2 and 7s; aggregate reload recovers another source; pasted source/id URL remains pinned', flush=True)
    finally:
        ctx.close()


def search_deadline(app, browser, options):
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1024)
    held = []
    ctx.add_init_script("Object.defineProperty(window, 'EventSource', { value: undefined })")
    ctx.route('**/api/search?*', lambda r: held.append(r))
    try:
        page.clock.install()
        page.goto(address(app), wait_until='domcontentloaded')
        expect(page.locator('.aggregate-status')).to_be_visible()
        assert held
        page.clock.fast_forward(31000)
        expect(page.get_by_role('button', name='Retry', exact=True)).to_be_visible()
        held.pop().abort()
        ctx.unroute('**/api/search?*')
        page.get_by_role('button', name='Retry', exact=True).click()
        page.wait_for_function("document.querySelector('video')?.readyState >= 2 && !!new URLSearchParams(location.search).get('source')")
        assert frames(page)[1] > 2 and not errors, errors
        print('PASS SSE unavailable, aggregate HTTP fallback and 30s cutoff (browser clock), manual retry and decoded playback', flush=True)
    finally:
        ctx.close()


def interrupted_playback(app, upstream, browser, options, *, paused=False, exhausted=False):
    upstream.interrupted = Event()
    # Hold alternatives until the earlier candidate reaches the check this scenario exercises.
    upstream.recovery_gates = {'mismatched': Event(), 'late': Event()}
    upstream.delays.update(ambiguous=.05, mismatched=.25, late=.75)
    sites = ['interrupted', 'ambiguous', 'mismatched']
    if not exhausted:
        sites.append('late')
    cfg = upstream.config()
    cfg['api_site'] = {s: {'name': s.title(), 'api': upstream.origin + '/cms/' + s} for s in sites}
    app.client.json(CONFIG, method='PUT', data=cfg)
    state = {'fromCatalog': True, 'resolvedSource': hint('interrupted')} if exhausted else None
    ctx, page, errors, reads = launch(app, browser, options, 'en-US', 1150, state)
    requests = []
    if options.evidence:
        ctx.add_init_script("""
          window.mediaEvents = [];
          for (const name of ['loadedmetadata', 'play', 'playing', 'pause', 'seeking', 'seeked', 'waiting', 'timeupdate', 'error', 'emptied']) {
            document.addEventListener(name, ({ target: v }) => {
              if (v instanceof HTMLVideoElement) window.mediaEvents.push({
                name, src: v.currentSrc.split('/').at(-1), time: v.currentTime, duration: v.duration,
                ready: v.readyState, paused: v.paused, at: Math.round(performance.now())
              });
            }, true);
          }
        """)

    def read(req):
        path = urlsplit(req.url).path
        if path.startswith('/api/search'):
            requests.append('search')
        if path.startswith('/api/media/relay/') and path.endswith('.m3u8'):
            requests.append('relay')

    page.on('request', read)
    try:
        route = {} if exhausted else {'source': 'interrupted', 'id': 71}
        page.goto(address(app, episode=2, t=1, **route), wait_until='domcontentloaded')
        if not exhausted:
            page.wait_for_function("document.querySelector('video')?.readyState >= 2")
            page.get_by_role('button', name='Play', exact=True).click()
        stable(page, 'interrupted')
        position, _, _ = frames(page)
        assert position >= 1 and reads == ['interrupted'] and 'search' not in requests, (position, reads, requests)
        if paused:
            page.get_by_role('button', name='Pause', exact=True).click()
            page.wait_for_function("document.querySelector('video')?.paused")
        upstream.interrupted.set()
        if paused:
            # A paused HLS stream can stay inside its existing buffer without requesting
            # the failed segment. Signal a terminal media error to test paused recovery.
            page.locator('video').evaluate("v => v.dispatchEvent(new Event('error'))")
            expect(page.get_by_text('Cannot play this stream.', exact=False)).to_be_visible(timeout=30000)
            assert reads == ['interrupted'] and 'search' not in requests and 'relay' in requests, (reads, requests)
            assert page.locator('video').evaluate('v => v.paused')
            print('PASS paused video still tries its signed relay and keeps manual retry without searching', flush=True)
        elif exhausted:
            expect(page.get_by_role('status').filter(has_text='No other source could resume this episode.')).to_be_visible(timeout=30000)
            expect(page.get_by_role('button', name='Switch source', exact=True)).to_be_visible()
            assert reads == ['interrupted', 'ambiguous', 'mismatched'], reads
            assert parse_qs(urlsplit(page.url).query)['episode'] == ['2'] and 'source=interrupted' in page.url
            print('PASS no unique compatible alternative, original episode and manual source selection retained', flush=True)
        else:
            stable(page, 'late')
            continued, decoded, _ = frames(page)
            assert reads == ['interrupted', 'ambiguous', 'mismatched', 'late'], reads
            assert requests.index('relay') < requests.index('search'), requests
            assert -.1 <= continued - position < 6 and decoded > 2, (position, continued, decoded)
            assert parse_qs(urlsplit(page.url).query)['episode'] == ['1']
            expect(page.get_by_role('button', name='Episode 1 · Episode 2', exact=True)).to_have_attribute('aria-current', 'true')
            print(f'PASS decoded interrupted HLS, signed relay first, unsuitable sources skipped, reordered episode 02 resumed from {position:.2f}s to {continued:.2f}s', flush=True)
        assert not errors, errors
    finally:
        if options.evidence:
            name = 'exhausted' if exhausted else 'paused' if paused else 'resumed'
            (options.evidence / f'playback-{name}.json').write_text(json.dumps({
                'requests': requests, 'reads': reads, 'events': page.evaluate('window.mediaEvents'),
            }, indent=2))
        upstream.interrupted.set()
        for gate in upstream.recovery_gates.values():
            gate.set()
        ctx.close()


def make_interruption_media(upstream):
    source = str(upstream.media_dir / 'film.mp4')
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-i', source, '-c:a', 'copy',
                    '-c:v', 'libx264', '-threads', '1', '-g', '48', '-sc_threshold', '0',
                    '-hls_time', '2', '-hls_list_size', '0', '-hls_segment_filename',
                    str(upstream.media_dir / 'interrupted%d.ts'), str(upstream.media_dir / 'interrupted.m3u8')], check=True)
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-i', source, '-t', '6',
                    '-c', 'copy', '-movflags', '+faststart', str(upstream.media_dir / 'short.mp4')], check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--chromium', type=Path)
    parser.add_argument('--dist', type=Path)
    parser.add_argument('--evidence', type=Path)
    parser.add_argument('--interruption-only', action='store_true')
    opts = parser.parse_args()
    if opts.evidence:
        opts.evidence.mkdir(parents=True, exist_ok=True)
    with setup(opts.binary.resolve()) as (app, upstream), sync_playwright() as pw:
        upstream.RequestHandlerClass = Catalog
        upstream.delays = {'empty': .15, 'damaged': .7, 'fast': 1.8, 'late': 5, 'stalled': 5}
        subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc2=s=160x90:r=24',
                        '-f', 'lavfi', '-i', 'anullsrc', '-t', '18', '-c:v', 'libx264', '-threads', '1', '-c:a', 'aac',
                        '-movflags', '+faststart', str(upstream.media_dir / 'film.mp4')], check=True)
        app.login().close()
        cfg = upstream.config()
        cfg['api_site'] = {s: {'name': s.title(), 'api': upstream.origin + '/cms/' + s}
                           for s in ['remake', 'empty', 'damaged', 'fast', 'late', 'stalled', 'pinned', *('fail' + str(n) for n in range(10))]}
        app.client.json(CONFIG, method='PUT', data=cfg)
        browser = pw.chromium.launch(executable_path=opts.chromium, args=["--autoplay-policy=document-user-activation-required"])
        try:
            if not opts.interruption_only:
                for test_case in [english, mobile, stalled_media, exhausted, search_card, reload_and_resume, search_deadline]:
                    test_case(app, browser, opts)
            make_interruption_media(upstream)
            interrupted_playback(app, upstream, browser, opts)
            interrupted_playback(app, upstream, browser, opts, paused=True)
            interrupted_playback(app, upstream, browser, opts, exhausted=True)
        finally:
            browser.close()
