#!/usr/bin/env python3
"""Exercise the owner backup UI with a fresh Lune database and two disposable loopback stores.

LUNE_REMOTE_UI_FIXTURE points to a JSON object with webdav and s3 Input records
for newly created local test directories. Both stores must support writes.
LUNE_REMOTE_UI_SCREENSHOTS optionally saves the English/Chinese UI evidence.
LUNE_REMOTE_UI_DIST optionally serves a separately built frontend to Chromium.
All application API requests still go to the supplied executable.
"""
import contextlib
import http.client
import json
import os
import re
import secrets
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from datetime import datetime, timedelta, timezone
from email.utils import parsedate_to_datetime
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright
from smoke import CONFIG, Client, arguments, setup

BASE = '/api/admin/remote-backups'


@contextlib.contextmanager
def observed_store(address):
    """Forward to the real fixture, recording verbs only. Never log credentials."""
    dest = urlsplit(address)
    assert dest.scheme == 'http' and dest.hostname == '127.0.0.1' and dest.path in ('', '/')

    class Recorder(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def forward(self):
            srv = self.server
            srv.methods.append(self.command)
            if not srv.release.wait(8):
                return self.send_error(504)
            if srv.fail:
                return self.send_error(srv.fail)
            body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
            headers = {k: v for k, v in self.headers.items() if k.lower() not in ('connection', 'accept-encoding')}
            with contextlib.closing(http.client.HTTPConnection(dest.hostname, dest.port, timeout=10)) as conn:
                conn.request(self.command, self.path, body=body, headers=headers)
                response = conn.getresponse()
                data = response.read()
                self.send_response(response.status)
                for k, v in response.getheaders():
                    if k.lower() not in ('content-length', 'transfer-encoding', 'connection', 'date', 'server'):
                        self.send_header(k, v)
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                with contextlib.suppress(BrokenPipeError, ConnectionResetError):
                    self.wfile.write(data)

        do_GET = do_PROPFIND = do_PUT = do_MOVE = forward

    with ThreadingHTTPServer(('127.0.0.1', 0), Recorder) as server:
        server.methods, server.release, server.fail = [], threading.Event(), 0
        server.release.set()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server, f'http://127.0.0.1:{server.server_port}'
        finally:
            server.release.set()
            server.shutdown()
            thread.join()


def screen(page, name):
    if path := os.environ.get('LUNE_REMOTE_UI_SCREENSHOTS'):
        Path(path).mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(Path(path, name + '.png')), animations='disabled')


def context(browser, client, lang='en', width=1280, height=860):
    ctx = browser.new_context(base_url=client.origin, locale=lang, timezone_id='Pacific/Honolulu',
                              viewport={'width': width, 'height': height}, service_workers='block')
    ctx.add_cookies([{'name': c.name, 'value': c.value, 'url': client.origin} for c in client.cookies])
    if dist := os.environ.get('LUNE_REMOTE_UI_DIST'):
        root = Path(dist).resolve(strict=True)

        def static(route):
            request = route.request
            path = urlsplit(request.url).path
            if request.is_navigation_request():
                return route.fulfill(path=root / 'index.html', content_type='text/html')
            route.fulfill(path=root / path.lstrip('/'))

        ctx.route(re.compile('^' + re.escape(client.origin) + r'/(?:assets/[^/?]+|admin|login|plugins)$'), static)
    return ctx


def open_tab(page, tab='Backups'):
    page.goto('/admin')
    page.get_by_role('tab', name=tab, exact=True).click()


