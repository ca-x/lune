"""Exercise the embedded downloads UI and its account boundaries with a local qBittorrent fixture.

python web/src/downloads.browser.py target/debug/lune --adapter plugins/qbittorrent/target/debug/lune-qbittorrent --chromium /path/to/chromium
"""
import argparse
import json
import re
import secrets
import shutil
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote_plus, urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
from smoke import CONFIG, Client, setup

MAGNET = 'magnet:?xt=urn:btih:' + 'abcde12345' * 4


class Downloader(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body, *, login=False, mime='text/plain; charset=utf-8'):
        self.send_response(200)
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(body)))
        if login:
            self.send_header('Set-Cookie', 'SID=local-test; HttpOnly; Path=/')
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass  # The timeout fixture intentionally outlives the client request.

    def do_GET(self):
        if 'SID=local-test' not in self.headers.get('Cookie', ''):
            self.send_error(403)
            return
        target = urlsplit(self.path)
        if self.server.qbt_browse and target.path == '/private/api/v2/app/defaultSavePath':
            self.reply(b'/var/fixture')
        elif self.server.qbt_browse and target.path == '/private/api/v2/app/getDirectoryContent':
            options = parse_qs(target.query)
            assert options['mode'] == ['dirs'] and options['withMetadata'] == ['true']
            path = options['dirPath'][0]
            assert path in ('/var/fixture', '/var/fixture/Films')
            directories = [{'name': 'Films', 'type': 'dir'}] if path == '/var/fixture' else []
            self.reply(json.dumps(directories).encode(), mime='application/json')
        elif self.path.endswith('/webapiVersion'):
            self.reply(b'2.11.4')
        elif self.path.endswith('/version'):
            self.reply(b'v5.0.0')
        else:
            self.send_error(404)

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get('Content-Length', 0))).decode()
        if self.path.startswith('/openlist/api/fs/'):
            if self.headers.get('Authorization') != self.server.secret:
                self.send_error(403)
                return
            payload = json.loads(data)
            if self.path.endswith('/list') and payload['path'] in ('/Offline', '/Offline/Series'):
                rows = [{'name': 'Series', 'is_dir': True}, {'name': 'log.txt', 'is_dir': False}] if payload['path'] == '/Offline' else []
                self.reply(json.dumps({'code': 200, 'data': {'content': rows, 'total': len(rows)}}).encode())
            elif self.path.endswith('/get') and payload['path'] == '/Offline/Series':
                self.reply(b'{"code":200,"data":{"is_dir":true}}')
            elif self.path.endswith('/add_offline_download') and payload['path'] == '/Offline/Series':
                self.server.openlist_tasks.append(payload)
                self.reply(b'{"code":200}')
            else:
                self.send_error(404)
        elif self.path.endswith('/api/v2/auth/login'):
            fields = parse_qs(data)
            if self.path.startswith('/timeout/'):
                time.sleep(6)
            if self.path.startswith('/offline/'):
                self.send_error(502)
            elif fields.get('password') != [self.server.secret]:
                self.reply(b'Fails.')
            else:
                self.reply(b'Ok.', login=True)
        elif self.path.endswith('/api/v2/torrents/add') and MAGNET in unquote_plus(data) and 'SID=local-test' in self.headers.get('Cookie', ''):
            self.server.tasks.append(self.path.split('/')[1])
            if self.server.qbt_browse:
                self.server.qbt_destinations.append(parse_qs(data))
            self.reply(b'Ok.')
        else:
            self.send_error(400)


def session_context(browser, client, width, zh=False):
    ctx = browser.new_context(locale='zh-CN' if zh else 'en-US', viewport={'width': width, 'height': 800},
                              service_workers='block', reduced_motion='reduce')
    ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': client.origin} for c in client.cookies])
    ctx.add_init_script("if (window === top) localStorage.setItem('lune.language', '%s')" % ('zh' if zh else 'en'))
    return ctx


def review(page, zh=False):
    page.get_by_role('button', name='新建任务' if zh else 'New task', exact=True).press('Enter')
    dialog = page.get_by_role('dialog')
    dialog.get_by_label('磁力链接' if zh else 'Magnet link').fill(MAGNET)
    dialog.get_by_role('button', name='下一步' if zh else 'Continue').press('Enter')
    return dialog


