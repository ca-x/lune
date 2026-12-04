#!/usr/bin/env python3
"""Exercise per-account home shelves with the real app, Chromium and a loopback Douban proxy.

Set LUNE_HOME_SCREENSHOTS to a directory to save desktop and mobile screenshots.
LUNE_HOME_FIXTURE_ART may point to a directory of JPG posters for the screenshots.
"""
import base64
import json
import os
import secrets
import threading
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright
from smoke import Client, CONFIG, FixtureHandler, arguments, setup

GROUPS = ['movies', 'series', 'animation', 'variety']
PARAMS = {'全部': ('movie', '热门'), 'tv': ('tv', 'tv'),
          'tv_animation': ('tv', 'tv'), 'show': ('tv', 'show')}
TITLES = ['静海漫步', '地出', '极光轨道', '火星落日', '环绕土星', '海王星的颜色']
DOCUMENTARY = '群星的诞生'
TAGGED_FILM = '月球片单样片'
POSTER_IDS = ['as11-40-5903', 'as08-14-2383', 'iss035e008716', 'PIA07997', 'PIA11141', 'PIA00057']
YEARS = [1969, 1968, 2013, 2005, 2008, 1989]
PNG = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/l9sAAAAASUVORK5CYII=')


class Douban(FixtureHandler):
    def do_GET(self):
        request = urlsplit(self.path)
        if request.path == '/cms/shortdrama':
            action = parse_qs(request.query).get('ac', [''])[0]
            item = {'vod_id': '91', 'vod_name': '本地短剧', 'type_id': '8', 'type_name': '短剧精选'}
            if action == 'list':
                data = {'class': [{'type_id': '8', 'type_name': '短剧精选'}]}
            elif action == 'detail':
                data = {'list': [item, {**item, 'vod_id': '92', 'vod_name': '普通电影', 'type_id': '9'}]}
            else:
                data = {'list': [], 'page': 1, 'pagecount': 1}
            return self.reply(json.dumps(data).encode(), 'application/json')
        if request.path not in ('/data', '/poster'):
            return super().do_GET()
        target = urlsplit(parse_qs(request.query)['url'][0])
        self.server.events.append((request.path, target.path, target.query))
        if request.path == '/poster':
            index = int(Path(target.path).stem)
            posters = self.server.posters
            if posters:
                return self.reply(posters[index % len(posters)].read_bytes(), 'image/jpeg')
            return self.reply(PNG, 'image/png')
        params = parse_qs(target.query)
        if target.path == '/j/search_subjects':
            assert params['tag'] == ['热门']
            rows = [{'id': '930', 'title': TAGGED_FILM, 'rate': '8.4',
                     'cover': 'https://img9.doubanio.com/view/photo/0.jpg'}]
            return self.reply(json.dumps({'subjects': rows}).encode(), 'application/json')
        if target.path.endswith('/recommend'):
            selected = json.loads(params['selected_categories'][0])
            assert selected in ({}, {'地区': '日本'}, {'形式': '电视剧'}, {'形式': '综艺'})
            page = int(params['start'][0]) // 20
            rows = [{'id': str(500 + page * 20 + i), 'title': f'豆瓣片单 {page + 1}·{i + 1}',
                     'year': 2026, 'rating': {'value': 7.3}, 'type': 'movie',
                     'pic': {'normal': f'https://img9.doubanio.com/view/photo/{i % len(TITLES)}.jpg'}}
                    for i in range(20 if page == 0 else 4)]
            rows.append({'id': '901', 'title': '推荐列表卡片', 'type': 'doulist'})
            return self.reply(json.dumps({'items': rows, 'total': 24}).encode(), 'application/json')
        kind = params['type'][0]
        media = target.path.rsplit('/', 1)[-1]
        chart = params['category'][0]
        default = kind in PARAMS and (media, chart) == PARAMS[kind]
        filtered = (media == 'movie' and kind in ('全部', '日本') and chart in ('热门', '冷门佳片', '最新', '豆瓣高分')) or (
            media == 'tv' and ((chart == 'show' and kind == 'show_foreign') or (chart == 'tv' and kind == 'tv_documentary')))
        if target.hostname != 'm.douban.com' or not (default or filtered):
            return self.reply(b'unknown category', 'text/plain', 400)
        if kind == '全部' and not self.server.movies.wait(12):
            return self.reply(b'timed out', 'text/plain', 504)
        if kind == 'tv_animation' and not self.server.animation.is_set():
            return self.reply(b'temporarily unavailable', 'text/plain', 503)
        offset = list(PARAMS).index(kind) if kind in PARAMS else 0
        rows = [{'id': str(i+100), 'title': TITLES[(i+offset) % len(TITLES)],
                 'card_subtitle': f'{YEARS[(i+offset) % len(TITLES)]} / 纪录片', 'rating': {'value': 8.4},
                 'pic': {'normal': f'https://img9.doubanio.com/view/photo/{(i+offset) % len(TITLES)}.jpg'}}
                for i in range(len(TITLES))]
        if kind == 'tv_documentary':
            rows = [{**rows[0], 'id': '318', 'title': DOCUMENTARY}]
        self.reply(json.dumps({'items': rows}).encode(), 'application/json')


