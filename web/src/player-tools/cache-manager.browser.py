"""Exercise the built-in cache manager against Vite, passing its origin."""

import os
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright


HTML = (Path(__file__).resolve().parents[3] / 'src/plugins/builtins/server-video-download/index.html').read_text(encoding='utf-8')


def exercise(browser, origin):
    context = browser.new_context(locale='en-US', service_workers='block', viewport={'width': 360, 'height': 780})
    page = context.new_page()
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    prefix = '/api/video-cache'
    ready = dict(id='a' * 32, title='Ready', source='Fast', episode=1, videoId='42', quality='highest',
                 bytes=1024, total=1024, accessed=1, status='ready', pinned=False, extension='mp4')
    partial = dict(ready, id='b' * 32, title='Partial', status='running', extension='hls',
                   total=None, parts=6, part=3, filterAds=True, canStream=True)
    jobs = [ready, partial]
    writes = []

    def route_api(route):
        request = route.request
        url = urlsplit(request.url)
        path = url.path
        if path.startswith(prefix):
            assert parse_qs(url.query)['expectedUser'] == ['alice']
            if request.method == 'GET':
                return route.fulfill(json=dict(jobs=jobs, quality='highest', used=2048, limit=4096, hits=3, misses=1))
            writes.append((request.method, path))
            if path == prefix + '/clear':
                jobs[:] = [job for job in jobs if job['pinned']]
                return route.fulfill(json={'removed': 1})
            if path == prefix + '/' + partial['id'] + '/pause':
                partial['status'] = 'paused'
                return route.fulfill(status=204)
            assert path == prefix + '/' + ready['id']
            if request.method == 'DELETE':
                jobs.remove(ready)
                return route.fulfill(status=204)
            assert request.method == 'PATCH' and request.post_data_json['expectedUser'] == 'alice'
            ready['pinned'] = request.post_data_json['pinned']
            return route.fulfill(json=ready)
        data = {
            '/api/session': {'username': 'alice', 'role': 'user'},
            '/api/license/site': {'status': 'ok'},
            '/api/server-config': {'SiteName': 'Lune'},
            '/api/user/view-preferences': {'catalogView': None, 'playerView': None},
            '/api/plugins': {'plugins': [{'id': 'server-video-download', 'kind': 'tool', 'enabled': True, 'page': HTML}]},
            '/api/player-tools/capabilities': {'download': True},
            '/api/downloads/providers': {'providers': []},
            '/api/downloads/tasks': {'tasks': []},
        }
        return route.fulfill(json=data.get(path, {}))

    context.route('**/api/**', route_api)
    page.goto(origin + '/downloads?tab=cache')
    frame = page.frame_locator('#video-cache iframe')
    cached = frame.locator('li').filter(has_text='Ready')
    active = frame.locator('li').filter(has_text='Partial')

    def button(title):
        return frame.get_by_role('button', name=title, exact=True)

    expect(cached.get_by_role('link', name='Play')).to_be_visible()
    expect(active.get_by_role('link')).to_have_count(0)
    expect(active).to_contain_text('3/6 · 50%')
    expect(active.get_by_role('button', name='Delete')).to_be_disabled()
    expect(frame.get_by_text('75% hit rate', exact=False)).to_be_visible()
    assert frame.locator('body').evaluate('() => document.documentElement.scrollWidth <= innerWidth')
    rejected = frame.locator('body').evaluate('''async () => {
      try { await lune.call('cache.remove', {id: '..'}); return false; } catch { return true; }
    }''')
    assert rejected and not writes
    button('Pin').click()
    expect(button('Unpin')).to_be_visible()
    button('Pause').click()
    expect(active).to_contain_text('Paused')
    button('Clear cache').click()
    button('Cancel').click()
    assert len(writes) == 2
    button('Clear cache').click()
    button('Clear all unpinned').click()
    expect(active).to_have_count(0)
    button('Unpin').click()
    expect(button('Pin')).to_be_visible()
    button('Delete').click()
    expect(frame.get_by_text('No cached episodes yet')).to_be_visible()
    expect(button('Clear cache')).to_be_disabled()
    assert [method for method, _ in writes] == ['PATCH', 'POST', 'POST', 'PATCH', 'DELETE']
    assert not errors, errors
    context.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROME_BIN'))
        exercise(browser, sys.argv[1].rstrip('/'))
        browser.close()
        print('PASS cache manager eligibility, progress, pause, pin, clear and delete')