def create(page, cfg, server, owner):
    page.get_by_role('button', name='Add destination').click()
    dlg = page.get_by_role('dialog')
    dav = cfg['kind'] == 'webdav'
    kind = 'WebDAV' if dav else 'S3'
    dlg.get_by_label('Storage type').select_option(cfg['kind'])
    endpoint = dlg.get_by_label('WebDAV directory URL' if dav else 'S3 endpoint URL')
    endpoint.fill(cfg['endpoint'])
    dlg.get_by_label('Subfolder (optional)' if dav else 'Object prefix (optional)').fill(cfg['path'])
    if dav:
        dlg.get_by_label('Username (blank for anonymous)').fill(cfg['username'])
        dlg.get_by_label('Login password').fill(secrets.token_urlsafe(14))
        dlg.get_by_role('button', name='Test connection').click()
        expect(dlg.get_by_role('alert')).to_contain_text('Authentication failed')
        dlg.get_by_label('Login password').fill(cfg['password'])
    else:
        dlg.get_by_label('Bucket').fill(cfg['bucket'])
        dlg.get_by_label('Region').fill(cfg['region'])
        dlg.get_by_label('Access key ID').fill(cfg['accessKeyId'])
        dlg.get_by_label('Secret access key').fill(cfg['secretAccessKey'])
    probe = dlg.get_by_role('button', name='Test connection')
    before = owner.json(BASE)
    server.release.clear()
    probe.click()
    expect(dlg.get_by_role('button', name='Testing connection…')).to_be_disabled()
    server.release.set()
    expect(dlg.get_by_role('status')).to_contain_text('directory is readable')
    assert owner.json(BASE) == before
    if dav:
        for code, text in [(404, 'Directory unavailable'), (504, 'timed out'), (503, 'Cannot reach'), (405, 'Unexpected response')]:
            server.fail = code
            probe.click()
            expect(dlg.get_by_role('alert')).to_contain_text(text)
        server.fail = 0
    assert set(server.methods) == ({'PROPFIND'} if dav else {'GET'})
    dlg.get_by_label('Destination name').fill(kind + ' archive')
    dlg.get_by_label('Backup encryption password').fill(cfg['backupPassword'])
    expect(dlg.get_by_label('Enable automatic backups')).not_to_be_checked()
    if not dav:
        dlg.get_by_label('Enable automatic backups').check()
    dlg.get_by_role('button', name='Save destination').click()
    row = page.get_by_role('article', name=kind + ' archive', exact=True)
    expect(row).to_be_visible()
    expect(row).to_contain_text('Paused' if dav else 'Every 1,440 minutes')
    target = next(v for v in owner.json(BASE)['backends'] if v['kind'] == cfg['kind'])
    assert target['lastRunAt'] is None and target['hasBackupPassword']
    assert not {'backupPassword', 'password', 'secretAccessKey'}.intersection(target)
    row.get_by_role('button', name='Test connection').click()
    expect(row.get_by_role('status')).to_contain_text('directory is readable')
    row.get_by_role('button', name='Edit', exact=True).click()
    access = dlg.get_by_label('Login password' if dav else 'Secret access key')
    expect(access).to_have_value('')
    expect(access).to_have_attribute('placeholder', 'Saved · leave blank to keep')
    expect(dlg.get_by_label('Backup encryption password')).to_have_value('')
    access.fill(secrets.token_urlsafe(16))
    endpoint.fill(cfg['endpoint'] + '/changed')
    expect(access).to_have_value('')
    expect(access).to_have_attribute('required', '')
    endpoint.fill(cfg['endpoint'])
    expect(access).to_have_attribute('placeholder', 'Saved · leave blank to keep')
    probe.click()
    expect(dlg.get_by_role('status')).to_contain_text('directory is readable')
    if dav:
        dlg.get_by_label('Username (blank for anonymous)').fill('')
        expect(access).to_be_disabled()
        probe.click()
        expect(dlg.get_by_role('alert')).to_contain_text('Authentication failed')
        assert owner.json(BASE)['backends'][0]['hasPassword']
        dlg.get_by_role('button', name='Save destination').click()
        expect(dlg).to_have_count(0)
        assert not owner.json(BASE)['backends'][0]['hasPassword']
        row.get_by_role('button', name='Edit', exact=True).click()
        dlg.get_by_label('Username (blank for anonymous)').fill(cfg['username'])
        dlg.get_by_label('Login password').fill(cfg['password'])
        dlg.get_by_role('button', name='Save destination').click()
        expect(dlg).to_have_count(0)
        assert owner.json(BASE)['backends'][0]['revision'] != target['revision']
    else:
        dlg.get_by_role('button', name='Cancel').click()
    return row