def set_plugin(client, plugin, on):
    client.json('/api/plugins', method='PUT', data={'id': plugin, 'enabled': on})


def settings(user):
    return '/api/home/douban?' + urlencode({'expectedUser': user})


def screenshot(page, name):
    path = os.environ.get('LUNE_HOME_SCREENSHOTS')
    if path:
        Path(path).mkdir(exist_ok=True, parents=True)
        page.screenshot(path=str(Path(path) / (name + '.png')))


def configure(app, server):
    server.RequestHandlerClass = Douban
    server.events = []
    server.movies, server.animation = threading.Event(), threading.Event()
    art = os.environ.get('LUNE_HOME_FIXTURE_ART')
    server.posters = [Path(art) / f'{id}-zh.jpg' for id in POSTER_IDS] if art else []
    config = app.client.json(CONFIG)
    config['api_site'] = {'fast': {'name': 'Observatory', 'api': server.origin + '/cms/fast'}}
    config['api_site']['short'] = {'name': 'Short drama fixture', 'api': server.origin + '/cms/shortdrama', 'type': 'shortdrama'}
    config['SiteConfig'].update(DoubanProxyType='custom', DoubanProxy=server.origin + '/data?url=',
                                DoubanImageProxyType='custom', DoubanImageProxy=server.origin + '/poster?url=')
    app.client.json(CONFIG, method='PUT', data=config)
    return config


