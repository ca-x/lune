#!/usr/bin/env python3
"""Verify Discover filters in Chromium against live Douban and the custom proxy path."""

import json
import re
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright
from smoke import CONFIG, arguments, setup


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        app.login().close()
        config = app.client.json(CONFIG)
        config['SiteConfig']['DoubanProxyType'] = 'direct'
        app.client.json(CONFIG, method='PUT', data=config)
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            context = browser.new_context(base_url=app.client.origin, locale='zh-CN', service_workers='block')
            context.add_cookies([{'name': c.name, 'value': c.value, 'url': app.client.origin} for c in app.client.cookies])
            page = context.new_page()
            page.set_default_timeout(20_000)
            nav = page.get_by_role('navigation', name='内容服务')
            results = page.get_by_role('list', name='发现结果')

            def row(name):
                return page.get_by_role('group', name=name, exact=True)

            def choose(group, option):
                button = row(group).get_by_role('button', name=option, exact=True)
                button.click()
                expect(button).to_have_attribute('aria-pressed', 'true')

            def go(**params):
                page.goto('/discover?' + urlencode({'provider': 'douban', **params}))

            def matching_cards(label, year, region, genre):
                cards = results.locator('.discovery-subtitle')
                cards.first.wait_for()
                entries = [text.split(' / ') for text in cards.all_text_contents()]
                assert all(item[0][:4].isdigit() and year(int(item[0][:4])) for item in entries), (label, entries)
                assert any(len(item) >= 3 and region in item[1] and genre in item[2] for item in entries), (label, entries)
                print(f'PASS live {label}: {len(entries)} cards', flush=True)

            go(kind='movie', view='tags', chart='喜剧')
            choose('地区', '中国大陆')
            choose('年代', '2024')
            matching_cards('电影：中国大陆 + 2024 + 喜剧', lambda year: year == 2024, '中国大陆', '喜剧')
            assert parse_qs(urlsplit(page.url).query)['tagGenre'] == ['喜剧']
            page.reload()
            expect(row('题材').get_by_role('button', name='喜剧', exact=True)).to_have_attribute('aria-pressed', 'true')

            nav.get_by_role('link', name='剧集', exact=True).click()
            expect(row('题材').get_by_role('button', name='古装', exact=True)).to_be_visible()
            expect(row('题材').get_by_role('button', name='纪录片', exact=True)).to_have_count(0)
            go(kind='tv', region='中国大陆', year='2024', tagGenre='古装')
            matching_cards('剧集：中国大陆 + 2024 + 古装', lambda year: year == 2024, '中国大陆', '古装')
            choose('内容类型', '综艺')
            expect(row('题材').get_by_role('button', name='古装', exact=True)).to_have_count(0)
            assert 'tagGenre' not in parse_qs(urlsplit(page.url).query)
            choose('题材', '真人秀')
            matching_cards('综艺：中国大陆 + 2024 + 真人秀', lambda year: year == 2024, '中国大陆', '真人秀')
            choose('内容类型', '动漫')
            expect(row('题材')).to_have_count(0)
            choose('地区', '日本')
            matching_cards('动漫：日本 + 2024', lambda year: year == 2024, '日本', '动画')

            nav.get_by_role('link', name='纪录片', exact=True).click()
            expect(row('题材')).to_have_count(0)
            expect(row('内容类型')).to_have_count(0)
            choose('地区', '英国')
            choose('年代', '2010 年代')
            choose('分类', '豆瓣高分')
            matching_cards('纪录片：英国 + 2010 年代 + 豆瓣高分', lambda year: 2010 <= year <= 2019, '英国', '纪录片')
            choose('分类', '全部')
            page.reload()
            expect(row('分类').get_by_role('button', name='全部', exact=True)).to_have_attribute('aria-pressed', 'true')

            go(kind='movie', chart='冷门佳片', region='日本', year='2024', tagGenre='科幻')
            expect(row('年代')).to_have_count(0)
            expect(row('题材')).to_have_count(0)
            results.locator('.discovery-card').first.wait_for()
            print('PASS live 冷门佳片：日本', flush=True)

            config['SiteConfig']['DiscoveryDirectSearch'] = True
            app.client.json(CONFIG, method='PUT', data=config)
            page.reload()
            expect(results.locator('.discovery-card').first).to_have_attribute('href', re.compile(r'^/search\?q='))
            config['SiteConfig']['DiscoveryDirectSearch'] = False
            app.client.json(CONFIG, method='PUT', data=config)

            proxy = upstream.origin + '/discovery-proxy?url='
            page.evaluate('([key, address]) => localStorage.setItem(key, JSON.stringify({doubanData: {mode: "custom", address}}))',
                          [f'lune.provider-routes.v1.{app.owner}', proxy])
            captured = []

            def custom(route):
                target = urlsplit(parse_qs(urlsplit(route.request.url).query)['url'][0])
                captured.append((target.path, parse_qs(target.query)))
                route.fulfill(json={'items': [{'id': '123', 'type': 'tv', 'title': '代理纪录片'}]},
                              headers={'Access-Control-Allow-Origin': '*'})

            page.route('**/discovery-proxy?*', custom)
            go(kind='tv', genre='documentary', region='英国', year='2010年代', chart='豆瓣高分')
            expect(results.get_by_text('代理纪录片', exact=True)).to_be_visible()
            path, params = captured[-1]
            assert path == '/rexxar/api/v2/tv/recommend', path
            assert params['tags'] == ['纪录片,英国,2010年代'] and params['sort'] == ['S'], params
            assert json.loads(params['selected_categories'][0]) == {'类型': '纪录片', '地区': '英国'}, params
            go(kind='movie', chart='冷门佳片', region='日本')
            expect(results.get_by_text('代理纪录片', exact=True)).to_be_visible()
            path, params = captured[-1]
            assert path == '/rexxar/api/v2/subject/recent_hot/movie', path
            assert params['category'] == ['冷门佳片'] and params['type'] == ['日本'], params
            print('PASS custom proxy preserves country, decade, category and sort', flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        run(arguments(__doc__, browser=True), driver)