def edit_schedule(row, dlg, owner):
    def current():
        return next(v for v in owner.json(BASE)['backends'] if v['kind'] == 's3')

    edit = row.get_by_role('button', name='Edit', exact=True)
    save = dlg.get_by_role('button', name='Save destination')
    interval = dlg.get_by_role('radio', name='Interval', exact=True)
    daily = dlg.get_by_role('radio', name='Daily', exact=True)
    minutes = dlg.get_by_label('Interval (minutes)', exact=True)
    time = dlg.get_by_label('Daily time (UTC)', exact=True)
    enabled = dlg.get_by_label('Enable automatic backups')

    previous = current()
    edit.click()
    expect(interval).to_be_checked()
    expect(minutes).to_have_value('1440')
    expect(time).to_have_count(0)
    minutes.fill('1470')
    interval.press('ArrowRight')
    expect(daily).to_be_checked()
    expect(minutes).to_have_count(0)
    time.fill('')
    save.click()
    expect(time).to_be_focused()
    assert current() == previous

    chosen = (datetime.now(timezone.utc) + timedelta(hours=6)).strftime('%H:%M')
    time.fill(chosen)
    daily.press('ArrowLeft')
    expect(minutes).to_have_value('1470')
    interval.press('ArrowRight')
    expect(time).to_have_value(chosen)
    time.scroll_into_view_if_needed()
    screen(row.page, 'desktop-daily-edit')
    save.click()
    expect(row).to_contain_text(f'Daily at {chosen} UTC')
    target = current()
    due = datetime.fromtimestamp(target['nextRunAt'] / 1000, timezone.utc)
    assert target['dailyAtUtc'] == chosen and target['intervalMinutes'] == previous['intervalMinutes']
    assert due.strftime('%H:%M:%S') == f'{chosen}:00' and due > datetime.now(timezone.utc)

    edit.click()
    expect(daily).to_be_checked()
    expect(time).to_have_value(chosen)
    enabled.uncheck()
    save.click()
    expect(row).to_contain_text('Paused')
    assert current()['dailyAtUtc'] == chosen and current()['nextRunAt'] is None
    edit.click()
    enabled.check()
    save.click()
    expect(row).to_contain_text(f'Daily at {chosen} UTC')
    assert current()['nextRunAt'] == target['nextRunAt']
    return chosen, target['nextRunAt']


def choose_file(row, dlg):
    def modified(item):
        value = item['modified']
        if not value:
            return 0
        try:
            return datetime.fromisoformat(value).timestamp()
        except ValueError:
            return parsedate_to_datetime(value).timestamp()

    with row.page.expect_response(lambda r: urlsplit(r.url).path.endswith('/objects')) as listing:
        row.get_by_role('button', name='Browse backups').click()
    expect(dlg.get_by_label('Sort by')).to_have_value('time')
    names = dlg.locator('.remote-file strong')
    by_time = [item['name'] for item in sorted(listing.value.json()['objects'], key=lambda item: (-modified(item), item['name']))]
    expect(names).to_have_text(by_time)
    dlg.get_by_label('Sort by').select_option('name')
    assert names.all_inner_texts() == sorted(by_time)
    dlg.get_by_label('Filter by filename').fill('no-such-object')
    expect(dlg.get_by_text('No matching files.')).to_be_visible()
    dlg.get_by_label('Filter by filename').fill('lune-')
    dlg.get_by_role('button', name=re.compile(r'^lune-')).first.click()
    expect(dlg.get_by_role('heading', name='Restore from remote backup')).to_be_visible()


