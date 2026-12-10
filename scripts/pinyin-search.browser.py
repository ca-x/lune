"""Exercise pinyin suggestions and full search with a real CMS transport.

uv run --with playwright python scripts/pinyin-search.browser.py BINARY --chromium CHROME
"""
import json
import sys
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
from smoke import CONFIG, FixtureHandler, arguments, setup


class Catalog(FixtureHandler):
    def do_GET(self):
        url = urlsplit(self.path)
        if url.path != '/cms/pinyin':
            return super().do_GET()
        args = parse_qs(url.query)
        rows = [
            self.movie(81, '七月返归'),
            self.movie(82, '七月返归', type_id=7),
            self.movie(83, '重庆森林'),
            self.movie(84, 'NCIS'),
        ]
        if args.get('ids'):
            movies = [movie for movie in rows if str(movie['vod_id']) in args['ids']]
        elif args.get('wd'):
            movies = [movie for movie in rows if movie['vod_name'] in args['wd']]
        elif args.get('pg') == ['2']:
            movies = rows[:2]
        else:
            movies = []
        self.reply(json.dumps({
            'list': movies,
            'pagecount': 2,
            'class': [{'type_id': 7, 'type_name': '伦理片'}],
        }).encode(), 'application/json')

    def movie(self, id_, title, type_id=1):
        return {
            'vod_id': id_, 'vod_name': title, 'vod_year': '2023', 'type_id': type_id,
            'vod_play_url': self.server.origin + '/media/film.mp4',
        }


def search(app, chromium):
    def ids(path, term, field):
        data = app.client.json(path + '?' + urlencode({'q': term}))
        return [row['id'] for row in data[field]]

    app.client.json('/api/favorites', method='POST', data={
        'key': '+'.join(('watermelon', '83')),
        'favorite': {'title': '重庆森林', 'source_name': '西瓜资源'},
    })
    assert ids('/api/search/quick', 'cqsl', 'items') == ['83']
    assert ids('/api/search', 'CQSL', 'results') == ['83']
    assert ids('/api/search', 'NCIS', 'results') == ['84']
    assert ids('/api/search/quick', 'qyfg', 'items') == []
    app.client.json('/api/source-browser/list?source=watermelon&page=2')
    assert ids('/api/search/quick', 'qyfg', 'items') == ['81']
    assert ids('/api/search/quick', 'Ｑ－Ｙ ＦＧ', 'items') == ['81']
    assert ids('/api/search', 'qyfg', 'results') == ['81']
    with app.client.open('/api/search/ws?q=qyfg') as response:
        messages = [json.loads(line[6:]) for line in response if line.startswith(b'data: ')]
    assert [row['id'] for event in messages for row in event.get('results', [])] == ['81']

    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=chromium)
        ctx = browser.new_context(locale='zh-CN', service_workers='block')
        ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': app.client.origin}
                         for c in app.client.cookies])
        page = ctx.new_page()
        page.goto(app.client.origin + '/search')
        expect(page.get_by_role('button', name='快捷搜索', exact=True)).to_be_visible()
        page.keyboard.press('Control+k')
        dialog = page.locator('.quick-search-dialog')
        field = dialog.get_by_role('combobox')
        field.fill('qyfg')
        expect(dialog.get_by_role('option').filter(has_text='七月返归')).to_have_count(1)
        field.press('Enter')
        expect(page).to_have_url(app.client.origin + '/search?q=qyfg')
        expect(page.get_by_text('七月返归', exact=True)).to_be_visible()
        browser.close()


if __name__ == '__main__':
    opts = arguments(__doc__, browser=True)
    with setup(opts.binary.resolve()) as (app, upstream):
        upstream.RequestHandlerClass = Catalog
        app.login().close()
        cfg = upstream.config()
        cfg['cache_time'] = 600
        cfg['api_site'] = {'watermelon': {'name': '西瓜资源', 'api': upstream.origin + '/cms/pinyin'}}
        app.client.json(CONFIG, method='PUT', data=cfg)
        search(app, opts.chromium)
    print('PASS pinyin suggestions, saved titles, cached browse pages, literal English, and full search')