def discovery_test(page, server):
    page.set_viewport_size({'width': 390, 'height': 844})
    movie = page.get_by_role('region', name='热门电影')
    more = movie.get_by_role('link', name='查看更多热门电影')
    rail = movie.locator('.douban-rail')
    left = movie.get_by_role('button', name='向前浏览', include_hidden=True)
    expect(left).to_be_hidden()
    right = movie.get_by_role('button', name='向后浏览')
    right.press('Enter')
    page.wait_for_function("document.getElementById('douban-rail-movies').scrollLeft > 100")
    more.focus()
    before_left = rail.evaluate('e => e.scrollLeft')
    def movie_requests():
        return sum(path == '/data' and target.endswith('/movie') for path, target, _ in server.events)
    count = movie_requests()
    more.press('Enter')
    nav = page.get_by_role('navigation', name='内容服务')
    expect(nav.get_by_role('link', name='电影', exact=True)).to_have_attribute('aria-current', 'page')
    results = page.get_by_role('list', name='发现结果')
    expect(results.get_by_text(TITLES[0], exact=True)).to_be_visible()
    assert movie_requests() == count
    browse_by = page.get_by_role('button', name='浏览方式', exact=False)
    browse_by.click()
    menu = page.get_by_role('listbox', name='浏览方式')
    expect(menu).to_be_visible()
    menu.get_by_role('option', name='标签片单').click()
    expect(results.get_by_text(TAGGED_FILM, exact=True)).to_be_visible()
    expect(browse_by).to_contain_text('标签片单')
    expect(browse_by).to_be_focused()
    browse_by.press('Enter')
    page.keyboard.press('Home')
    page.keyboard.press('Enter')
    expect(results.get_by_text(TITLES[0], exact=True)).to_be_visible()
    expect(browse_by).to_contain_text('分类榜单')
    charts = page.get_by_role('group', name='分类')
    regions = page.get_by_role('group', name='地区')
    expect(charts.get_by_role('button', name='热门电影')).to_have_attribute('aria-pressed', 'true')
    charts.get_by_role('button', name='冷门佳片').press('Enter')
    expect(charts.get_by_role('button', name='冷门佳片')).to_be_focused()
    regions.get_by_role('button', name='日本').click()
    expect(results.get_by_text(TITLES[0], exact=True)).to_be_visible()
    assert any(parse_qs(q).get('category') == ['冷门佳片'] and parse_qs(q).get('type') == ['日本']
               for path, _, q in server.events if path == '/data')
    page.set_viewport_size({'width': 320, 'height': 820})
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    screenshot(page, 'discover-narrow')
    charts.get_by_role('button', name='全部', exact=True).click()
    expect(results.get_by_text('豆瓣片单 1·1', exact=True)).to_be_visible()
    expect(results.get_by_text('推荐列表卡片')).to_have_count(0)
    page.get_by_role('button', name='下一页').press('Enter')
    expect(results.get_by_text('豆瓣片单 2·1', exact=True)).to_be_visible()
    expect(page.get_by_role('heading', name='电影', exact=True)).to_be_focused()
    page.set_viewport_size({'width': 390, 'height': 844})
    page.get_by_role('link', name='返回首页').click()
    expect(more).to_be_focused()
    page.wait_for_function("left => Math.abs(document.getElementById('douban-rail-movies').scrollLeft-left)<4", arg=before_left)
    for label, title in [('热门剧集', '剧集'), ('热门动漫', '动漫'), ('热门综艺', '综艺')]:
        target = page.get_by_role('region', name=label).get_by_role('link', name='查看更多' + label)
        target.click()
        expect(nav.get_by_role('link', name='剧集', exact=True)).to_have_attribute('aria-current', 'page')
        expect(page.get_by_role('heading', name=title, exact=True)).to_be_visible()
        expect(page.get_by_role('group', name='类型').get_by_role('button', name=title, exact=True)).to_have_attribute('aria-pressed', 'true')
        page.go_back()
        expect(target).to_be_focused()
    more.click()
    documentary = nav.get_by_role('link', name='纪录片', exact=True)
    documentary.press('Enter')
    expect(documentary).to_have_attribute('aria-current', 'page')
    expect(page.get_by_role('heading', name='纪录片', exact=True)).to_be_visible()
    expect(results.locator('li').first).to_contain_text(DOCUMENTARY)
    expect(results.get_by_text(TITLES[0], exact=True)).to_have_count(0)
    assert any(parse_qs(q).get('type') == ['tv_documentary']
               for path, _, q in server.events if path == '/data')
    expect(page.locator('.discovery-media-filters')).to_have_count(0)
    search = results.get_by_role('link', name='搜索片库', exact=True)
    with page.expect_request(lambda request: urlsplit(request.url).path in ('/api/search', '/api/search/ws')
                             and parse_qs(urlsplit(request.url).query).get('q') == [DOCUMENTARY]):
        search.press('Enter')
    expect(page.locator('input[name="q"]')).to_have_value(DOCUMENTARY)
    page.go_back()
    expect(documentary).to_have_attribute('aria-current', 'page')
    nav.get_by_role('link', name='短剧', exact=True).click()
    expect(results.get_by_text('本地短剧')).to_be_visible()
    expect(page.get_by_text('普通电影')).to_have_count(0)
    settings_button = page.get_by_role('button', name='页面设置')
    settings_button.click()
    settings = page.get_by_role('dialog', name='发现页面设置')
    settings.get_by_label('短剧', exact=True).uncheck()
    settings.get_by_label('纪录片', exact=True).uncheck()
    settings.get_by_role('button', name='保存').click()
    expect(nav.get_by_role('link', name='短剧', exact=True)).to_have_count(0)
    page.reload()
    expect(nav.get_by_role('link', name='电影', exact=True)).to_be_visible()
    expect(nav.get_by_role('link', name='短剧', exact=True)).to_have_count(0)
    expect(documentary).to_have_count(0)
    page.get_by_role('link', name='返回首页').click()
    expect(more).to_be_focused()
    print('PASS Discover documentary list without an empty filter panel, title search in the library, Douban charts and recommendations, saved type visibility, short-drama source, keyboard focus and rail scroll restoration', flush=True)


