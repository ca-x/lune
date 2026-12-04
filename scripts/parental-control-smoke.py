#!/usr/bin/env python3
"""Run the parent and child workflows against an embedded LUNE build in Chromium."""

import json
import os
import re
import secrets
import sqlite3
import sys
from importlib import import_module
from pathlib import Path

sys.dont_write_bytecode = True
from smoke import CONFIG, TITLE, FixtureHandler, arguments, setup


LOGIN = '/api/parental-control/login'
TIME = '/api/parental-control/time'
USERNAME = 'lunar_child'
PASSCODE = 'orbit-123'
NEW_PASSCODE = 'orbit-456'
DISPLAY = 'Lunar Explorer'
POLICIES = '/api/parental-control/time-policies'
CHILDREN = '/api/parental-control/children'


class FamilyFixture(FixtureHandler):
    def do_GET(self):
        if self.path.startswith('/douban-data?'):
            rows = [{'id': '42', 'title': TITLE, 'type': 'movie'},
                    {'id': '43', 'title': 'Zenith', 'type': 'movie'},
                    {'id': '44', 'title': 'Adults only fixture', 'type': 'movie', 'adult': True},
                    {'id': '45', 'title': 'Series fixture', 'type': 'tv'}]
            return self.reply(json.dumps({'items': rows}).encode(), 'application/json')
        return super().do_GET()


def capture(page, name):
    if folder := os.environ.get('LUNE_QA_SCREENSHOTS'):
        path = Path(folder)
        path.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=path / (name + '.png'))


def seed_existing_child(app, policy_id):
    # A site upgraded from older LUNE can already have more children than Selfhost can add.
    with sqlite3.connect(app.cwd.parent / 'lune.sqlite3') as db:
        db.execute('PRAGMA foreign_keys = ON')
        db.execute('INSERT INTO viewers(username, hash, admin, banned, created) '
                   'SELECT ?, hash, admin, banned, created FROM viewers WHERE username=?',
                   ('star_reader', USERNAME))
        db.execute('INSERT INTO child_profiles(username, hash, selection_id, display_name, daily_minutes, blocked_keywords) '
                   'SELECT ?, hash, ?, ?, daily_minutes, ? FROM child_profiles WHERE username=?',
                   ('star_reader', secrets.token_hex(16), 'Star Reader', '[]', USERNAME))
        db.execute('INSERT INTO child_viewing_settings(username, time_policy_id, allowed_types, suggested_keywords, content_revision) '
                   'VALUES (?, ?, ?, ?, ?)',
                   ('star_reader', policy_id, '["series"]', '["Star map"]', secrets.token_hex(16)))


