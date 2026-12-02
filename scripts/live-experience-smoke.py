#!/usr/bin/env python3
"""Local Chromium, disposable accounts, loopback IPTV and XMLTV."""
import os
import secrets
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright
from smoke import Client, CONFIG, FixtureHandler, arguments, setup

start = datetime(2026, 12, 2, 10, tzinfo=timezone.utc)
now = start + timedelta(minutes=30)

def stamp(minutes):
    return (start + timedelta(minutes=minutes)).strftime('%Y%m%d%H%M%S +0000')

class Upstream(FixtureHandler):
    def do_GET(self):
        path = urlsplit(self.path).path
        if path == '/local.m3u':
            return self.reply(b'#EXTM3U url-tvg="guide.xml"\n#EXTINF:-1 tvg-id="news-id" group-title="A",Fixture News\n/news.m3u8\n#EXTINF:-1 group-title="B",Fixture Music\n/music.m3u8\n', 'application/x-mpegurl')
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
    cfg['lives'] = {'fixture':{'name':'Fixture TV', 'url':upstream.origin+'/local.m3u'}}
    owner.json(CONFIG, method='PUT', data=cfg)
    secret = secrets.token_hex(12)
    owner.json('/api/admin/user', method='POST',data={'action':'add','targetUsername':'reader','targetPassword':secret})
    reader = Client(owner.origin)
    reader.open('/api/login',method='POST',data={'username':'reader','password':secret}).close()
    browser = pw.chromium.launch(executable_path=args.chromium)
    def page(client,locale,width):
        ctx = browser.new_context(base_url=client.origin, locale=locale, timezone_id='UTC',viewport={'width':width,'height':900},service_workers='block')
        ctx.add_cookies([{'name':c.name,'value':c.value,'url':client.origin} for c in client.cookies])
        ctx.route('**/*', lambda r: r.continue_() if r.request.url.startswith(owner.origin+'/') else r.abort())
        p = ctx.new_page()
        p.clock.install(time=now)
        p.goto('/live')
        return p
    p = page(owner,'zh-CN',320)
    other = page(reader,'en-US',1150)
    news = p.get_by_role('button',name='Fixture News A',exact=True)
    music = p.get_by_role('button',name='Fixture Music B',exact=True)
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
    only = p.get_by_role('button',name='收藏',exact=True)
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