def discovery_layout_test(browser, owner):
    ctx = browser.new_context(base_url=owner.origin, locale='en-US', color_scheme='dark', has_touch=True,
                              viewport={'width': 320, 'height': 820})
    ctx.add_init_script("localStorage.setItem('lune.palette', 'tide')")
    ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': owner.origin} for c in owner.cookies])
    page = ctx.new_page()
    page.goto('/discover?provider=douban&kind=movie')
    results = page.get_by_role('list', name='Discovery results')
    expect(results.get_by_text(TITLES[0], exact=True)).to_be_visible()
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    expect(page.get_by_role('link', name='Films', exact=True)).to_have_attribute('aria-current', 'page')
    screenshot(page, 'discover-mobile-dark-en')
    browse_by = page.get_by_role('button', name='Browse by', exact=False)
    browse_by.tap()
    menu = page.get_by_role('listbox', name='Browse by')
    expect(menu).to_be_visible()
    menu.get_by_role('option', name='Tagged lists').tap()
    expect(results.get_by_text(TAGGED_FILM, exact=True)).to_be_visible()
    browse_by.tap()
    menu.get_by_role('option', name='Category charts').tap()
    expect(results.get_by_text(TITLES[0], exact=True)).to_be_visible()
    page.set_viewport_size({'width': 1440, 'height': 900})
    expect(results.locator('img').first).to_be_visible()
    results.locator('img').first.evaluate('image => image.decode()')
    screenshot(page, 'discover-desktop-dark-en')
    page.goto('/discover?provider=douban&kind=tv&genre=documentary&view=tags')
    expect(page.get_by_role('link', name='Documentaries', exact=True)).to_have_attribute('aria-current', 'page')
    expect(results.get_by_text(DOCUMENTARY, exact=True)).to_be_visible()
    expect(page.locator('.discovery-media-filters')).to_have_count(0)
    screenshot(page, 'discover-documentary-desktop-dark-en')
    page.set_viewport_size({'width': 320, 'height': 820})
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    screenshot(page, 'discover-documentary-mobile-dark-en')
    ctx.close()