def enable(client, user):
    client.json('/api/plugins?expectedUser=' + user, method='PUT', data={'id': 'qbittorrent', 'enabled': True})


def check_layout(page):
    assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    for dialog in page.locator('dialog[open]').all():
        assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth && d.getBoundingClientRect().right <= innerWidth')


def check_account_switch(browser, app, member, secret, route, post, zh, evidence, *, idle=False):
    ctx = session_context(browser, app.client, 320, zh)
    old, other = ctx.new_page(), ctx.new_page()
    old.set_default_timeout(10000)
    origin = app.client.origin
    direct = route == '/downloads'
    refocus = not post and (direct or idle)
    submissions = []
    old.on('request', lambda req: submissions.append(req.post_data_json) if req.method == 'POST' and urlsplit(req.url).path == '/api/downloads/tasks' else None)
    try:
        other.goto(origin + '/healthz')
        old.goto(origin + route)
        if direct:
            review(old, zh)
        else:
            search = old.get_by_role('search')
            search.get_by_role('searchbox').fill('Local fixture')
            if post:
                result = {'kind': 'magnet', 'partial': False, 'results': [{'id': 'local', 'provider': 'fixture',
                          'title': 'Account-scoped result', 'variants': [{'magnet': MAGNET}]}]}
                def resource_fixture(request):
                    params = parse_qs(urlsplit(request.request.url).query)
                    assert params['kind'] == ['magnet'] and 'quality' not in params
                    request.fulfill(json=result)
                old.route('**/api/resource-search?*', resource_fixture)
                search.get_by_role('button').click()
                old.get_by_role('button', name='选择下载实例' if zh else 'Choose download instance').click()
        if post:
            chooser = old.get_by_role('dialog')
            chooser.get_by_role('combobox').select_option(label='Home archive · qBittorrent')
        response = other.evaluate('''async credentials => (await fetch('/api/login', {
            method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(credentials)
        })).status''', {'username': member, 'password': secret})
        assert response == 200
        endpoints = {'/api/downloads/tasks'} if post else (
            {'/api/downloads/providers', '/api/qbittorrent/instances', '/api/plugins'} if refocus else {'/api/resource-search'})
        with old.expect_response(lambda res: urlsplit(res.url).path in endpoints and res.status == 409):
            if post:
                chooser.get_by_role('button', name='提交任务' if zh else 'Submit task').press('Enter')
            elif refocus:
                # Both provider discovery and the shared plugin catalog are stale on focus.
                old.evaluate("""() => { const now = Date.now.bind(Date); Date.now = () => now() + 61000;
                    document.dispatchEvent(new Event('visibilitychange', {bubbles: true})); }""")
            else:
                search.get_by_role('button').click()
        alert = old.get_by_role('alert').filter(has=old.get_by_role('button', name='立即刷新' if zh else 'Reload now'))
        expect(alert).to_be_visible()
        assert ('登录账号已变更' if zh else 'The signed-in account has changed') in alert.inner_text()
        assert ('The signed-in account' if zh else '登录账号已变更') not in alert.inner_text()
        expect(old.locator('dialog, #download-magnet, .resource-form, .resource-list')).to_have_count(0)
        assert 'Home archive' not in old.locator('body').inner_text()
        check_layout(old)
        if evidence:
            scenario = 'idle' if idle else 'post' if post else 'get'
            old.screenshot(path=evidence / f'switch-{route[1:]}-{scenario}.png')
        with old.expect_response(lambda res: urlsplit(res.url).path == '/api/session') as session:
            alert.get_by_role('button').click()
        assert session.value.json()['username'] == member
        if direct:
            expect(old.get_by_role('button', name='新建任务' if zh else 'New task', exact=True)).to_have_count(0)
        else:
            expect(old.get_by_text('启用资源搜索插件即可搜索' if zh else 'Enable the Resource search plugin', exact=False)).to_be_visible()
        expect(old.locator('dialog, #download-magnet, .resource-form, .resource-list')).to_have_count(0)
        assert 'Home archive' not in old.locator('body').inner_text()
        assert len(submissions) == (1 if post else 0)
        if post:
            assert submissions[0]['origin'] == ('direct' if direct else 'resource-search')
    finally:
        ctx.close()


