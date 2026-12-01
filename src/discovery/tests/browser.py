"""Exercise discovery navigation and official embed requests in a built Lune app.

Run with the same Python Playwright and Chromium used by scripts/browser-smoke.py:
    python src/discovery/tests/browser.py target/release/lune --chromium /path/to/chrome
"""
import re
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'scripts'))
from smoke import arguments, setup
from playwright.sync_api import expect, sync_playwright

VIDEO = {'youtube': 'M7lc1UVf-VE', 'bilibili': 'BV1Ua1XzcEdN'}
EMBED = {'youtube': 'www.youtube-nocookie.com', 'bilibili': 'player.bilibili.com'}
WATCH = {'youtube': 'https://www.youtube.com/watch?v=' + VIDEO['youtube'],
         'bilibili': 'https://www.bilibili.com/video/' + VIDEO['bilibili'] + '/'}
MAGNET = 'magnet:?xt=urn:btih:' + 'F' * 40
TERM = '月 白 & Lune'
CURSOR = 'page +=/2'


def listing(route):
    url = urlsplit(route.request.url)
    q = parse_qs(url.query)
    provider, operation = url.path.split('/')[2:4]
    if provider == 'discovery':
        ids = ['youtube', 'bilibili', 'bangumi', 'acg', 'ai', 'tmdb', 'netdisk', 'shortdrama', 'douban']
        return route.fulfill(json={'providers': [dict(id=id, available=id != 'ai', reason='disabled' if id == 'ai' else None) for id in ids],
                                   'tmdbActor': True, 'tmdbReleases': True, 'youtubeRegions': ['US']})
    if provider == 'tmdb':
        return route.fulfill(json={'items': [{'id': '42', 'title': 'Premiere', 'date': '2027-02-15'}]})
    if provider == 'bangumi':
        return route.fulfill(json={'items': [{'id': '1', 'title': TERM, 'url': 'https://bgm.tv/subject/1'}]})
    if provider == 'acg':
        return route.fulfill(json={'items': [{'id': '1', 'title': TERM, 'url': 'https://acg.rip/t/1', 'enclosure': MAGNET}]})
    if provider == 'shortdrama':
        return route.fulfill(json={'items': [{'id': 'fast:71', 'title': 'Drama', 'url': '/play?source=fast&id=71'}]})
    token = CURSOR if provider == 'youtube' else '2'
    cursor = q.get('pageToken' if provider == 'youtube' else 'page', [None])[0]
    if operation == 'video':
        assert q == {'id': [VIDEO[provider]]}
    if operation == 'search':
        assert q.get('q') == [TERM]
        if cursor not in (None, token):
            return route.fulfill(status=502, json={'error': 'upstream unavailable'})
    title = f'{provider} {operation} {2 if cursor else 1}'
    body = {'items': [{'id': VIDEO[provider], 'title': title, 'url': 'https://example.invalid/ignore'}]}
    if operation == 'search':
        body['next'] = ('error-page' if provider == 'youtube' else '3') if cursor else token
    if operation == 'popular':
        body['items'].append({'id': 'invalid/video', 'title': 'Invalid ID', 'url': WATCH[provider]})
    route.fulfill(json=body)


