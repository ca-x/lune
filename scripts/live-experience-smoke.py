#!/usr/bin/env python3
"""Local Chromium, disposable accounts, loopback IPTV and XMLTV."""
import os
import secrets
import subprocess
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright
from smoke import Client, CONFIG, FixtureHandler, arguments, setup

start = datetime(2026, 12, 2, 10, tzinfo=timezone.utc)
now = start + timedelta(minutes=30)
long_name = '绕城网络电视高清频道' * 18

def stamp(minutes):
    return (start + timedelta(minutes=minutes)).strftime('%Y%m%d%H%M%S +0000')

def assert_aligned(*controls):
    boxes = [control.bounding_box() for control in controls]
    centers = [box['y'] + box['height'] / 2 for box in boxes]
    assert max(centers) - min(centers) < 1, boxes

def assert_player_handle(divider, handle, viewport_height):
    boundary, button = divider.bounding_box(), handle.bounding_box()
    assert abs(viewport_height / 2 - button['y'] - button['height'] / 2) < 1, button
    assert abs(boundary['x'] + boundary['width'] / 2 - button['x'] - button['width'] / 2) < 1, (boundary, button)
    assert button['width'] >= 44 and button['height'] >= 44, button

class Upstream(FixtureHandler):
    def do_GET(self):
        path = urlsplit(self.path).path
        if path == '/local.m3u':
            return self.reply(b'#EXTM3U url-tvg="guide.xml"\n#EXTINF:-1 tvg-id="news-id" group-title="A",Fixture News\n/news.m3u8\n#EXTINF:-1 group-title="B",Fixture Music\n/music.m3u8\n', 'application/x-mpegurl')
        if path == '/many.m3u':
            shared = '#EXTINF:-1 tvg-id="shared-id" group-title="A",Fixture Shared\n'
            rows = ''.join(f'#EXTINF:-1,Fixture Channel {i}\n/channel{i}.m3u8\n' for i in range(62))
            return self.reply(('#EXTM3U\n' + shared + '/shared-first.m3u8\n' + rows + shared + '/shared-last.m3u8\n').encode(), 'application/x-mpegurl')
        if path == '/resume.m3u':
            entries = {
                'news': '#EXTINF:-1 tvg-id="resume-news" group-title="Live",Station News\n/media/film.mp4?station=news\n',
                'sport': f'#EXTINF:-1 tvg-id="resume-sport" group-title="Live",Station Sport\n/media/film.mp4?edition={self.server.resume_edition}\n',
            }
            body = '#EXTM3U\n' + ''.join(entries[k] for k in self.server.resume_channels)
            return self.reply(body.encode(), 'application/x-mpegurl')
        if path == '/guide.xml':
            body = '<tv><channel id="news-id"><display-name>Fixture News</display-name></channel>' + ''.join(
                f'<programme start="{stamp(a)}" stop="{stamp(b)}" channel="news-id"><title>{name}</title></programme>'
                for a, b, name in [(60, 75, 'Up next fixture'), (0, 60, 'On now fixture'), (75, 105, 'Later fixture')]) + '</tv>'
            return self.reply(body.encode(), 'application/xml')
        return super().do_GET()