def verify(browser, app, upstream, daemon, args):
    app.login().close()
    owner, origin, user = app.client, app.client.origin, app.owner
    owner.json(CONFIG, method='PUT', data=upstream.config())
    member_name = 'download_viewer'
    member = Client(origin)
    secret = secrets.token_urlsafe(18)
    member.json('/api/register', method='POST', data={'username': member_name, 'password': secret, 'confirmPassword': secret})
    member.json('/api/login', method='POST', data={'username': member_name, 'password': secret})
    shutil.copy2(args.adapter, app.binary.with_name('lune-qbittorrent'))
    admin = session_context(browser, owner, 1100)
    reader = session_context(browser, member, 320, True)
    oa, mb = admin.new_page(), reader.new_page()
    enable(owner, user)
    enable(member, member_name)
    requests, reads, errors = [], [], []
    for page in [oa, mb]:
        page.on('request', lambda req: requests.append(req.post_data_json) if req.method == 'POST' and urlsplit(req.url).path == '/api/downloads/tasks' else None)
        page.on('pageerror', lambda error: errors.append(str(error)))
    mb.on('request', lambda req: reads.append(urlsplit(req.url).path))
    for page in [oa, mb]:
        page.goto(origin + '/downloads', wait_until='domcontentloaded')
    expect(mb.get_by_role('button', name='新建任务', exact=True)).to_have_count(0)
    endpoint = f'http://127.0.0.1:{daemon.server_port}'
    upstream_secret = daemon.secret = secrets.token_urlsafe(20)
    other_tab = admin.new_page()
    oa.get_by_role('tab', name='qBittorrent').press('Enter')
    other_tab.goto(origin + '/downloads?tab=qbittorrent', wait_until='domcontentloaded')
    settings = oa.frame_locator('iframe[title="qBittorrent"]')
    peer = other_tab.frame_locator('iframe[title="qBittorrent"]')
    expect(peer.get_by_text('No download instances configured.')).to_be_visible()

    def add(name, path, shared):
        settings.get_by_role('button', name='Add instance', exact=True).click()
        dialog = settings.get_by_role('dialog')
        dialog.get_by_label('Instance name').fill(name)
        dialog.get_by_label('Web UI URL').fill(endpoint + '/' + path)
        dialog.get_by_label('Username').fill('local-adapter')
        dialog.get_by_label('Password', exact=True).fill(upstream_secret)
        test = dialog.get_by_role('button', name='Test connection')
        if not shared:
            dialog.get_by_label('Password', exact=True).fill('wrong')
            test.click()
            expect(dialog.get_by_text('qBittorrent rejected the credentials.', exact=False)).to_be_visible(timeout=20000)
            dialog.get_by_label('Password', exact=True).fill(upstream_secret)
            for stub, label in [('offline', 'Cannot reach the qBittorrent Web UI.'), ('timeout', 'The connection timed out.')]:
                dialog.get_by_label('Web UI URL').fill(endpoint + '/' + stub)
                test.click()
                if stub == 'timeout':
                    expect(dialog.get_by_text('Testing connection…')).to_be_visible()
                expect(dialog.get_by_text(label, exact=False)).to_be_visible(timeout=20000)
            dialog.get_by_label('Web UI URL').fill(endpoint + '/' + path)
        test.click()
        expect(dialog.get_by_text('Connected successfully.')).to_be_visible(timeout=25000)
        assert daemon.tasks == []
        current = owner.json('/api/qbittorrent/instances?expectedUser=' + user)['instances']
        assert name not in [row['name'] for row in current]
        if shared:
            dialog.get_by_label('Share with all signed-in users').check()
            expect(dialog.get_by_text('Connected successfully.')).to_have_count(0)
        dialog.get_by_role('button', name='Save instance').click()
        expect(dialog).to_have_count(0)
        expect(settings.get_by_text('Saved ' + name + '.', exact=True)).to_be_visible()
        expect(peer.get_by_role('button', name='Edit ' + name)).to_be_visible()

    add('Home archive', 'private', False)
    expect(other_tab.get_by_role('button', name='New task', exact=True)).to_be_visible()
    only = review(oa)
    expect(only.get_by_text('Download to Home archive', exact=True)).to_be_visible()
    expect(only.get_by_text('Saves to the instance’s default folder.')).to_be_visible()
    expect(only.get_by_role('region', name='Remote folder')).to_have_count(0)
    only.press('Escape')
    add('Household', 'shared', True)
    mb.reload(wait_until='domcontentloaded')
    expect(mb.get_by_role('button', name='新建任务', exact=True)).to_be_visible()
    assert 'Home archive' not in mb.locator('body').inner_text()
    assert '/api/qbittorrent/instances' not in reads
    check_layout(mb)
    if args.evidence:
        mb.screenshot(path=args.evidence / '320-member-zh.png')
    dialog = review(oa)
    confirm = dialog.get_by_role('button', name='Submit task')
    expect(confirm).to_be_disabled()
    assert dialog.locator('input:checked').count() == 0
    dialog.get_by_role('radio', name=re.compile('Home archive')).check()
    dialog.press('Escape')
    expect(dialog).to_have_count(0)
    assert requests == [] and daemon.tasks == []
    review(oa)
    expect(confirm).to_be_disabled()
    dialog.get_by_role('radio', name=re.compile('Home archive')).check()
    oa.set_viewport_size({'width': 320, 'height': 800})
    check_layout(oa)
    assert dialog.get_by_role('radio').first.evaluate('input => input.getBoundingClientRect().width < 28')
    assert dialog.locator('.download-choice-list label span').first.evaluate('label => label.getBoundingClientRect().width > 80')
    if args.evidence:
        oa.screenshot(path=args.evidence / '320-picker-en.png')
    confirm.evaluate('b => {b.click(); b.click()}')
    expect(oa.get_by_text('Submitted to Home archive.', exact=True)).to_be_visible(timeout=30000)
    assert len(requests) == 1 and daemon.tasks == ['private']
    expect(oa.get_by_role('dialog')).to_have_count(0)
    expect(oa.get_by_role('button', name='Remote submissions')).to_have_attribute('aria-pressed', 'true')
    expect(oa.get_by_text('qBittorrent · Home archive')).to_be_visible()
    member_dialog = review(mb, zh=True)
    expect(member_dialog.get_by_text('下载到「Household」')).to_be_visible()
    mb.get_by_role('button', name='提交任务').press('Enter')
    expect(mb.get_by_text('已提交到「Household」。')).to_be_visible(timeout=30000)
    assert daemon.tasks == ['private', 'shared'] and len(requests) == 2
    assert requests[0]['instance'] != requests[1]['instance']
    assert all(set(row) == {'instance', 'magnet', 'provider', 'origin'} and row['origin'] == 'direct' for row in requests)
    # Distinct response-loss case: the browser must not replay a POST automatically.
    mb.route('**/api/downloads/tasks?*', lambda route: route.abort('connectionreset') if route.request.method == 'POST' else route.continue_())
    review(mb, zh=True)
    mb.get_by_role('button', name='提交任务').press('Enter')
    expect(mb.get_by_text('未能确认提交结果。', exact=False)).to_be_visible()
    mb.wait_for_function('document.readyState === "complete"')
    assert len(requests) == 3 and daemon.tasks == ['private', 'shared']
    mb.unroute('**/api/downloads/tasks?*')
    # An operator may withdraw the grant while the viewer still has a cached destination.
    rows = owner.json('/api/qbittorrent/instances?expectedUser=' + user)['instances']
    shared = next(row for row in rows if row['name'] == 'Household')
    update_url = f"/api/qbittorrent/instances/{shared['id']}?expectedUser={user}"
    update = {k: shared[k] for k in ('name', 'endpoint', 'username', 'enabled', 'revision')}
    review(mb, zh=True)
    withdrawn = owner.json(update_url, method='PUT', data={**update, 'shared': False})
    mb.get_by_role('button', name='提交任务').click()
    expect(mb.get_by_text('下载实例已变更或无法访问。请重新选择。')).to_be_visible()
    expect(mb.get_by_role('button', name='立即刷新')).to_have_count(0)
    assert len(requests) == 4 and daemon.tasks == ['private', 'shared']
    owner.json(update_url, method='PUT', data={**update, 'shared': True, 'revision': withdrawn['revision']})
    oa.reload(wait_until='domcontentloaded')
    # Only owners can load and edit connection details. Empty credentials never echo back.
    oa.get_by_role('tab', name='qBittorrent').click()
    settings.get_by_role('button', name='Edit Household').click()
    edit = settings.get_by_role('dialog')
    expect(edit.get_by_label('Password', exact=True)).to_have_value('')
    expect(edit.get_by_text('Leave blank to keep the saved password.')).to_be_visible()
    edit.get_by_role('button', name='Test connection').click()
    expect(edit.get_by_text('Connected successfully.')).to_be_visible(timeout=25000)
    assert daemon.tasks == ['private', 'shared']
    edit.get_by_label('Web UI URL').fill(endpoint + '/renamed')
    edit.get_by_role('button', name='Save instance').click()
    expect(edit.get_by_label('Password', exact=True)).to_be_focused()
    edit.get_by_label('Use an empty password').check()
    edit.get_by_label('Enable this instance').uncheck()
    edit.get_by_label('Share with all signed-in users').uncheck()
    edit.get_by_role('button', name='Save instance').click()
    expect(edit).to_have_count(0)
    mb.reload(wait_until='domcontentloaded')
    expect(mb.get_by_role('button', name='新建任务', exact=True)).to_have_count(0)
    assert not mb.get_by_role('tab', name='qBittorrent').count()
    oa.bring_to_front()
    frame = oa.locator('iframe[title="qBittorrent"]').element_handle().content_frame()
    frame.wait_for_function('Math.abs(innerHeight - document.body.getBoundingClientRect().height) <= 2', timeout=5000)
    settings.get_by_role('button', name='Remove Household').click()
    settings.get_by_role('dialog').get_by_role('button', name='Remove instance').click()
    expect(settings.get_by_text('Removed Household.', exact=True)).to_be_visible()
    expect(peer.get_by_role('button', name='Edit Household')).to_have_count(0)
    expect(oa.get_by_role('button', name='New task', exact=True)).to_be_visible()
    settings.get_by_role('button', name='Edit Home archive').click()
    expect(settings.get_by_label('Password', exact=True)).to_have_value('')
    assert settings.locator('body').evaluate('body => body.scrollWidth <= body.clientWidth')
    oa.keyboard.press('Escape')
    expect(settings.get_by_role('dialog')).to_have_count(0)
    owned = owner.json('/api/qbittorrent/instances?expectedUser=' + user)['instances']
    discovered = member.json('/api/downloads/providers?expectedUser=' + member_name)
    assert len(owned) == 1 and owned[0]['hasPassword'] and 'password' not in owned[0]
    assert not discovered['providers']
    member.open('/api/qbittorrent/instances?expectedUser=' + member_name, status=403).close()
    if args.evidence:
        oa.screenshot(path=args.evidence / '320-owner-en.png')
    # Long lists keep a neutral initial choice and opaque IDs just like the radio picker.
    for number in range(7):
        owner.json('/api/qbittorrent/instances?expectedUser=' + user, method='POST', status=201,
                   data={'name': f'Instance {number}', 'endpoint': endpoint + f'/many/{number}', 'password': daemon.secret})
    oa.reload(wait_until='domcontentloaded')
    chooser = review(oa)
    selector = chooser.get_by_role('combobox', name='Download instance')
    expect(selector).to_have_value('')
    expect(selector.locator('option')).to_have_count(9)
    expect(chooser.get_by_role('button', name='Submit task')).to_be_disabled()
    selector.select_option(label='Instance 6 · qBittorrent')
    expect(chooser.get_by_role('button', name='Submit task')).to_be_enabled()
    check_layout(oa)
    chooser.press('Escape')
    assert len(requests) == 4 and daemon.tasks == ['private', 'shared']
    daemon.qbt_browse = True
    chooser = review(oa)
    chooser.get_by_role('combobox', name='Download instance').select_option(label='Home archive · qBittorrent')
    chooser.get_by_role('button', name='Films').press('Enter')
    expect(chooser.get_by_text('/var/fixture/Films', exact=True)).to_be_visible()
    chooser.get_by_role('button', name='Submit task').press('Enter')
    expect(oa.get_by_text('Submitted to Home archive.', exact=True)).to_be_visible()
    assert daemon.qbt_destinations == [{'urls': [MAGNET], 'savepath': ['/var/fixture/Films'], 'autoTMM': ['false']}]
    daemon.qbt_browse = False
    verify_openlist(oa, owner, user, daemon, endpoint)
    assert not errors, errors
    admin.close()
    reader.close()
    owner.json('/api/plugins?expectedUser=' + user, method='PUT', data={'id': 'resource-search', 'enabled': True})
    member.json('/api/plugins?expectedUser=' + member_name, method='PUT', data={'id': 'resource-search', 'enabled': False})
    for route, post, zh in [('/downloads', False, False), ('/downloads', True, True),
                            ('/resources', False, True), ('/resources', True, False)]:
        check_account_switch(browser, app, member_name, secret, route, post, zh, args.evidence)
    check_account_switch(browser, app, member_name, secret, '/resources', False, False, args.evidence, idle=True)
    assert daemon.tasks == ['private', 'shared', 'private']
    print('Two authenticated accounts, two instances, bilingual 320px, keyboard selection, single submission, response loss, cross-tab refresh and read-only connection tests passed.')
    print('Two-tab login changes across direct and resource search: five real HTTP 409 cases, stale catalog refocus, localized refresh, current permissions, stale drafts removed and zero task replays passed.')