def exercise(args, cfg):
    with setup(args.binary) as (app, _), observed_store(cfg['webdav']['endpoint']) as (dav, dav_url), observed_store(cfg['s3']['endpoint']) as (s3, s3_url), sync_playwright() as pw:
        cfg['webdav']['endpoint'], cfg['s3']['endpoint'] = dav_url, s3_url
        app.login().close()
        owner = app.client
        assert owner.json(BASE)['backends'] == []
        with pw.chromium.launch(executable_path=args.chromium) as browser:
            operator = Client(owner.origin)
            secret = secrets.token_urlsafe(20)
            operator.json('/api/register', method='POST', data={'username': 'operator', 'password': secret, 'confirmPassword': secret})
            owner.json('/api/admin/user', method='POST', data={'action': 'setAdmin', 'targetUsername': 'operator'})
            operator.json('/api/login', method='POST', data={'username': 'operator', 'password': secret})
            operator.open(BASE, status=403).close()
            admin_ctx = context(browser, operator)
            admin = admin_ctx.new_page()
            denied = []
            admin.on('request', lambda r: denied.append(r.method) if BASE in r.url else None)
            admin.goto('/admin')
            expect(admin.get_by_role('tablist')).to_be_visible()
            expect(admin.get_by_role('tab', name='Backups')).to_have_count(0)
            admin.wait_for_load_state('networkidle')
            assert not denied
            admin_ctx.close()
            ctx = context(browser, owner)
            page = ctx.new_page()
            errors, calls, tested_fields = [], [], []

            def record(request):
                path = urlsplit(request.url).path
                if path.startswith(BASE):
                    calls.append((request.method, path))
                if path == BASE + '/test':
                    body = request.post_data_json
                    tested_fields.append((set(body), isinstance(body.get('revision'), str)))
            page.on('pageerror', lambda e: errors.append(type(e).__name__))
            page.on('request', record)
            owner.json('/api/plugins', method='PUT', data={'id': 'remote-backup', 'enabled': False})
            open_tab(page)
            expect(page.get_by_role('heading', name='Export a backup')).to_be_visible()
            frame = page.locator('iframe[title="Remote backups"]')
            expect(frame).to_have_count(0)
            page.wait_for_load_state('networkidle')
            assert calls == []
            print('PASS non-owner admin has no tab and gets 403; disabled owner panel made zero remote-backup requests', flush=True)
            owner.json('/api/plugins', method='PUT', data={'id': 'remote-backup', 'enabled': True})
            open_tab(page)
            expect(frame).to_have_attribute('sandbox', 'allow-scripts allow-forms')
            plugin = frame.content_frame
            drow = create(plugin, cfg['webdav'], dav, owner)
            srow = create(plugin, cfg['s3'], s3, owner)
            assert set(dav.methods) == {'PROPFIND'} and set(s3.methods) == {'GET'}
            assert not any(path.endswith(('/run', '/restore', '/objects')) for _, path in calls)
            assert all(t['lastStatus'] == 'idle' for t in owner.json(BASE)['backends'])
            assert tested_fields and all(not keys.intersection({'name', 'backupPassword', 'enabled', 'intervalMinutes', 'dailyAtUtc'}) for keys, _ in tested_fields)
            assert all(('id' in keys) == ('revision' in keys) == has_string_revision for keys, has_string_revision in tested_fields)
            print('PASS new, edited and saved probes: only DAV PROPFIND and S3 GET, masked credentials, anonymous transition, pending/success/all transport failures; no run or restore', flush=True)
            # Disable in another tab during a probe, then revisit the backups tab.
            settings = ctx.new_page()
            settings.goto('/plugins')
            toggle = settings.get_by_role('switch', name='Remote backup and restore')
            expect(toggle).to_be_checked()
            dav.release.clear()
            try:
                drow.get_by_role('button', name='Test connection').click()
                expect(drow.get_by_role('button', name='Testing connection…')).to_be_disabled()
                toggle.press('Space')
                expect(frame).to_have_count(0)
            finally:
                dav.release.set()
            before = list(calls)
            open_tab(page)
            expect(page.get_by_role('heading', name='Export a backup')).to_be_visible()
            page.wait_for_load_state('networkidle')
            assert calls == before
            toggle.press('Space')
            expect(srow).to_be_visible()
            settings.close()
            print('PASS live cross-tab disable unmounted an in-flight test; disabled revisit made zero remote API calls', flush=True)
            dlg = plugin.get_by_role('dialog')
            daily_time, daily_due = edit_schedule(srow, dlg, owner)
            print('PASS interval and UTC daily modes, keyboard switching, required time, edit, pause and resume', flush=True)
            s3.fail = 503
            srow.get_by_role('button', name='Back up now').click()
            expect(srow.get_by_role('alert')).to_contain_text('remote operation failed', timeout=20000)
            expect(srow).to_contain_text('Failed')
            s3.fail = 0
            for row in (drow, srow):
                row.get_by_role('button', name='Back up now').click()
                expect(row).to_contain_text('Succeeded', timeout=20000)
                expect(row.get_by_role('alert')).to_have_count(0)
                expect(row.get_by_role('status')).to_contain_text('Encrypted backup uploaded')
            assert next(v for v in owner.json(BASE)['backends'] if v['kind'] == 's3')['nextRunAt'] == daily_due
            assert {'PUT', 'MOVE'}.issubset(dav.methods) and 'PUT' in s3.methods
            # A second DAV object provides different names and modification times.
            with page.expect_response(lambda r: r.url.endswith('/run') and r.status == 200):
                drow.get_by_role('button', name='Back up now').click()
            frame.scroll_into_view_if_needed()
            screen(page, 'desktop-targets')
            phone = context(browser, owner, 'zh-CN', width=390, height=844)
            mobile = phone.new_page()
            open_tab(mobile, '备份与恢复')
            mobile_frame = mobile.locator('iframe[title="远端备份"]')
            mobile_frame.scroll_into_view_if_needed()
            mobile_plugin = mobile_frame.content_frame
            expect(mobile_plugin.get_by_role('article').first).to_contain_text('成功')
            assert mobile.evaluate('document.documentElement.scrollWidth <= innerWidth')
            screen(mobile, 'mobile-targets')
            mobile_s3 = mobile_plugin.get_by_role('article', name='S3 archive')
            expect(mobile_s3).to_contain_text(f'每天 {daily_time} UTC')
            mobile_s3.get_by_role('button', name='编辑').click()
            mobile_time = mobile_plugin.get_by_label('每日执行时间（UTC）')
            expect(mobile_time).to_have_value(daily_time)
            mobile_time.scroll_into_view_if_needed()
            screen(mobile, 'mobile-daily-edit')
            assert mobile_plugin.get_by_role('dialog').evaluate('e => e.scrollWidth <= e.clientWidth')
            phone.close()
            # Revise the target after selection. The UI must discard that object on conflict.
            choose_file(drow, dlg)
            target = next(v for v in owner.json(BASE)['backends'] if v['kind'] == 'webdav')
            update = {**cfg['webdav'], 'name': 'WebDAV archive', 'revision': target['revision']}
            owner.json(BASE + '/' + target['id'], method='PUT', data=update)
            dlg.get_by_role('checkbox').check()
            dlg.get_by_role('button', name='Replace and restore').click()
            expect(dlg).to_have_count(0)
            expect(plugin.get_by_role('alert')).to_contain_text('has changed')
            assert owner.json('/api/session')['role'] == 'owner'
            srow.get_by_role('button', name='Remove', exact=True).click()
            expect(dlg).to_contain_text('Remote backups will be kept')
            dlg.get_by_role('button', name='Remove destination').click()
            expect(srow).to_have_count(0)
            old_file = owner.json(BASE, method='POST', data={**cfg['s3'], 'backupPassword': secrets.token_urlsafe(24)})
            contents = owner.json(f"{BASE}/{old_file['id']}/objects?" + urlencode({'revision': old_file['revision']}))
            assert len(contents['objects']) == 1
            choose_file(drow, dlg)
            screen(page, 'desktop-restore')
            before = calls.count(('POST', BASE+'/restore'))
            dlg.get_by_role('button', name='Replace and restore').click()
            assert calls.count(('POST', BASE+'/restore')) == before
            dlg.get_by_role('checkbox').check()
            dlg.get_by_label('Different decryption password (optional)').fill(secrets.token_hex(12))
            dlg.get_by_role('button', name='Replace and restore').click()
            expect(dlg.get_by_role('alert')).to_contain_text('Restore failed')
            assert owner.json('/api/session')['role'] == 'owner'
            previous = owner.json(CONFIG)
            changed = {**previous, 'SiteConfig': {**previous['SiteConfig'], 'SiteName': 'Changed after snapshot'}}
            owner.json(CONFIG, method='PUT', data=changed)
            dlg.get_by_label('Different decryption password (optional)').fill('')
            dlg.get_by_role('button', name='Replace and restore').click()
            page.wait_for_url('**/login', timeout=20000)
            owner.open(BASE, status=401).close()
            app.login().close()
            assert owner.json(CONFIG)['SiteConfig']['SiteName'] == previous['SiteConfig']['SiteName']
            # The second restore exercises the S3 object that remained after removing its target.
            page.context.add_cookies([{'name': c.name, 'value': c.value, 'url': owner.origin} for c in owner.cookies])
            open_tab(page)
            restored_s3 = plugin.get_by_role('article', name=old_file['name'], exact=True)
            choose_file(restored_s3, dlg)
            dlg.get_by_label('Different decryption password (optional)').fill(cfg['s3']['backupPassword'])
            dlg.get_by_role('checkbox').check()
            dlg.get_by_role('button', name='Replace and restore').click()
            page.wait_for_url('**/login', timeout=20000)
            owner.open(BASE, status=401).close()
            assert errors == [], errors
            ctx.close()
            print('PASS real encrypted uploads to both stores, manual backup keeps the daily schedule, run failure/recovery, remove preserves objects, stale selection, explicit confirmation, bad password keeps session, DAV restore reverts site data; S3 restore accepts its previous passphrase; both revoke old sessions', flush=True)


if __name__ == '__main__':
    opts = arguments(__doc__, browser=True)
    exercise(opts, json.loads(Path(os.environ['LUNE_REMOTE_UI_FIXTURE']).read_text()))