def browser_test(app, server, browser, reader):
    owner = app.client
    ctx = browser.new_context(base_url=owner.origin, locale='zh-CN', reduced_motion='reduce', viewport={'width': 1280, 'height': 420})
    ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': owner.origin} for c in owner.cookies])
    p = ctx.new_page()
    requests, errors = [], []
    p.on('request', lambda r: requests.append(r.url))
    p.on('pageerror', lambda e: errors.append(str(e)))
    p.goto('/nas')
    expect(p.get_by_role('heading', name='NAS 片库未启用')).to_be_visible()
    assert not any('/api/nas/' in url for url in requests)
    p.goto('/')
    home = p.locator('#home-douban')
    expect(p.locator('.library-destinations a[href^="#"]')).to_have_count(0)
    expect(p.locator('.spotlight')).to_be_visible()
    assert home.evaluate("el => Boolean(document.querySelector('.spotlight').compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING)")
    series = home.get_by_role('region', name='热门剧集')
    expect(series.locator('a.film-card').first).to_have_attribute('href', '/play?' + urlencode({'title': TITLES[1], 'year': YEARS[1]}))
    expect(p.locator('#source-catalog a.film-card').first).to_be_visible()
    expect(p.locator('a[href="/nas"]')).to_have_count(0)
    movies = home.get_by_role('region', name='热门电影')
    assert not server.movies.is_set()
    expect(movies.locator('.list-skeleton-posters')).to_be_visible()
    expect(movies.locator('a.film-card')).to_have_count(0)
    groups = home.locator('.douban-shelf h3')
    expect(groups).to_have_text(['热门电影', '热门剧集', '热门动漫', '热门综艺'])
    assert all(parse_qs(q)['type'][0] in ('tv', '全部') for path, _, q in server.events if path == '/data')
    p.set_viewport_size({'width': 1280, 'height': 850})
    home.scroll_into_view_if_needed()
    server.movies.set()
    expect(movies.locator('a.film-card')).to_have_count(len(TITLES))
    expect(movies.locator('.list-skeleton-posters')).to_have_count(0)
    anime = home.get_by_role('region', name='热门动漫')
    anime.scroll_into_view_if_needed()
    retry = anime.get_by_role('button', name='重试')
    expect(retry).to_be_visible()
    before = sum(path == '/data' and parse_qs(q)['type'] == ['tv'] for path, _, q in server.events)
    server.animation.set()
    retry.click()
    expect(anime.locator('a.film-card')).to_have_count(len(TITLES))
    assert before == sum(path == '/data' and parse_qs(q)['type'] == ['tv'] for path, _, q in server.events)
    home.get_by_role('region', name='热门综艺').scroll_into_view_if_needed()
    expect(home.get_by_role('region', name='热门综艺').locator('a.film-card')).to_have_count(len(TITLES))
    assert set(parse_qs(q)['type'][0] for path, _, q in server.events if path == '/data') == set(PARAMS)
    home.evaluate('el => el.scrollIntoView()')
    p.wait_for_function('Array.from(document.querySelectorAll("#home-douban img")).some(i=>i.naturalWidth>0)')
    screenshot(p, 'desktop-home')
    discovery_test(p, server)
    p.set_viewport_size({'width': 1280, 'height': 850})
    layout_button = p.get_by_role('button', name='自定义首页')
    layout_dialog = p.get_by_role('dialog', name='自定义首页')
    layout_button.click()
    layout_dialog.get_by_role('button', name='下移片库焦点海报').click()
    layout_dialog.get_by_role('button', name='保存').click()
    expect(layout_dialog).to_have_count(0)
    assert owner.json('/api/home/layout?expectedUser=' + app.owner)['sections'][:2] == ['douban', 'spotlight']
    assert reader.json('/api/home/layout?expectedUser=reader')['sections'][:2] == ['spotlight', 'douban']
    layout_button.click()
    layout_dialog.get_by_role('button', name='恢复默认').click()
    expect(layout_dialog).to_have_count(0)
    rail = series.locator('.douban-rail')
    assert rail.evaluate("el => getComputedStyle(el).scrollbarWidth") == 'none'
    choose = home.get_by_role('button', name='选择分类')
    choose.click()
    editor = p.get_by_role('dialog', name='首页显示的分类')
    expect(editor.get_by_role('checkbox')).to_have_count(4)
    editor.get_by_label('热门动漫', exact=True).uncheck()
    editor.get_by_label('热门综艺', exact=True).uncheck()
    editor.get_by_role('button', name='上移热门剧集').click()
    screenshot(p, 'desktop-settings')
    editor.get_by_role('button', name='保存', exact=True).click()
    expect(groups).to_have_text(['热门剧集', '热门电影'])
    assert owner.json(settings(app.owner))['sections'] == ['series', 'movies']
    assert reader.json(settings('reader'))['sections'] == GROUPS
    first_poster = series.locator('img').first
    first_poster.evaluate('img => img.decode()')
    poster_source = urlsplit(parse_qs(urlsplit(first_poster.get_attribute('src')).query)['url'][0]).path
    before = len(server.events)
    p.reload()
    expect(groups).to_have_text(['热门剧集', '热门电影'])
    expect(series.locator('a.film-card')).to_have_count(len(TITLES))
    series.locator('img').first.evaluate('img => img.decode()')
    assert not any(path == '/data' or (path == '/poster' and target == poster_source)
                   for path, target, _ in server.events[before:])
    p.set_viewport_size({'width': 390, 'height': 844})
    home.evaluate('el => el.scrollIntoView()')
    expect(series.locator('img').first).to_be_visible()
    assert p.evaluate('document.documentElement.scrollWidth <= innerWidth')
    screenshot(p, 'mobile-home')
    back = series.get_by_role('button', name='向前浏览', include_hidden=True)
    forward = series.get_by_role('button', name='向后浏览')
    expect(back).to_be_hidden()
    poster = rail.locator('.poster').first.bounding_box()
    right_arrow = forward.bounding_box()
    assert abs(right_arrow['y'] + right_arrow['height'] / 2 - poster['y'] - poster['height'] / 2) <= 2
    forward.press('Enter')
    expect(series.get_by_role('button', name='向前浏览')).to_be_enabled()
    assert rail.evaluate('el => el.scrollLeft') > 0
    p.set_viewport_size({'width': 320, 'height': 780})
    choose.press('Enter')
    expect(editor).to_be_visible()
    assert editor.evaluate('el => el.scrollWidth === el.clientWidth')
    assert editor.locator('label span').evaluate_all('(els) => els.every(el => el.clientWidth >= 64)')
    screenshot(p, 'narrow-settings')
    p.keyboard.press('Escape')
    expect(choose).to_be_focused()
    choose.click()
    editor.get_by_label('热门剧集', exact=True).uncheck()
    editor.get_by_label('热门电影', exact=True).uncheck()
    editor.get_by_role('button', name='保存', exact=True).click()
    expect(home.get_by_text('尚未选择首页分类。')).to_be_visible()
    before = len(server.events)
    p.reload()
    expect(home.get_by_text('尚未选择首页分类。')).to_be_visible()
    p.wait_for_load_state('networkidle')
    assert before == len(server.events)
    choose.click()
    editor.get_by_role('button', name='恢复站点默认').click()
    expect(groups).to_have_text(['热门电影', '热门剧集', '热门动漫', '热门综艺'])
    set_plugin(owner, 'douban-catalog', False)
    set_plugin(owner, 'nas-library', True)
    p.goto('about:blank')
    requests.clear()
    before = len(server.events)
    p.goto('/')
    expect(p.locator('#source-catalog a.film-card').first).to_be_visible()
    expect(p.locator('.library-destinations a[href="/nas"]')).to_be_visible()
    expect(home).to_have_count(0)
    p.wait_for_load_state('networkidle')
    assert before == len(server.events)
    assert not any('/douban' in url or 'doubanio.' in url for url in requests)
    p.locator('.library-destinations a[href="/nas"]').click()
    expect(p.get_by_text('还没有存储连接', exact=True)).to_be_visible()
    assert not errors, errors
    ctx.close()
    print('PASS fast series and CMS while movies blocked, deferred shelves, local retry, aggregate play URL, all four upstream mappings, change order, empty, reset, fresh navigation after disable has zero Douban requests; separate opted-in NAS', flush=True)