def run(browser, app, upstream):
    from playwright.sync_api import expect

    origin = app.client.origin
    adult = browser.new_context(locale='en-US', viewport={'width': 1260, 'height': 900},
                                reduced_motion='reduce', service_workers='block')
    child = browser.new_context(locale='en-US', viewport={'width': 1280, 'height': 850},
                                reduced_motion='reduce', service_workers='block')
    mobile = browser.new_context(locale='zh-CN', viewport={'width': 390, 'height': 844}, color_scheme='dark',
                                 device_scale_factor=2, is_mobile=True, has_touch=True,
                                 reduced_motion='reduce', service_workers='block')
    pages = [context.new_page() for context in (adult, child, mobile)]
    parent, viewer, phone = pages
    errors = []
    for page in pages:
        page.on('pageerror', lambda error: errors.append(str(error)))
        if os.environ.get('LUNE_QA_SCREENSHOTS'):
            page.on('console', lambda event: print(event.text, file=sys.stderr)
                    if event.type == 'error' and not event.text.startswith('Failed to load resource') else None)

    def visit(page, path):
        page.goto(origin + path, wait_until='domcontentloaded')

    def time(context):
        response = context.request.get(origin + TIME)
        assert response.ok, response.status
        return response.json()['remainingSeconds']

    visit(viewer, '/login')
    expect(viewer.get_by_role('button', name='Sign in', exact=True)).to_be_visible()
    expect(viewer.get_by_role('heading', name='Kids sign-in')).to_have_count(0)
    visit(viewer, '/kids')
    expect(viewer.get_by_role('heading', name='Kids mode is off')).to_be_visible()

    visit(parent, '/login')
    parent.get_by_label('Username', exact=True).fill(app.owner)
    parent.get_by_label('Password', exact=True).fill(app.secret)
    parent.get_by_role('button', name='Sign in', exact=True).click()
    expect(parent.get_by_role('heading', name='Library', exact=True)).to_be_visible()
    config = upstream.config()
    config['api_site'] = {key: config['api_site'][key] for key in ('fast', 'slow')}
    config['api_site']['slow']['is_adult'] = True
    upstream.RequestHandlerClass = FamilyFixture
    config['SiteConfig'].update(ShowAdultContent=True, DisableYellowFilter=True,
                                DoubanProxyType='custom', DoubanProxy=upstream.origin + '/douban-data?url=')
    assert adult.request.put(origin + CONFIG, data=config).ok
    visit(parent, '/plugins')
    switch = parent.get_by_role('switch', name='Parental controls', exact=True)
    expect(switch).not_to_be_checked()
    switch.press('Space')
    expect(switch).to_be_checked()
    parent.get_by_role('link', name='Parental controls settings').click()
    expect(parent.get_by_role('heading', name='Parental controls')).to_be_visible()
    dialog = parent.get_by_role('dialog')
    policies_tab = parent.get_by_role('tab', name='Manage policies')
    children_tab = parent.get_by_role('tab', name='Child accounts')
    policies_tab.click()
    parent.get_by_role('button', name='Add time policy').click()
    dialog.get_by_label('Policy name').fill('School plan')
    dialog.get_by_label('Mon–Fri (min per day)').fill('1')
    dialog.get_by_label('Sat–Sun (min per day)').fill('1')
    dialog.get_by_role('button', name='Save policy').click()
    expect(parent.get_by_role('heading', name='School plan')).to_be_visible()
    assert adult.request.post(origin + POLICIES, data={'name': 'Second plan', 'weekdayMinutes': 3, 'weekendMinutes': 5}).ok
    parent.reload()
    expect(parent.get_by_role('heading', name='Second plan')).to_be_visible()
    children_tab.click()
    parent.get_by_role('button', name='Add child account').click()
    dialog.get_by_label('Username').fill(USERNAME)
    dialog.get_by_label('Display name').fill(DISPLAY)
    dialog.get_by_label('Password', exact=True).fill(PASSCODE)
    dialog.get_by_label('Time policy', exact=True).select_option(label='School plan')
    expect(dialog.get_by_role('checkbox', name='Movies', exact=True)).to_be_checked()
    for label in ('Short dramas', 'Series', 'Animation'):
        expect(dialog.get_by_role('checkbox', name=label, exact=True)).not_to_be_checked()
    dialog.get_by_label('Suggested searches').fill('Lunat\nZenith')
    dialog.get_by_label('Blocked keywords').fill('Zenith\nBad word')
    capture(parent, 'parental-child-editor-desktop')
    dialog.get_by_role('button', name='Save', exact=True).click()
    expect(parent.get_by_role('heading', name=DISPLAY)).to_be_visible()
    family = adult.request.get(origin + CHILDREN).json()
    second = next(p for p in family['timePolicies'] if p['name'] == 'Second plan')
    school = next(p for p in family['timePolicies'] if p['name'] == 'School plan')
    exceeded = adult.request.post(origin + CHILDREN, data={'username': 'star_reader', 'displayName': 'Star Reader',
                                  'password': PASSCODE, 'blockedKeywords': [], 'viewing': {'timePolicyId': second['id'],
                                  'allowedTypes': ['series'], 'suggestedKeywords': ['Star map']}})
    assert exceeded.status == 409 and exceeded.json()['error'] == 'LICENSE_CHILD_LIMIT'
    seed_existing_child(app, second['id'])
    parent.reload()
    expect(parent.get_by_role('heading', name='Star Reader')).to_be_visible()
    capture(parent, 'parental-settings-desktop')
    parent.set_viewport_size({'width': 320, 'height': 740})
    policies_tab.click()
    parent.get_by_role('button', name='Edit policy Second plan').click()
    expect(dialog.get_by_label('Mon–Fri (min per day)')).to_have_value('3')
    expect(dialog.get_by_label('Sat–Sun (min per day)')).to_have_value('5')
    dialog.get_by_role('button', name='Add time window').click()
    rule = dialog.get_by_role('group', name='Time window 1', exact=True)
    for day in ('Mon', 'Tue', 'Wed', 'Thu'):
        rule.get_by_role('checkbox', name=day, exact=True).uncheck()
    expect(rule.get_by_text('Continues into the next day.')).to_be_visible()
    dialog.get_by_role('button', name='Add time window').click()
    rule = dialog.get_by_role('group', name='Time window 2', exact=True)
    rule.get_by_role('button', name='Weekends').click()
    rule.get_by_role('checkbox', name='Block all day').check()
    rule.get_by_role('switch').uncheck()
    dialog.get_by_role('button', name='Add time window').click()
    rule = dialog.get_by_role('group', name='Time window 3', exact=True)
    rule.get_by_role('combobox', name='Window type').select_option('allow')
    rule.get_by_role('button', name='Every day').click()
    rule.get_by_role('checkbox', name='Allow all day').check()
    assert dialog.evaluate('el => el.scrollWidth <= el.clientWidth + 1')
    capture(parent, 'parental-policy-mobile')
    dialog.get_by_role('button', name='Save policy').click()
    expect(dialog).to_have_count(0)
    parent.get_by_role('tab', name='Schedule').click()
    parent.get_by_role('combobox', name='View time policy').select_option(label='Second plan')
    hours = parent.get_by_role('list', name='Daily blackout hours')
    expect(hours.get_by_role('listitem').filter(has_text='Fri')).to_contain_text('21:00–24:00')
    expect(hours.get_by_role('listitem').filter(has_text='Sat')).to_contain_text('00:00–07:00')
    expect(hours.get_by_role('listitem').filter(has_text='Sun')).to_contain_text('No blackout')
    parent.get_by_role('button', name='Viewing hours', exact=True).click()
    open_hours = parent.get_by_role('list', name='Daily viewing hours')
    expect(open_hours.get_by_role('listitem').filter(has_text='Sat')).to_contain_text('07:00–24:00')
    expect(open_hours.get_by_role('listitem').filter(has_text='Sun')).to_contain_text('All day')
    parent.get_by_role('button', name='Blackout hours', exact=True).click()
    assert parent.evaluate('document.documentElement.scrollWidth <= innerWidth')
    capture(parent, 'parental-schedule-mobile')
    parent.set_viewport_size({'width': 1260, 'height': 900})
    capture(parent, 'parental-schedule-desktop')
    parent_mobile = browser.new_context(locale='zh-CN', viewport={'width': 390, 'height': 844}, color_scheme='dark',
                                        is_mobile=True, has_touch=True, service_workers='block', storage_state=adult.storage_state())
    preview = parent_mobile.new_page()
    visit(preview, '/parental-control?tab=schedule')
    preview.get_by_role('combobox', name='查看时间策略').select_option(label='Second plan')
    expect(preview.get_by_role('heading', name='每周时间表')).to_be_visible()
    assert preview.evaluate('document.documentElement.scrollWidth <= innerWidth')
    capture(preview, 'parental-schedule-mobile-zh')
    parent_mobile.close()
    assert adult.request.put(origin + POLICIES + '/' + second['id'], data={**second, 'windows': []}).ok
    children_tab.click()

    visit(viewer, '/login')
    expect(viewer).to_have_url(re.compile(r'/kids$'))
    expect(viewer.get_by_role('link', name='Grown-up sign-in')).to_be_visible()
    expect(viewer.get_by_label('Username')).to_have_count(0)
    expect(viewer.get_by_role('button', name=DISPLAY)).to_be_visible()
    capture(viewer, 'kids-login-desktop')
    viewer.get_by_role('button', name=DISPLAY).click()
    expect(viewer.get_by_label('Password', exact=True)).to_be_focused()
    viewer.get_by_label('Password', exact=True).fill(PASSCODE)
    viewer.get_by_role('button', name='Go to the library').click()
    expect(viewer.get_by_role('heading', name='What shall we watch?')).to_be_visible()
    expect(viewer.get_by_role('heading', name='Movies from Douban')).to_be_visible()
    expect(viewer.get_by_role('link', name=TITLE, exact=True)).to_be_visible()
    expect(viewer.get_by_text(TITLE + ' Archive', exact=True)).to_have_count(0)
    expect(viewer.get_by_text('Zenith', exact=True)).to_have_count(0)
    expect(viewer.get_by_text('Adults only fixture', exact=True)).to_have_count(0)
    expect(viewer.get_by_text('Series fixture', exact=True)).to_have_count(0)
    expect(viewer.get_by_text('Star map', exact=True)).to_have_count(0)
    expect(viewer.get_by_role('link', name='Plugins')).to_have_count(0)
    for path in ('/api/plugins', '/api/resource-search?q=Lunation', '/api/magnet/jobs'):
        assert child.request.get(origin + path).status == 403, path
    capture(viewer, 'kids-library-desktop')

    star_id = next(kid['id'] for kid in mobile.request.get(origin + LOGIN).json()['children'] if kid['displayName'] == 'Star Reader')
    assert mobile.request.post(origin + LOGIN, data={'profileId': star_id, 'password': PASSCODE}).ok
    assert time(mobile) in (180, 300)
    visit(phone, '/kids')
    expect(phone.get_by_role('link', name='Star map', exact=True)).to_be_visible()
    expect(phone.get_by_role('link', name='Lunat', exact=True)).to_have_count(0)
    assert mobile.request.get(origin + '/api/parental-control/movies').status == 403
    phone.get_by_role('button', name='退出', exact=True).click()
    expect(phone.get_by_role('heading', name='儿童登录')).to_be_visible()

    viewer.get_by_role('searchbox').fill('ＺＥＮＩＴＨ')
    viewer.get_by_role('button', name='Search', exact=True).click()
    expect(viewer.get_by_role('alert').filter(has_text=re.compile('search|keyword', re.I))).to_be_visible()
    viewer.get_by_role('link', name='Library', exact=True).click()
    viewer.get_by_role('link', name=TITLE, exact=True).click()
    expect(viewer).to_have_url(re.compile(r'/kids/search\?.*mediaType=movie'))
    expect(viewer.get_by_role('link', name=TITLE, exact=True)).to_be_visible()
    viewer.get_by_role('link', name='Library', exact=True).click()
    viewer.get_by_role('link', name='Lunat', exact=True).click()
    expect(viewer.get_by_role('heading', name='Search results')).to_be_visible()
    viewer.get_by_role('link', name=TITLE, exact=True).click()
    expect(viewer).to_have_url(re.compile(r'/kids/play\?'))
    video = viewer.locator('video')
    expect(video).to_be_visible()
    assert viewer.locator('.cinema-heading h1').evaluate(
        "title => getComputedStyle(title).color === getComputedStyle(title.closest('.cinema-stage')).color"
    ), 'child cinema title must inherit the light player foreground'
    viewer.wait_for_function('document.querySelector("video")?.readyState >= 2')
    expect(viewer.get_by_role('timer')).to_contain_text('1:00')
    assert '/api/media/relay/c.' in video.evaluate('(v) => v.currentSrc')
    assert video.evaluate('(v) => v.classList.contains("art-video") && !v.controls && v.disablePictureInPicture')
    expect(viewer.get_by_role('button', name='Player settings', exact=True)).to_have_count(0)
    fullscreen = viewer.get_by_role('button', name='Web fullscreen', exact=True)
    fullscreen.press('Enter')
    player = viewer.get_by_role('dialog', name=TITLE, exact=True)
    expect(player.get_by_role('timer')).to_be_visible()
    player.get_by_role('button', name='Play', exact=True).press('Enter')
    viewer.wait_for_function('document.querySelector("video").currentTime > 2.5')
    assert time(child) <= 58
    player.get_by_role('button', name='Pause', exact=True).press('Enter')
    fullscreen.press('Escape')
    expect(player).to_have_count(0)
    expect(fullscreen).to_be_focused()
    viewer.wait_for_timeout(400)
    paused = time(child)
    viewer.wait_for_timeout(3_200)
    assert time(child) == paused
    capture(viewer, 'kids-playback-desktop')
    last_position = video.evaluate('(video) => video.currentTime')
    video.evaluate('(video) => video.play()')
    viewer.wait_for_function('(from) => document.querySelector("video").currentTime > from + 0.2', arg=last_position)
    assert adult.request.put(origin + POLICIES + '/' + school['id'], data={**school, 'windows': [
        {'access': 'block', 'days': list(range(1, 8)), 'enabled': True, 'mode': 'all-day'}]}).ok
    expect(viewer.get_by_role('status').filter(has_text='It’s break time.')).to_be_visible(timeout=9_000)
    assert video.evaluate('(v) => v.paused') and time(child) > 0
    assert child.request.get(video.evaluate('(v) => v.currentSrc')).status == 403
    assert adult.request.put(origin + POLICIES + '/' + school['id'], data={**school, 'windows': []}).ok
    viewer.get_by_role('button', name='Save', exact=True).click()
    expect(viewer.get_by_role('button', name='Saved', exact=True)).to_be_visible()
    assert adult.request.get(origin + '/api/favorites').json() == {}
    viewer.get_by_role('link', name='Favorites', exact=True).click()
    expect(viewer.get_by_role('link', name=TITLE, exact=True)).to_be_visible()
    viewer.get_by_role('link', name=TITLE, exact=True).click()
    expect(video).to_be_visible()
    viewer.wait_for_function('document.querySelector("video")?.readyState >= 2')
    # Seed previously used time in the temporary fixture, then exhaust the balance by playing.
    with sqlite3.connect(upstream.media_dir.parent / 'lune.sqlite3') as connection:
        updated = connection.execute('UPDATE child_watch SET used_millis = ? WHERE username = ?', (56_000, USERNAME))
        assert updated.rowcount == 1
    video.evaluate('(video) => video.play()')
    expect(viewer.get_by_role('status').filter(has_text='Your viewing time is up.')).to_be_visible(timeout=9_000)
    assert video.evaluate('(v) => v.paused') and time(child) == 0

    visit(phone, '/kids')
    expect(phone.get_by_role('heading', name='儿童登录')).to_be_visible()
    expect(phone.get_by_role('link', name='大人登录')).to_be_visible()
    assert phone.evaluate('document.documentElement.scrollWidth <= innerWidth')
    capture(phone, 'kids-login-mobile')
    phone.get_by_role('button', name=DISPLAY).click()
    phone.get_by_label('密码', exact=True).fill(PASSCODE)
    phone.get_by_role('button', name='进入片库').click()
    expect(phone.get_by_role('heading', name='今天想看什么？')).to_be_visible()
    assert phone.evaluate('document.documentElement.scrollWidth <= innerWidth')
    capture(phone, 'kids-library-mobile')
    phone.get_by_role('link', name='收藏', exact=True).click()
    expect(phone.get_by_role('link', name=TITLE, exact=True)).to_be_visible()

    parent.get_by_role('button', name=f'Edit {DISPLAY}').click()
    dialog.get_by_role('tab', name='Content & search').click()
    dialog.get_by_role('checkbox', name='Movies', exact=True).uncheck()
    dialog.get_by_role('checkbox', name='Animation', exact=True).check()
    dialog.get_by_role('button', name='Save content settings').click()
    expect(dialog.get_by_role('status').filter(has_text='Saved.')).to_be_visible()
    expect(phone.get_by_role('link', name=TITLE, exact=True)).to_have_count(0, timeout=9_000)
    assert child.request.get(origin + '/api/parental-control/movies').status == 403

    account_tab = dialog.get_by_role('tab', name='Account', exact=True)
    time_tab = dialog.get_by_role('tab', name='Viewing time', exact=True)
    content_tab = dialog.get_by_role('tab', name='Content & search', exact=True)
    account_tab.click()
    dialog.get_by_label('New password (optional)').fill(NEW_PASSCODE)
    account_tab.press('ArrowRight')
    expect(time_tab).to_be_focused()
    expect(account_tab).to_have_attribute('aria-selected', 'true')
    time_tab.press('Enter')
    dialog.get_by_label('Time policy', exact=True).select_option(label='Second plan')
    content_tab.click()
    dialog.get_by_role('checkbox', name='Movies', exact=True).check()
    dialog.get_by_role('button', name='Save content settings').click()
    expect(dialog.get_by_role('status').filter(has_text='Saved.')).to_be_visible()
    original = next(k for k in adult.request.get(origin + CHILDREN).json()['children'] if k['username'] == USERNAME)
    assert original['viewing']['timePolicyId'] == school['id'] and 'movie' in original['viewing']['allowedTypes']
    assert child.request.get(origin + '/api/session').ok
    time_tab.click()
    expect(dialog.get_by_label('Time policy', exact=True)).to_have_value(second['id'])
    dialog.get_by_role('button', name='Save time policy').click()
    expect(dialog.get_by_role('status').filter(has_text='Saved.')).to_be_visible()
    account_tab.click()
    expect(dialog.get_by_label('New password (optional)')).to_have_value(NEW_PASSCODE)
    capture(parent, 'parental-edit-account-desktop')
    dialog.get_by_role('button', name='Save account').click()
    expect(dialog.get_by_role('status').filter(has_text='Saved.')).to_be_visible()
    expect(dialog.get_by_label('New password (optional)')).to_have_value('')
    dialog.get_by_role('button', name='Close', exact=True).click()
    assert child.request.get(origin + '/api/session').status == 401
    assert mobile.request.get(origin + '/api/session').status == 401
    visit(viewer, '/kids')
    viewer.get_by_role('button', name=DISPLAY).click()
    viewer.get_by_label('Password', exact=True).fill(NEW_PASSCODE)
    viewer.get_by_role('button', name='Go to the library').click()
    expect(viewer.get_by_role('heading', name='What shall we watch?')).to_be_visible()
    assert time(child) in (120, 240)

    visit(parent, '/plugins')
    switch.press('Space')
    expect(switch).not_to_be_checked()
    expect(viewer.get_by_role('heading', name='Kids mode is off')).to_be_visible(timeout=12_000)
    assert child.request.get(origin + '/api/session').status == 401
    visit(parent, '/parental-control')
    expect(parent.get_by_text('Parental controls are off', exact=True)).to_be_visible()
    visit(parent, '/plugins')
    switch.press('Space')
    expect(switch).to_be_checked()
    parent.get_by_role('link', name='Parental controls settings').click()
    parent.get_by_role('button', name=f'Delete {DISPLAY}').click()
    dialog.get_by_role('button', name='Delete account', exact=True).click()
    parent.get_by_role('button', name='Delete Star Reader').click()
    dialog.get_by_role('button', name='Delete account', exact=True).click()
    expect(parent.get_by_text('No child accounts yet', exact=True)).to_be_visible()
    assert child.request.get(origin + LOGIN).json() == {'enabled': True, 'children': []}
    assert not errors, errors
    print('PASS parental controls: separate sign-in, per-child time policies and suggested searches, Douban defaults, media filters, playback, pause, quota, revoke, desktop and mobile')


def main():
    from playwright.sync_api import sync_playwright

    args = arguments(__doc__, browser=True)
    generate_media = import_module('browser-smoke').generate_media
    with setup(args.binary) as (app, upstream), sync_playwright() as playwright:
        generate_media(upstream.media_dir)
        browser = playwright.chromium.launch(executable_path=str(args.chromium) if args.chromium else None,
                                             args=['--no-sandbox'])
        try:
            run(browser, app, upstream)
        finally:
            browser.close()


if __name__ == '__main__':
    main()
