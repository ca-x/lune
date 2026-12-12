"""Run with Playwright against Vite or a built LUNE web client, passing its origin."""

import os
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright


HTML = (Path(__file__).resolve().parents[2] / 'src/plugins/builtins/dropbox/index.html').read_text(encoding='utf-8')


def exercise(browser, origin, kind):
    context = browser.new_context(locale='en-US', service_workers='block', viewport={'width': 360, 'height': 780})
    page = context.new_page()
    page.set_default_timeout(6000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    account_id = 'a' * 32
    prefix = f'/api/file-library/{kind}'
    accounts = []
    writes = []
    authorize = 'https://www.dropbox.com/oauth2/authorize?client_id=test'
    dropbox = kind == 'dropbox'

    def route_api(route):
        request = route.request
        url = urlsplit(request.url)
        path = url.path
        method = request.method
        body = request.post_data_json
        if path.startswith(prefix):
            assert parse_qs(url.query)['expectedUser'] == ['alice']
        if path == prefix + '/authorize':
            assert dropbox and method == 'POST'
            assert body['name'] == 'Library'
            assert body.get('instance') == (account_id if accounts else None)
            return route.fulfill(json={'attempt': 'host-only', 'url': authorize if body['appKey'] == 'test' else 'https://example.org/'})
        if path == prefix + '/instances' and method == 'GET':
            return route.fulfill(json={'instances': accounts})
        if path.startswith(prefix + '/instances'):
            assert path == prefix + '/instances' + ('/' + account_id if accounts else '')
            if method == 'DELETE':
                accounts.clear()
                writes.append(method)
                return route.fulfill(status=204)
            assert method == ('PUT' if accounts else 'POST')
            if dropbox:
                assert body == {'attempt': 'host-only', 'code': 'one-time'}
            else:
                if body['clientSecret'] == 'rejected':
                    return route.fulfill(status=422, json={'error': 'Credentials rejected'})
                assert body == {'name': 'Library', 'clientId': 'test', 'clientSecret': 'fixture-only'}
            writes.append(method)
            accounts[:] = [{'id': account_id, 'name': body.get('name', 'Library'), 'clientSecret': 'stored-secret'}]
            return route.fulfill(json=accounts[0])
        data = {
            '/api/session': {'username': 'alice', 'role': 'user'},
            '/api/license/site': {'status': 'ok'},
            '/api/server-config': {'SiteName': 'Lune'},
            '/api/user/view-preferences': {'catalogView': None, 'playerView': None},
            '/api/plugins': {'plugins': [{'id': kind, 'kind': 'playback', 'enabled': True, 'page': HTML}]},
            prefix + '/list': {'items': [], 'next': False},
        }
        return route.fulfill(json=data.get(path, {}))

    context.route('**/api/**', route_api)
    context.route('https://www.dropbox.com/**', lambda route: route.fulfill(body='Dropbox fixture'))
    page.goto(origin + '/' + kind)
    frame = page.frame_locator('iframe')

    def button(title):
        return frame.get_by_role('button', name=title, exact=True)

    button('Add account').click()
    frame.locator('body').evaluate('() => window.addEventListener("lune:state", event => window.lastState = event.detail)')
    for editing in (False, True):
        if editing:
            button('Reauthorize Library' if dropbox else 'Update credentials for Library').click()
            expect(frame.get_by_label('Display name')).to_have_value('Library')
        else:
            frame.get_by_label('Display name').fill('Library')
        submit = button('Verify and update' if editing else 'Verify and add')
        if dropbox:
            if not editing:
                frame.get_by_label('App key').fill('invalid')
                button('Create authorization link').click()
                expect(frame.get_by_role('alert')).to_contain_text('Invalid Dropbox authorization URL')
            frame.get_by_label('App key').fill('test')
            button('Create authorization link').click()
            with page.expect_popup() as popup:
                frame.get_by_role('link', name='Authorize with Dropbox (new tab)').click()
            expect(popup.value).to_have_url(authorize)
            popup.value.close()
            frame.get_by_label('Authorization code').fill('one-time')
        else:
            secret = frame.get_by_label('Client Secret', exact=True)
            expect(secret).to_have_value('')
            frame.get_by_label('Client ID').fill('test')
            if not editing:
                secret.fill('rejected')
                submit.click()
                expect(frame.get_by_role('alert')).to_contain_text('The drive rejected the connection.')
                expect(secret).to_have_value('')
            secret.fill('fixture-only')
        submit.click()
        expect(frame.get_by_role('form')).to_have_count(0)
        expect(button('Library')).to_have_attribute('aria-current', 'true')
        state = frame.locator('body').evaluate('() => window.lastState')
        assert state['instances'] == [{'id': account_id, 'name': 'Library'}]
        assert frame.locator('body').evaluate('body => body.scrollWidth <= innerWidth + 1')
    button('Remove Library').click()
    button('Remove account').click()
    expect(frame.get_by_text('Add an account to browse its videos.')).to_be_visible()
    assert writes == ['POST', 'PUT', 'DELETE']
    assert not errors, errors
    context.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROME_BIN'))
        for provider in ('dropbox', 'pan123'):
            exercise(browser, sys.argv[1].rstrip('/'), provider)
            print('PASS', provider, 'account creation, reauthorization, credential isolation and removal')
        browser.close()