def poster_cache_test(owner, reader, config, server):
    poster = '/api/provider-image/douban?' + urlencode({'url': 'https://img9.doubanio.com/view/photo/99.jpg'})
    before = len(server.events)
    with owner.open(poster) as response:
        assert response.headers['Cache-Control'] == 'private, no-cache'
        tag = response.headers['ETag']
        assert response.read()
    assert len(server.events) == before + 1
    with reader.open(poster, status=304, headers={'If-None-Match': f'"unrelated", W/{tag}'}) as response:
        assert not response.read()
    assert len(server.events) == before + 1
    original = config['SiteConfig']['DoubanImageProxy']
    config['SiteConfig']['DoubanImageProxy'] = server.origin + '/poster?alternate=1&url='
    owner.json(CONFIG, method='PUT', data=config)
    reader.open(poster).close()
    assert len(server.events) == before + 2
    set_plugin(reader, 'douban-image', False)
    reader.open(poster, status=403, headers={'If-None-Match': tag}).close()
    set_plugin(reader, 'douban-image', True)
    set_plugin(reader, 'douban-catalog', False)
    reader.open(poster, status=403, headers={'If-None-Match': tag}).close()
    assert len(server.events) == before + 2
    set_plugin(reader, 'douban-catalog', True)
    config['SiteConfig']['DoubanImageProxy'] = original
    owner.json(CONFIG, method='PUT', data=config)
    print('PASS poster validator, cold miss on owner route change, and plugin gates on warm 304 requests', flush=True)