args = arguments(__doc__, browser=True)
evidence = os.environ.get('LUNE_LIVE_SCREENSHOTS')
with setup(args.binary) as (app, upstream), sync_playwright() as pw:
    upstream.RequestHandlerClass = Upstream
    app.login().close()
    owner = app.client
    cfg = owner.json(CONFIG)
    cfg['lives'] = {
        'fixture': {'name': 'Fixture TV', 'url': upstream.origin + '/local.m3u'},
        'legacy': {'url': upstream.origin + '/local.m3u?source=legacy'},
        'long': {'name': long_name, 'url': upstream.origin + '/many.m3u'},
    }
    owner.json(CONFIG, method='PUT', data=cfg)
    secret = secrets.token_hex(12)
    owner.json('/api/admin/user', method='POST',data={'action':'add','targetUsername':'reader','targetPassword':secret})
    reader = Client(owner.origin)
    reader.open('/api/login',method='POST',data={'username':'reader','password':secret}).close()
    browser = pw.chromium.launch(executable_path=args.chromium)
    def page(client,locale,width):
        ctx = browser.new_context(base_url=client.origin, locale=locale, timezone_id='UTC',viewport={'width':width,'height':900},service_workers='block')
        ctx.add_cookies([{'name':c.name,'value':c.value,'url':client.origin} for c in client.cookies])
        ctx.route('**/*', lambda r: r.continue_() if r.request.url.startswith((owner.origin+'/', upstream.origin+'/')) else r.abort())
        p = ctx.new_page()
        p.clock.install(time=now)
        p.goto('/live')
        return p
    p = page(owner,'zh-CN',320)
    other = page(reader,'en-US',1150)
    news = p.get_by_role('button',name='Fixture News A',exact=True)
    music = p.get_by_role('button',name='Fixture Music B',exact=True)
    expect(other.get_by_role('button', name='Show favorites', exact=True)).to_be_enabled()
    assert_aligned(other.locator('.channel-searchbox'), other.locator('.channel-favorites-filter'),
                   other.get_by_role('combobox', name='Group', exact=True))
    star = p.get_by_role('button',name='收藏 Fixture News',exact=True)
    news.press('ArrowDown')
    expect(music).to_be_focused()
    music.press('ArrowUp')
    expect(news).to_be_focused()
    expect(star).to_have_attribute('aria-pressed','false')
    star.press('Space')
    expect(star).to_have_attribute('aria-pressed','true')
    assert not urlsplit(p.url).query
    endpoints = '/api/live/favorites?expectedUser='
    key = owner.json(endpoints+app.owner)['favorites'][0]
    assert len(key) == 64 and reader.json(endpoints+'reader')['favorites'] == []
    reader.open(endpoints+app.owner,method='PUT',status=409,data={'key':key,'saved':False}).close()
    owner.open(endpoints+app.owner,method='PUT',status=400,data={'key':'https://example.org/signed','saved':True}).close()
    expect(other.get_by_role('button',name='Favorite Fixture News',exact=True)).to_have_attribute('aria-pressed','false')
    p.reload()
    expect(star).to_have_attribute('aria-pressed','true')
    only = p.get_by_role('button',name='只看收藏',exact=True)
    only.press('Enter')
    expect(music).to_have_count(0)
    news.press('Enter')
    expect(p.get_by_role('heading',name='Fixture News')).to_be_focused()
    epg = p.get_by_role('region',name='电视节目')
    expect(epg.get_by_text('正在播',exact=True)).to_be_visible()
    expect(epg.locator('dl').get_by_text('On now fixture',exact=True)).to_be_visible()
    expect(epg.locator('dl').get_by_text('Up next fixture',exact=True)).to_be_visible()
    progress = epg.get_by_role('progressbar',name='当前节目进度')
    assert 0.48 < progress.evaluate('n => n.position') < 0.52
    assert p.evaluate('document.documentElement.scrollWidth <= innerWidth')
    p.get_by_role('button', name='选台', exact=True).press('Enter')
    expect(p.get_by_role('region', name='频道', exact=True)).to_be_focused()
    expect(p.get_by_role('button', name='收起频道列表', exact=True)).to_have_count(0)
    epg.scroll_into_view_if_needed()
    if evidence:
        output = Path(evidence)
        output.mkdir(parents=True, exist_ok=True)
        p.screenshot(path=output/'epg-mobile-320.png', animations='disabled')
    epg.get_by_text('完整节目单',exact=True).press('Enter')
    expect(epg.get_by_text('Later fixture',exact=True)).to_be_visible()
    p.clock.fast_forward(31*60_000)
    expect(epg.locator('dl')).to_contain_text('Up next fixture')
    expect(epg.locator('dl')).to_contain_text('Later fixture')
    expect(epg.locator('dl')).not_to_contain_text('On now fixture')
    star.press('Space')
    expect(only).to_be_focused()
    expect(p.get_by_text('这个直播源还没有收藏频道')).to_be_visible()
    assert owner.json(endpoints+app.owner)['favorites'] == []
    print('PASS keyboard channel navigation, favorite add/filter/remove/reload, per-account and stale-session isolation, real XMLTV on-now and up-next at 320px, full guide, time rollover',flush=True)

    p.goto('/live?source=long')
    source = p.get_by_role('combobox', name='直播源', exact=True)
    expect(source).to_have_value('long')
    expect(source.locator('option:checked')).to_have_text(long_name)
    for browser_page in (p, other):
        browser_page.goto('/live?source=long')
        picker = browser_page.get_by_role('combobox', name='Live source' if browser_page == other else '直播源', exact=True)
        expect(picker).to_have_value('long')
        manage = browser_page.locator('.live-intro .text-action')
        if browser_page == other:
            assert_aligned(browser_page.locator('.live-intro h1'), manage, picker)
        else:
            assert_aligned(manage, picker)
        width = picker.bounding_box()['width']
        assert width <= 240, width
        assert browser_page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        picker.select_option('legacy')
        expect(picker.locator('option:checked')).to_have_text('legacy')
        expect(browser_page.get_by_role('button', name='Fixture News A', exact=True)).to_be_visible()
        assert abs(picker.bounding_box()['width'] - width) < 1
    if evidence:
        p.goto('/live?source=long')
        expect(source).to_have_value('long')
        p.screenshot(path=output/'live-source-mobile-320.png', animations='disabled')

    duplicates = [channel for channel in owner.json('/api/live/channels?source=long')['data'] if channel['name'] == 'Fixture Shared']
    first, active = duplicates
    assert first['favoriteKey'] != active['favoriteKey']
    p.goto('/live?source=long&channel=' + active['id'])
    favorite = p.get_by_role('button', name='收藏频道', exact=True)
    pinned = p.get_by_role('region', name='正在播放', exact=True)
    current_id = 'live-channel-' + active['id']
    expect(pinned.get_by_role('button', name='Fixture Shared A', exact=True)).to_have_attribute('id', current_id)
    expect(source).to_have_attribute('title', long_name)
    assert p.evaluate('document.documentElement.scrollWidth <= innerWidth')
    expect(favorite).to_have_attribute('aria-pressed', 'false')
    favorite.click()
    expect(favorite).to_have_attribute('aria-pressed', 'true')
    expect(pinned.get_by_role('button', name='收藏 Fixture Shared', exact=True)).to_have_attribute('aria-pressed', 'true')
    only.click()
    results = p.locator('.channel-viewport .channel-pick')
    expect(results).to_have_count(1)
    expect(results.first).to_have_attribute('id', current_id)
    expect(pinned).to_have_count(0)
    p.get_by_role('searchbox', name='搜索频道').fill('Not this channel')
    expect(results).to_have_count(0)
    expect(pinned.get_by_role('button', name='Fixture Shared A', exact=True)).to_have_attribute('id', current_id)
    p.reload()
    expect(favorite).to_have_attribute('aria-pressed', 'true')
    source.select_option('legacy')
    expect(favorite).to_have_count(0)
    p.go_back()
    expect(source).to_have_value('long')
    expect(favorite).to_have_attribute('aria-pressed', 'true')
    saved = owner.json(endpoints+app.owner)['favorites']
    assert active['favoriteKey'] in saved and first['favoriteKey'] not in saved
    favorite.click()
    expect(favorite).to_have_attribute('aria-pressed', 'false')
    print('PASS current channel and favorite outside first 60 results, duplicate station variants, separate current row during filtering, reload and source history', flush=True)

    channel = owner.json('/api/live/channels?source=fixture')['data'][0]
    other.goto('/live?source=fixture&channel=' + channel['id'])
    collapse = other.get_by_role('button', name='Collapse channel list', exact=True)
    rail = other.get_by_role('button', name='Expand channel list', exact=True)
    stage = other.locator('.live-player .cinema-stage')
    divider = other.locator('.live-channel-divider')
    directory_button = other.get_by_role('button', name='Channel list', exact=True)
    expect(collapse).to_be_visible()
    assert_player_handle(divider, collapse, other.viewport_size['height'])
    expect(collapse).to_have_attribute('aria-expanded', 'true')
    collapse.evaluate('element => { window.originalLiveToggle = element; }')
    assert_aligned(other.get_by_role('button', name='Back to channels', exact=True),
                   other.get_by_role('link', name='Manage sources'),
                   other.get_by_role('combobox', name='Live source', exact=True))
    docked_width = stage.bounding_box()['width']
    if evidence:
        other.screenshot(path=output/'live-player-docked.png', animations='disabled')
    collapse.press('Enter')
    expect(rail).to_be_focused()
    expect(rail).to_have_attribute('aria-expanded', 'false')
    assert_player_handle(divider, rail, other.viewport_size['height'])
    assert rail.evaluate('element => element === window.originalLiveToggle')
    expect(other.get_by_role('region', name='Channels', exact=True)).to_have_count(0)
    assert stage.bounding_box()['width'] > docked_width + 100
    if evidence:
        other.screenshot(path=output/'live-player-collapsed.png', animations='disabled')
    rail.press('Enter')
    expect(collapse).to_be_focused()
    expect(other.get_by_role('region', name='Channels', exact=True)).to_be_visible()
    assert_player_handle(divider, collapse, other.viewport_size['height'])
    assert abs(stage.bounding_box()['width'] - docked_width) < 1
    collapse.click()
    directory_button.press('Enter')
    modal = other.get_by_role('dialog', name='Channels', exact=True)
    expect(modal).to_be_visible()
    other.wait_for_function('''() => document.querySelector('.live-channel-dialog')
        ?.getAnimations().every(animation => animation.playState !== 'running')''')
    bounds = modal.bounding_box()
    assert bounds['x'] > 0 and abs(bounds['x'] + bounds['width'] - other.viewport_size['width']) < 1
    dock = modal.get_by_role('button', name='Dock channel list', exact=True)
    dismiss = modal.get_by_role('button', name='Close', exact=True)
    expect(dismiss).to_be_focused()
    assert_aligned(dock, dismiss)
    search = modal.get_by_role('searchbox', name='Search channels')
    group = modal.get_by_role('combobox', name='Group', exact=True)
    show_favorites = modal.get_by_role('button', name='Show favorites', exact=True)
    search.fill('Fixture')
    group.select_option('A')
    modal.get_by_role('button', name='Favorite Fixture News', exact=True).press('Space')
    show_favorites.press('Enter')
    expect(modal.get_by_text('1 channel', exact=True)).to_be_visible()
    search.press('Escape')
    expect(search).to_have_value('')
    expect(modal).to_be_visible()
    search.fill('Fixture')
    show_favorites.press('Escape')
    expect(modal).to_have_count(0)
    expect(directory_button).to_be_focused()
    directory_button.press('Enter')
    expect(search).to_have_value('Fixture')
    expect(group).to_have_value('A')
    expect(show_favorites).to_have_attribute('aria-pressed', 'true')
    expect(modal.get_by_role('button', name='Fixture News A', exact=True)).to_have_attribute('aria-pressed', 'true')
    if evidence:
        other.screenshot(path=output/'live-channel-overlay.png', animations='disabled')
    show_favorites.press('Enter')
    group.select_option('')
    modal.get_by_role('button', name='Fixture Music B', exact=True).press('Enter')
    expect(modal).to_have_count(0)
    expect(other.get_by_role('heading', name='Fixture Music', exact=True)).to_be_focused()
    directory_button.press('Enter')
    expect(modal.get_by_role('button', name='Fixture Music B', exact=True)).to_have_attribute('aria-pressed', 'true')
    dismiss.click()
    expect(modal).to_have_count(0)
    expect(directory_button).to_be_focused()
    directory_button.press('Enter')
    other.mouse.click(20, bounds['height'] / 2)
    expect(modal).to_have_count(0)
    expect(directory_button).to_be_focused()
    directory_button.press('Enter')
    dock.press('Enter')
    expect(modal).to_have_count(0)
    expect(collapse).to_be_focused()
    assert abs(stage.bounding_box()['width'] - docked_width) < 1

    fullscreen = other.get_by_role('button', name='Web fullscreen', exact=True)
    other.locator('.live-player .art-media').hover()
    fullscreen.click()
    fullscreen_dialog = other.get_by_role('dialog', name='Live playback', exact=True)
    expect(fullscreen_dialog).to_be_visible()
    other.wait_for_function('Boolean(document.querySelector(".live-panel-edge")?.closest("[inert]"))')
    screen = fullscreen_dialog.bounding_box()
    assert screen == {'x': 0, 'y': 0, **other.viewport_size}, screen
    video = fullscreen_dialog.locator('.art-media video')
    expect(video).to_have_js_property('controls', False)
    expect(fullscreen_dialog.get_by_role('slider', name='Playback position')).to_have_count(0)
    native = fullscreen_dialog.get_by_role('button', name='Fullscreen', exact=True)
    native.press('Enter')
    other.wait_for_function('document.fullscreenElement === document.querySelector(".live-player .cinema-stage")')
    native.press('Enter')
    other.wait_for_function('document.fullscreenElement === null')
    leave = fullscreen_dialog.get_by_role('button', name='Web fullscreen', exact=True)
    expect(leave).to_have_attribute('aria-pressed', 'true')
    expect(leave).to_be_visible()
    leave.press('Escape')
    expect(fullscreen_dialog).to_have_count(0)
    expect(fullscreen).to_be_focused()
    expect(collapse).to_be_visible()
    assert not collapse.evaluate('element => Boolean(element.closest("[inert]"))')
    print('PASS same divider handle when docked and collapsed, explicit floating list, retained filters, keyboard focus, and web/native fullscreen', flush=True)

    owner.open(endpoints+app.owner, method='PUT', status=204, data={'key': key, 'saved': True}).close()
    p.goto('/admin?section=live')
    tabs = p.get_by_role('tablist', name='直播源分区', exact=True)
    tabs.get_by_role('tab', name='添加配置').click()
    add_panel = p.get_by_role('tabpanel', name='添加配置', exact=True)
    address = add_panel.get_by_role('textbox', name='直播订阅地址（M3U 或 TXT，每行一个）')
    display_name = add_panel.get_by_role('textbox', name='显示名称（可选）', exact=True)
    address.fill(upstream.origin + '/local.m3u?source=named')
    display_name.fill('  客厅直播  ')
    add_panel.get_by_role('button', name='添加到草稿').click()
    address.fill(upstream.origin + '/local.m3u#duplicate\n' + upstream.origin + '/local.m3u?source=batch')
    expect(display_name).to_be_disabled()
    add_panel.get_by_role('button', name='添加到草稿').click()
    add_panel.get_by_role('button', name='保存配置').click()
    expect(add_panel.get_by_text('已保存', exact=True)).to_be_visible()
    stored = owner.json(CONFIG)['lives']
    assert len(stored) == 5
    named_key = next(key for key, value in stored.items() if value.get('name') == '客厅直播')
    assert stored[named_key]['url'] == upstream.origin + '/local.m3u?source=named'

    tabs.get_by_role('tab', name='列表', exact=True).click()
    p.get_by_text('管理站点直播源', exact=True).click()
    p.locator('.live-source-config-list summary').get_by_text('Fixture TV', exact=True).click()
    editor = p.locator('.live-source-config-list details[open]')
    editor.get_by_role('textbox', name='显示名称', exact=True).fill('观测台')
    editor.get_by_role('button', name='更新草稿').click()
    manage = p.get_by_role('tabpanel', name='列表', exact=True)
    manage.get_by_role('button', name='保存配置').click()
    expect(manage.get_by_text('已保存', exact=True)).to_be_visible()
    assert owner.json(CONFIG)['lives']['fixture']['name'] == '观测台'
    p.goto('/live?source=fixture&channel=' + channel['id'])
    expect(source.locator('option:checked')).to_have_text('观测台')
    expect(p.get_by_role('heading', name='Fixture News')).to_be_visible()
    expect(star).to_have_attribute('aria-pressed', 'true')
    p.reload()
    expect(source.locator('option:checked')).to_have_text('观测台')
    other.goto('/live?source=' + named_key)
    expect(other.get_by_role('combobox', name='Live source', exact=True).locator('option:checked')).to_have_text('客厅直播')
    print('PASS custom source names on add and edit, bulk URL deduplication, legacy source IDs, favorites and bounded 320px/1150px selectors', flush=True)

    subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', '-f', 'lavfi', '-i', 'testsrc2=s=160x90:r=12',
                    '-t', '12', '-c:v', 'libx264', '-threads', '2', '-pix_fmt', 'yuv420p',
                    '-movflags', '+faststart', str(upstream.media_dir/'film.mp4')], check=True, timeout=30)
    upstream.resume_channels = ['news', 'sport']
    upstream.resume_edition = 'original'
    cfg = owner.json(CONFIG)
    cfg['cache_time'] = 0
    cfg['lives']['resume'] = {'name': 'Fixture Sports IPTV', 'url': upstream.origin + '/resume.m3u'}
    owner.json(CONFIG, method='PUT', data=cfg)
    record_url = '/api/live/resume?expectedUser=' + app.owner
    sport = owner.json('/api/live/channels?source=resume')['data'][1]
    expected = {'resume': {'source': 'resume', 'channel': sport['favoriteKey']}}
    p.goto('/live?source=resume')
    p.get_by_role('button', name='Station Sport Live', exact=True).click()
    expect(p.get_by_role('heading', name='Station Sport', exact=True)).to_be_focused()
    assert owner.json(record_url) == {'resume': None}
    with p.expect_response(lambda r: '/api/live/resume?' in r.url and r.request.method == 'PUT' and r.status == 204):
        p.locator('video').evaluate('el => el.play()')
    assert owner.json(record_url) == expected
    assert reader.json('/api/live/resume?expectedUser=reader') == {'resume': None}
    reader.open(record_url, status=409).close()
    reader.open(record_url, method='PUT', status=409, data=expected['resume']).close()
    owner.open(record_url, method='PUT', status=400, data={'source': 'resume', 'channel': sport['url']}).close()
    assert owner.json(record_url) == expected

    app.stop()
    upstream.resume_channels = ['sport', 'news']
    upstream.resume_edition = 'rotated'
    app.start()
    reordered = owner.json('/api/live/channels?source=resume')['data'][0]
    assert reordered['id'] != sport['id'] and reordered['url'] != sport['url']
    assert reordered['favoriteKey'] == sport['favoriteKey']
    p.goto('/live?source=fixture')
    resume_mobile = p.get_by_role('button', name='继续观看 Station Sport Fixture Sports IPTV', exact=True)
    expect(resume_mobile).to_be_visible()
    assert p.evaluate('document.documentElement.scrollWidth <= innerWidth')
    device = page(owner, 'en-US', 1150)
    device.goto('/live?source=fixture')
    resume_desktop = device.get_by_role('button', name='Continue watching Station Sport Fixture Sports IPTV', exact=True)
    expect(resume_desktop).to_be_visible()
    if evidence:
        p.screenshot(path=output/'live-resume-mobile.png', animations='disabled')
        device.screenshot(path=output/'live-resume-desktop.png', animations='disabled')
    resume_desktop.press('Enter')
    expect(device.get_by_role('heading', name='Station Sport', exact=True)).to_be_focused()
    expect(device.get_by_role('combobox', name='Live source', exact=True)).to_have_value('resume')
    device.wait_for_function('!document.querySelector("video").paused && document.querySelector("video").currentTime > 0')
    assert device.locator('video').evaluate('el => el.currentSrc').endswith('?edition=rotated')
    device.get_by_role('button', name='Back to channels', exact=True).click()
    expect(resume_desktop).to_be_focused()

    plugins = '/api/plugins?expectedUser=' + app.owner
    owner.open(plugins, method='PUT', data={'id': 'iptv:resume', 'enabled': False}).close()
    p.reload()
    expect(p.get_by_role('button', name='Fixture News A', exact=True)).to_be_visible()
    expect(resume_mobile).to_have_count(0)
    owner.open(plugins, method='PUT', data={'id': 'iptv:resume', 'enabled': True}).close()
    p.reload()
    expect(resume_mobile).to_be_visible()
    upstream.resume_channels = ['news']
    p.goto('/live?source=resume')
    expect(p.get_by_role('button', name='Station News Live', exact=True)).to_be_visible()
    expect(resume_mobile).to_have_count(0)
    assert owner.json(record_url) == expected
    print('PASS live resume after media starts, account isolation, restart, reordered playlist and rotated URL, cross-device autoplay and hidden unavailable channel', flush=True)
