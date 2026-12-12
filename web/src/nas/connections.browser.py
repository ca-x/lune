"""Run with Playwright against Vite, passing its origin."""

import os
import sys
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


HTML = (Path(__file__).resolve().parents[3] / 'src/plugins/builtins/nas-library/index.html').read_text(encoding='utf-8')


def exercise(browser, origin):
    context = browser.new_context(locale='en-US', service_workers='block', viewport={'width': 360, 'height': 780})
    page = context.new_page()
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    identifier = 'a' * 32
    prefix = '/api/nas/admin/sources'
    saved = prefix + '/' + identifier
    sources, writes = [], []
    role = 'owner'

    def route_api(route):
        request = route.request
        path = urlsplit(request.url).path
        method = request.method
        if path.startswith(prefix):
            assert role == 'owner'
            if method == 'GET':
                if path == prefix:
                    return route.fulfill(json={'sources': sources})
                assert path == saved + '/scan'
                return route.fulfill(json={'state': 'success', 'added': 4, 'updated': 2, 'removed': 0, 'unchanged': 1,
                                           'lastError': 'private-path'})
            writes.append((path, method, request.post_data_json))
            if path.endswith(('/scan', '/test')):
                return route.fulfill(json={'ok': True})
            if method == 'DELETE':
                sources.clear()
                return route.fulfill(status=204)
            body = request.post_data_json
            sources[:] = [dict(body, id=identifier, hasPassword=not body['clearPassword'], password='private-secret')]
            return route.fulfill(json=sources[0])
        data = {
            '/api/session': {'username': 'alice', 'role': role},
            '/api/license/site': {'status': 'ok'},
            '/api/server-config': {'SiteName': 'Lune'},
            '/api/user/view-preferences': {'catalogView': None, 'playerView': None},
            '/api/plugins': {'plugins': [{'id': 'nas-library', 'kind': 'playback', 'enabled': True, 'page': HTML}]},
            '/api/nas/sources': {'sources': []},
        }
        return route.fulfill(json=data.get(path, {}))

    context.route('**/api/**', route_api)
    page.goto(origin + '/nas?section=connections')
    frame = page.frame_locator('iframe')
    dialog = frame.get_by_role('dialog')

    def button(title):
        return frame.get_by_role('button', name=title, exact=True)

    button('Add storage').click()
    frame.locator('body').evaluate('() => window.addEventListener("lune:state", event => window.lastState = event.detail)')
    address = dialog.get_by_label('SMB share URL')
    address.fill('smb://nas/IPC$')
    button('Test connection').click()
    expect(address).to_have_attribute('aria-invalid', 'true')
    address.fill('smb://nas/Films/City%20Lights')
    dialog.get_by_label('SMB username').fill('alice')
    expect(dialog.get_by_label('Scan subfolder')).to_have_value('City Lights')
    dialog.get_by_label('Password', exact=True).fill('fixture')
    button('Test connection').click()
    expect(dialog.get_by_role('status')).to_contain_text('readable')
    assert dialog.evaluate('element => element.scrollWidth <= element.clientWidth')
    button('Save and scan').click()
    expect(frame.get_by_text('4 added', exact=False)).to_be_visible()
    assert [entry[0] for entry in writes] == [prefix + '/test', prefix, saved + '/scan']
    assert writes[0][2] == writes[1][2] == {'kind': 'smb', 'name': 'City Lights', 'address': 'smb://nas/Films/City%20Lights',
                                         'username': 'alice', 'password': 'fixture', 'clearPassword': False}
    assert 'private-' not in frame.locator('body').evaluate('() => JSON.stringify(window.lastState)')
    button('Test connection').click()
    expect(frame.get_by_text('Connection successful.', exact=True)).to_be_visible()
    button('Edit').click()
    expect(dialog.get_by_label('Password', exact=True)).to_have_value('')
    expect(dialog.get_by_text('Leave blank', exact=False)).to_be_visible()
    address.fill('smb://other/Films')
    button('Save connection').click()
    expect(dialog.get_by_role('alert')).to_contain_text('Connection details changed')
    dialog.get_by_label('Clear saved password').check()
    button('Save connection').click()
    expect(dialog).not_to_be_visible()
    assert writes[-1][:2] == (saved, 'PUT') and writes[-1][2]['clearPassword'] and 'password' not in writes[-1][2]
    button('Edit').click()
    dialog.get_by_text('WebDAV', exact=True).click()
    dialog.get_by_label('WebDAV directory URL').fill('https://nas.example/Films')
    dialog.get_by_role('button', name='Test connection').click()
    expect(dialog.get_by_role('status')).to_contain_text('readable')
    assert writes[-1][2]['id'] == identifier and writes[-1][2]['kind'] == 'webdav'
    dialog.get_by_text('Mount', exact=True).click()
    dialog.get_by_label('Relative directory').fill('../test')
    dialog.get_by_role('button', name='Test connection').click()
    expect(dialog.get_by_role('alert')).to_contain_text('relative')
    button('Cancel').click()
    button('Remove').click()
    button('Remove connection').click()
    expect(frame.get_by_text('No storage connections yet')).to_be_visible()
    assert writes[-1][:2] == (saved, 'DELETE')
    role = 'user'
    page.reload()
    expect(page.get_by_role('heading', name='Local library')).to_be_visible()
    expect(page.locator('iframe')).to_have_count(0)
    assert not errors, errors
    context.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROME_BIN'))
        exercise(browser, sys.argv[1].rstrip('/'))
        browser.close()
        print('PASS NAS connection page, draft tests, scans, credential isolation, removal and owner permissions')