def verify_openlist(page, owner, user, daemon, endpoint):
    toggle = f'/api/plugins?expectedUser={user}'
    settings = f'/api/downloads/openlist?expectedUser={user}'
    owner.json(toggle, method='PUT', data={'id': 'openlist', 'enabled': True})
    previous = owner.json(settings)
    entry = {'id': 'archive', 'name': 'Cloud archive', 'url': endpoint + '/openlist',
             'token': daemon.secret, 'libraryPath': '/Media', 'downloadPath': '/Offline', 'tool': 'qBittorrent'}
    result = owner.json(settings, method='PUT', headers={'If-Match': previous['revision']},
                        data={'OpenListConfig': {'instances': [entry]}})
    assert result['config']['OpenListConfig']['instances'][0]['token'] == {'stored': True}
    page.goto(owner.origin + '/downloads?tab=openlist')
    expect(page.get_by_role('tab', name='OpenList')).to_have_attribute('aria-selected', 'true')
    form = review(page)
    expect(form.get_by_role('button', name='Submit task')).to_be_disabled()
    form.get_by_role('combobox', name='Download instance').select_option(label='Cloud archive · OpenList')
    expect(form.get_by_text('/Offline', exact=True)).to_be_visible()
    form.get_by_role('button', name='Series').press('Enter')
    expect(form.get_by_text('/Offline/Series', exact=True)).to_be_visible()
    assert not daemon.openlist_tasks
    form.get_by_role('button', name='Submit task').press('Enter')
    expect(page.get_by_text('Submitted to Cloud archive.', exact=True)).to_be_visible()
    recorded = owner.json(f'/api/downloads/tasks?expectedUser={user}')['tasks']
    assert any(task['provider'] == 'openlist' and task['instance'] == 'Cloud archive' for task in recorded)
    expect(page.get_by_text('OpenList · Cloud archive')).to_be_visible()
    assert [task['path'] for task in daemon.openlist_tasks] == ['/Offline/Series']
    page.get_by_role('tab', name='OpenList').press('Enter')
    plugins = page.context.new_page()
    plugins.goto(owner.origin + '/plugins')
    plugins.get_by_role('switch', name='OpenList library and downloads').press('Space')
    expect(page.get_by_role('tab', name='OpenList')).to_have_count(0)
    expect(page.get_by_role('tab', name='Tasks')).to_have_attribute('aria-selected', 'true')
    plugins.close()
    print('OpenList directory picker, exact remote destination, sealed instance token and live tab removal passed.')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('--adapter', type=Path, required=True)
    parser.add_argument('--chromium')
    parser.add_argument('--evidence', type=Path)
    args = parser.parse_args()
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=True)
    with ThreadingHTTPServer(('127.0.0.1', 0), Downloader) as daemon, setup(args.binary.resolve()) as (app, upstream), sync_playwright() as pw:
        daemon.tasks = []
        daemon.openlist_tasks = []
        daemon.qbt_browse = False
        daemon.qbt_destinations = []
        thread = threading.Thread(target=daemon.serve_forever, daemon=True)
        thread.start()
        try:
            browser = pw.chromium.launch(executable_path=args.chromium)
            verify(browser, app, upstream, daemon, args)
            browser.close()
        finally:
            daemon.shutdown()
            thread.join()


if __name__ == '__main__':
    main()
