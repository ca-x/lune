"""Check the sandboxed magnet UI without contacting external trackers or peers."""
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
from smoke import arguments, setup

MAGNET = 'magnet:?xt=urn:btih:' + 'abcde12345' * 4
JOBS = '/api/magnet/jobs'


def exercise(browser, app):
    app.login().close()
    owner = app.client
    context = browser.new_context(base_url=owner.origin, locale='en-US', service_workers='block',
                                  viewport={'width': 320, 'height': 820})
    context.add_cookies([{'name': cookie.name, 'value': cookie.value, 'url': owner.origin} for cookie in owner.cookies])
    page = context.new_page()
    created, deleted, errors = [], [], []
    page.on('pageerror', lambda error: errors.append(str(error)))

    def jobs(route):
        request = route.request
        url = urlsplit(request.url)
        assert parse_qs(url.query)['expectedUser'] == [app.owner]
        if request.method == 'POST':
            created.append(request.post_data_json['magnet'])
        if request.method == 'DELETE':
            deleted.append(url.path)
            return route.fulfill(json={'ok': True})
        if url.path.endswith('/stream'):
            return route.fulfill(status=404)
        route.fulfill(json={'id': 'local', 'name': 'A' * 100, 'status': 'ready', 'peers': 2,
                            'downloadedBytes': 2048, 'totalBytes': 8192, 'error': None,
                            'files': [{'name': 'clip.mp4', 'size': 8192, 'index': 0,
                                       'streamUrl': JOBS + '/local/files/0/stream'},
                                      {'name': 'invalid.mp4', 'size': 8192, 'index': 1,
                                       'streamUrl': 'https://invalid.example/video'}]})

    page.route('**/api/magnet/jobs**', jobs)
    page.route('https://cf.trackerslist.com/best.txt', lambda route: route.abort())
    page.route('https://tracker.example/list', lambda route: route.fulfill(
        headers={'Access-Control-Allow-Origin': '*'}, body='udp://one.example:80\nudp://one.example:80\nhttps://ignored.example'))
    page.goto('/magnet')
    frame = page.locator('iframe[title="Magnet player"]')
    expect(page.get_by_role('heading', name='Magnet player is off')).to_be_visible()
    expect(frame).to_have_count(0)
    owner.json('/api/plugins', method='PUT', data={'id': 'magnet-player', 'enabled': True})
    page.reload()
    expect(frame).to_have_attribute('sandbox', 'allow-scripts allow-forms')
    plugin = frame.content_frame
    magnet = plugin.get_by_label('Magnet link', exact=True)
    trackers = plugin.get_by_label('Additional tracker list', exact=True)
    start = plugin.get_by_role('button', name='Load files')
    magnet.fill('invalid')
    start.click()
    expect(magnet).to_be_focused()
    assert 'btih' in magnet.evaluate('field => field.validationMessage')
    magnet.fill(MAGNET)
    trackers.fill('http://tracker.example/list')
    start.click()
    expect(plugin.get_by_role('alert')).to_contain_text('HTTPS')
    assert created == []
    trackers.fill('https://tracker.example/list')
    start.click()
    choice = plugin.get_by_label('Choose a video file')
    expect(choice).to_be_visible()
    assert parse_qs(urlsplit(created[0]).query)['tr'] == ['udp://one.example:80']
    assert magnet.evaluate('field => field.ownerDocument.documentElement.scrollWidth <= innerWidth')
    expect(magnet).to_have_js_property('readOnly', True)
    choice.select_option('1')
    expect(page.get_by_text('Invalid stream address.')).to_be_visible()
    expect(page.locator('video')).to_have_count(0)
    choice.select_option('0')
    expect(page.locator('video')).to_have_attribute('src', f'{JOBS}/local/files/0/stream?expectedUser={app.owner}')
    plugin.get_by_role('button', name='Stop session').click()
    expect(plugin.get_by_text('Session stopped.')).to_be_visible()
    expect(page.locator('video')).to_have_count(0)
    trackers.fill('https://cf.trackerslist.com/best.txt')
    start.click()
    expect(plugin.get_by_text('Could not read the tracker list.', exact=False)).to_be_visible()
    expect(choice).to_have_value('')
    assert len(created) == 2 and created[-1] == MAGNET
    settings = context.new_page()
    settings.goto('/plugins')
    settings.get_by_role('switch', name='Magnet player', exact=True).press('Space')
    expect(frame).to_have_count(0)
    expect(page.get_by_role('heading', name='Magnet player is off')).to_be_visible()
    assert deleted == [JOBS + '/local'] * 2 and not errors, (deleted, errors)
    context.close()
    print('PASS magnet validation, tracker merge/fallback, 320px, session-scoped playback, stop and cross-tab disable')


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    with setup(args.binary) as (app, _), sync_playwright() as playwright:
        with playwright.chromium.launch(executable_path=args.chromium) as browser:
            exercise(browser, app)
