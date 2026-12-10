#!/usr/bin/env python3
"""Verify NAS folder navigation and mediascrape across site and personal data routes."""
import json
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from smoke import CONFIG, Client, FixtureHandler, arguments, setup

NAS = '/api/nas'
SOURCES = NAS + '/admin/sources'
POSTER = 'https://img1.doubanio.com/view/photo/example.jpg'
SUGGESTIONS = [
    {'id': '921', 'title': 'Moon', 'year': '2020', 'type': 'movie'},
    {'id': '920', 'title': '月球', 'sub_title': 'Moon', 'year': '2009', 'type': 'movie', 'img': POSTER},
]
MOBILE_SEARCH = {'subjects': {'items': [
    {'layout': 'subject', 'target_type': 'movie', 'target': {
        'id': '922', 'title': '另一部电影', 'year': '2016', 'cover_url': POSTER,
    }},
]}}


class MetadataMirror(FixtureHandler):
    def do_GET(self):
        request = urlsplit(self.path)
        if request.path != '/metadata':
            return super().do_GET()
        target = urlsplit(parse_qs(request.query)['url'][0])
        assert not self.headers.get('Authorization') and not self.headers.get('Cookie')
        assert target.scheme == 'https'
        params = parse_qs(target.query)
        if target.netloc == 'movie.douban.com' and target.path == '/j/subject_suggest':
            result = SUGGESTIONS if params == {'q': ['Moon']} else []
        else:
            assert (target.netloc, target.path) == ('m.douban.com', '/rexxar/api/v2/search')
            assert params['q'] == ['另一部电影']
            result = MOBILE_SEARCH
        self.reply(json.dumps(result).encode(), 'application/json')


def run(binary: Path):
    with setup(binary) as (app, upstream):
        upstream.RequestHandlerClass = MetadataMirror
        mount = app.cwd.parent / 'nas-mount'
        movie = mount / 'Moon (2009)'
        movie.mkdir(parents=True)
        (movie / 'Moon.2009.1080p.mp4').touch()
        cover = b'\xff\xd8\xff\xe0JPEG fixture'
        (movie / 'cover.jpg').write_bytes(cover)
        (mount / 'trailer.mp4').touch()
        nested = mount / 'Collection _%' / '另一部电影 (2016)' / 'BDMV'
        nested.mkdir(parents=True)
        (nested / 'CD1.mkv').touch()
        app.stop()
        app.env['LUNE_NAS_ROOT'] = str(mount)
        app.start()
        app.login().close()
        owner = app.client
        for plugin in ('nas-library', 'douban-catalog', 'douban-data'):
            owner.json('/api/plugins', method='PUT', data={'id': plugin, 'enabled': True})
        config = owner.json(CONFIG)
        config.setdefault('DoubanConfig', {}).update(enabled=True, cookies='fixture_key=fixture_value')
        config.setdefault('SiteConfig', {}).update(DoubanProxyType='custom', DoubanProxy=upstream.origin + '/metadata?url=')
        owner.json(CONFIG, method='PUT', data=config)
        source = owner.json(SOURCES, method='POST', data={'name': 'Metadata fixture', 'kind': 'mount', 'address': '.'})
        assert owner.json(f"{SOURCES}/{source['id']}/scan", method='POST')['added'] == 8
        params = {'source': source['id']}
        folders = owner.json(NAS + '/items?' + urlencode({**params, 'folders': 'true'}))['items']
        folder, = (item for item in folders if item['name'] == 'Moon (2009)')
        collection, = (item for item in folders if item['name'] == 'Collection _%')
        path = f"{NAS}/items/{folder['id']}/path?" + urlencode(params)
        assert owner.json(path)['trail'] == [{'id': folder['id'], 'name': folder['name']}]
        Client(owner.origin).open(path, status=401).close()
        video, = owner.json(NAS + '/items?' + urlencode({**params, 'parent': folder['id']}))['items']
        assert video['displayTitle'] == 'Moon'
        with owner.open(video['poster']) as poster:
            assert poster.headers['Content-Type'] == 'image/jpeg' and poster.read() == cover
        Client(owner.origin).open(video['poster'], status=401).close()
        for entry in (folder, video):
            meta = f"{NAS}/items/{entry['id']}/metadata"
            preview = {**params, 'preview': 'true'}
            result = owner.json(meta + '?' + urlencode(preview))
            assert result['matchId'] == '920' and result['candidates'][1]['image'] == POSTER
            custom = {**preview, 'route': 'custom'}
            lookup = owner.json(meta + '?' + urlencode(custom))
            assert lookup['browserTarget'] == 'https://movie.douban.com/j/subject_suggest?q=Moon'
            result = owner.json(meta + '/match?' + urlencode(custom), method='POST', data=SUGGESTIONS)
            assert result['matchId'] == '920'
            owner.open(meta + '/match?' + urlencode(preview), method='POST', data=SUGGESTIONS, status=403).close()
            owner.open(meta + '/match?' + urlencode(custom), method='POST', data=[{}], status=400).close()
        owner.open(f"{NAS}/items/{folder['id']}/metadata?" + urlencode(preview),
                   method='POST', data={'doubanId': '920'}, status=400).close()
        video_path = f"{NAS}/items/{video['id']}/metadata?" + urlencode(params)
        owner.json(video_path, method='POST', data={'doubanId': None})
        assert owner.json(video_path)['matchId'] is None
        owner.json(video_path, method='POST', data={'doubanId': '921'})
        assert owner.json(video_path)['matchId'] == '921'
        for scope in ({}, {'parent': collection['id']}):
            films = owner.json(NAS + '/items?' + urlencode({**params, **scope, 'kind': 'movie', 'grouped': 'true'}))
            nested_film, = (item for item in films['items'] if item['name'] == 'CD1.mkv')
            assert nested_film['displayTitle'] == '另一部电影'
            assert nested_film['year'] == 2016 and 2010 in films['decades']
        meta = f"{NAS}/items/{nested_film['id']}/metadata"
        lookup = owner.json(meta + '?' + urlencode(params))
        assert lookup['matchId'] == '922' and lookup['candidates'][0]['image'] == POSTER
        assert lookup['search']['year'] == '2016'
        custom = {**params, 'route': 'custom'}
        lookup = owner.json(meta + '?' + urlencode(custom))
        assert urlsplit(lookup['browserFallback']).path == '/rexxar/api/v2/search'
        response = owner.json(meta + '/match?' + urlencode(custom), method='POST', data=MOBILE_SEARCH)
        assert response['matchId'] == '922'
        print('PASS NAS folder browsing, folder ancestry, configured mirror, personal suggestions, and manual override')


if __name__ == '__main__':
    run(arguments(__doc__).binary)