def run(args):
    with setup(args.binary) as (app, server), sync_playwright() as pw:
        owner = app.client
        app.login().close()
        config = configure(app, server)
        reader = Client(owner.origin)
        secret = secrets.token_urlsafe(20)
        reader.json('/api/register', method='POST', data={'username': 'reader', 'password': secret, 'confirmPassword': secret})
        for client, name in [(owner, app.owner), (reader, 'reader')]:
            assert client.json(settings(name)) == {'sections': GROUPS, 'defaults': GROUPS}
            client.open('/api/nas/sources', status=403).close()
            client.open('/api/nas/items/fixture/stream?source=fixture', method='HEAD', status=403).close()
        owner.open(settings('reader'), method='PUT', data={'sections': []}, status=409).close()
        owner.open(settings(app.owner), method='PUT', data={'sections': ['series', 'series']}, status=400).close()
        owner.open(settings(app.owner), method='PUT', data={'sections': ['news']}, status=422).close()
        poster_cache_test(owner, reader, config, server)
        with pw.chromium.launch(executable_path=args.chromium) as browser:
            browser_test(app, server, browser, reader)
            set_plugin(owner, 'douban-catalog', True)
            discovery_layout_test(browser, owner)
            set_plugin(owner, 'douban-catalog', False)
        owner.open(settings(app.owner), status=403).close()
        owner.open('/api/douban/recommends?kind=movie', status=403).close()
        owner.open(settings(app.owner), method='PUT', data={'reset': True}, status=403).close()
        assert reader.json(settings('reader'))['sections'] == GROUPS
        reader.open('/api/nas/sources', status=403).close()
        assert owner.json('/api/nas/sources') == {'sources': []}
        set_plugin(reader, 'douban-data', False)
        assert reader.json(settings('reader'))['sections'] == GROUPS
        config['HomePageConfig'] = {'showNewAnime': False}
        owner.json(CONFIG, method='PUT', data=config)
        assert reader.json(settings('reader'))['sections'] == ['movies', 'series', 'variety']
        chosen = ['variety', 'series']
        reader.json(settings('reader'), method='PUT', data={'sections': chosen})
        account = pw.request.new_context(base_url=owner.origin)
        assert account.post('/api/login', data={'username': app.owner, 'password': app.secret}).ok
        phrase = secrets.token_urlsafe(24)
        exported = account.post('/api/admin/data_migration/export', data={'password': phrase})
        assert exported.ok
        reader.json(settings('reader'), method='PUT', data={'sections': []})
        restored = account.post('/api/admin/data_migration/import', multipart={
            'password': phrase, 'file': {'name': 'fixture.dat', 'mimeType': 'application/octet-stream', 'buffer': exported.body()}})
        assert restored.ok, restored.status
        account.dispose()
        app.stop()
        app.start()
        app.login().close()
        reader.json('/api/login', method='POST', data={'username': 'reader', 'password': secret})
        assert reader.json(settings('reader'))['sections'] == chosen
        config['DoubanConfig'] = {'enabled': False}
        owner.json(CONFIG, method='PUT', data=config)
        assert 'douban-catalog' not in [p['id'] for p in reader.json('/api/plugins')['plugins']]
        reader.open(settings('reader'), status=403).close()
        reader.open('/api/douban/categories?kind=tv&category=show&type=show', status=403).close()
        print('PASS real owner/reader rights, independent defaults, namespaced preferences, empty vs reset, account mismatch, malformed options, encrypted restore and restart, site disable, acceleration-independent content access and NAS opt-in', flush=True)


if __name__ == '__main__':
    run(arguments(__doc__, browser=True))