def exercise(browser, app, mobile):
    lang, theme = ('zh', 'dark') if mobile else ('en', 'light')
    context = browser.new_context(viewport={'width': 375 if mobile else 1366, 'height': 812 if mobile else 900},
                                  is_mobile=mobile, has_touch=mobile, locale=lang, color_scheme=theme)
    context.add_init_script(f"localStorage.setItem('lune.language','{lang}');localStorage.setItem('lune.theme','{theme}');")
    origin = app.client.origin
    assert context.request.post(origin + '/api/login', data={'username': app.owner, 'password': app.secret}).ok
    page = context.new_page()
    page.set_default_timeout(6000)
    page.route(re.compile('/api/(?:discovery|youtube|bilibili|bangumi|acg|tmdb|shortdrama)/'), listing)
    page.route('**/api/release-calendar?*', lambda route: route.fulfill(json={'items': [{'id': '84', 'title': 'Pilot'}]}))
    releases = {}

    def tracking(route):
        request = route.request
        q = parse_qs(urlsplit(request.url).query)
        if request.method == 'PUT':
            key = f"tmdb-{q['kind'][0]}+{q['id'][0]}"
            releases[key] = {'title': key}
        if request.method == 'DELETE':
            del releases[q['key'][0]]
        route.fulfill(json={'series': {}, 'releases': releases, 'notifications': {}})

    page.route(re.compile('/api/tracking(?:/releases\\?|$)'), tracking)
    frames = []

    def embedded(route):
        frames.append((route.request.url, route.request.header_value('referer')))
        route.fulfill(content_type='text/html', body='<!doctype html><title>Embed transport fixture</title>')

    page.route(re.compile(r'^https://(?:www\.youtube-nocookie\.com/embed/|player\.bilibili\.com/player\.html)'), embedded)
    term = page.locator('form input[name=q]')
    submit = page.locator('.discovery-form button[type=submit]')
    iframe = page.locator('iframe')
    next_page = page.get_by_role('button', name='下一页' if mobile else 'Next', exact=True)
    previous = page.get_by_role('button', name='上一页' if mobile else 'Previous', exact=True)
    for provider in VIDEO:
        page.goto(f'{origin}/discover?provider={provider}')
        page.get_by_text(f'{provider} popular 1', exact=True).wait_for()
        expect(page.locator('li').filter(has_text='Invalid ID').get_by_role('button')).to_have_count(0)
        expect(page.locator('li').filter(has_text='Invalid ID').get_by_role('link')).to_have_count(0)
        term.fill('https://example.invalid/watch?v=' + VIDEO[provider])
        submit.click()
        assert term.evaluate('el => !el.checkValidity()')
        term.fill(TERM)
        submit.click()
        next_page.click()
        title = f'{provider} search 2'
        card = page.locator('.discovery-results li').filter(has_text=title)
        play = card.get_by_role('button', name=('播放 ' if mobile else 'Play ') + title)
        expect(card.get_by_role('link')).to_have_attribute('href', WATCH[provider])
        expect(iframe).to_have_count(0)
        assert not frames
        play.click()
        expect(page.get_by_role('dialog')).to_be_visible()
        expect(iframe).to_have_attribute('loading', 'lazy')
        expect(iframe).to_have_attribute('title', re.compile(re.escape(title)))
        expect(iframe).to_have_attribute('referrerpolicy', 'strict-origin-when-cross-origin')
        expect(iframe).to_have_attribute('allowfullscreen', '')
        expect(page.get_by_role('dialog').get_by_role('link')).to_have_attribute('href', WATCH[provider])
        page.wait_for_function('window.frames.length === 1')
        page.frame_locator('iframe').locator('title').wait_for(state='attached')
        [(address, referer)] = frames
        parsed = urlsplit(address)
        assert parsed.hostname == EMBED[provider] and referer == origin + '/'
        assert parse_qs(parsed.query)['autoplay'] == ['1']
        assert (parsed.path == '/embed/' + VIDEO[provider] if provider == 'youtube' else parse_qs(parsed.query)['bvid'] == [VIDEO[provider]])
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        bounds = iframe.bounding_box()
        assert bounds and bounds['x'] >= 0 and bounds['x'] + bounds['width'] <= page.viewport_size['width'] + 1
        if mobile:
            page.get_by_role('button', name='返回结果').click()
        else:
            page.keyboard.press('Escape')
        expect(iframe).to_have_count(0)
        expect(play).to_be_focused()
        play.click()
        expect(iframe).to_be_visible()
        page.go_back()
        expect(iframe).to_have_count(0)
        page.go_forward()
        expect(iframe).to_have_count(0)
        page.go_back()
        expect(play).to_be_visible()
        expect(term).to_have_value(TERM)
        next_page.click()
        expect(page.get_by_role('alert')).to_be_visible()
        previous.click()
        expect(play).to_be_visible()
        page.locator('.discovery-nav a[href$="ai"]').click()
        expect(page.locator('.discovery-form')).to_have_count(0)
        page.go_back()
        expect(play).to_be_visible()
        expect(term).to_have_value(TERM)
        term.fill(WATCH[provider])
        submit.click()
        direct_card = page.locator('.discovery-results li').filter(has_text=f'{provider} video 1')
        expect(direct_card).to_be_visible()
        expect(iframe).to_have_count(0)
        direct_card.get_by_role('button').click()
        page.frame_locator('iframe').locator('title').wait_for(state='attached')
        requests_before_reload = len(frames)
        page.reload()
        expect(direct_card).to_be_visible()
        expect(iframe).to_have_count(0)
        assert len(frames) == requests_before_reload
        frames.clear()
    page.locator('.discovery-nav a[href$="bangumi"]').click()
    page.locator('.discovery-results a[href^="/search?"]').click()
    assert urlsplit(page.url).path == '/search' and parse_qs(urlsplit(page.url).query)['q'] == [TERM]
    page.go_back()
    expect(page.locator('.discovery-results a[href^="https://bgm.tv"]')).to_be_visible()
    page.locator('.discovery-nav a[href$="acg"]').click()
    term.fill(TERM)
    submit.click()
    expect(page.locator('.discovery-results a[href^="magnet:"]')).to_have_attribute('href', MAGNET)
    expect(page.locator('.discovery-results a[href^="https://acg.rip"]')).to_be_visible()
    page.locator('.discovery-nav a[href$="tmdb"]').click()
    follow = '提醒我' if mobile else 'Remind me'
    remove = '取消提醒' if mobile else 'Remove reminder'
    premiere = page.get_by_role('button', name=f'{follow} · Premiere')
    expect(premiere).to_be_enabled()
    page.locator('select[name=kind]').select_option('tv')
    premiere.click()
    undo = page.get_by_role('button', name=f'{remove} · Premiere')
    expect(undo).to_be_enabled()
    assert set(releases) == {'tmdb-movie+42'}
    undo.click()
    expect(premiere).to_be_enabled()
    assert not releases
    page.locator('select[name=mode]').select_option('calendar')
    submit.click()
    page.get_by_role('button', name=f'{follow} · Pilot').click()
    expect(page.get_by_role('button', name=f'{remove} · Pilot')).to_be_enabled()
    assert set(releases) == {'tmdb-tv+84'}
    page.locator('select[name=mode]').select_option('actor')
    term.fill('Actor')
    submit.click()
    expect(page.locator('.discovery-results')).to_contain_text('Premiere')
    expect(page.locator('.discovery-results .track-action')).to_have_count(0)
    page.locator('.discovery-nav a[href$="shortdrama"]').click()
    term.fill(TERM)
    submit.click()
    drama = page.locator('.discovery-results').get_by_role('link', name='Drama')
    drama.click()
    assert urlsplit(page.url).path == '/play' and parse_qs(urlsplit(page.url).query) == {'source': ['fast'], 'id': ['71']}
    page.go_back()
    expect(drama).to_be_visible()
    expect(term).to_have_value(TERM)
    assert page.evaluate('document.documentElement.dataset.theme') == theme
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    context.close()
    print(f'PASS {lang}/{theme} {"375x812" if mobile else "1366x900"}: official iframe requests, links, focus, pagination, return navigation and TMDB tracking', flush=True)


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    with setup(args.binary) as (app, _), sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=args.chromium)
        try:
            for mobile in (False, True):
                exercise(browser, app, mobile)
        finally:
            browser.close()
