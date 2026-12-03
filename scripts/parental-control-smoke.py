#!/usr/bin/env python3
"""Run the parent and child workflows against an embedded LUNE build in Chromium."""

import os
import re
import sqlite3
import sys
from importlib import import_module
from pathlib import Path

sys.dont_write_bytecode = True
from smoke import CONFIG, TITLE, arguments, setup


LOGIN = '/api/parental-control/login'
TIME = '/api/parental-control/time'
USERNAME = 'lunar_child'
PASSCODE = 'orbit-123'
NEW_PASSCODE = 'orbit-456'
DISPLAY = 'Lunar Explorer'


def capture(page, name):
    if folder := os.environ.get('LUNE_QA_SCREENSHOTS'):
        path = Path(folder)
        path.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=path / (name + '.png'))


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
    config['SiteConfig'].update(ShowAdultContent=True, DisableYellowFilter=True)
    assert adult.request.put(origin + CONFIG, data=config).ok
    visit(parent, '/plugins')
    switch = parent.get_by_role('switch', name='Parental controls', exact=True)
    expect(switch).not_to_be_checked()
    switch.press('Space')
    expect(switch).to_be_checked()
    parent.get_by_role('link', name='Parental controls settings').click()
    expect(parent.get_by_role('heading', name='Parental controls')).to_be_visible()
    parent.get_by_role('button', name='Add child account').click()
    dialog = parent.get_by_role('dialog')
    dialog.get_by_label('Username').fill(USERNAME)
    dialog.get_by_label('Display name').fill(DISPLAY)
    dialog.get_by_label('Password', exact=True).fill(PASSCODE)
    dialog.get_by_label('Daily viewing limit (minutes)').fill('1')
    dialog.get_by_label('Blocked keywords').fill('Zenith\nBad word')
    dialog.get_by_role('button', name='Save', exact=True).click()
    expect(parent.get_by_role('heading', name=DISPLAY)).to_be_visible()
    capture(parent, 'parental-settings-desktop')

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
    expect(viewer.get_by_role('link', name=TITLE, exact=True)).to_be_visible()
    expect(viewer.get_by_text(TITLE + ' Archive', exact=True)).to_have_count(0)
    expect(viewer.get_by_text('Zenith', exact=True)).to_have_count(0)
    expect(viewer.get_by_role('link', name='Plugins')).to_have_count(0)
    for path in ('/api/plugins', '/api/resource-search?q=Lunation', '/api/magnet/jobs'):
        assert child.request.get(origin + path).status == 403, path
    capture(viewer, 'kids-library-desktop')

    viewer.get_by_role('searchbox').fill('ＺＥＮＩＴＨ')
    viewer.get_by_role('button', name='Search', exact=True).click()
    expect(viewer.get_by_role('alert').filter(has_text=re.compile('search|keyword', re.I))).to_be_visible()
    viewer.get_by_role('link', name='Library', exact=True).click()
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
    video.evaluate('(video) => video.play()')
    viewer.wait_for_function('document.querySelector("video").currentTime > 2.5')
    assert time(child) <= 58
    video.evaluate('(video) => video.pause()')
    viewer.wait_for_timeout(400)
    paused = time(child)
    viewer.wait_for_timeout(3_200)
    assert time(child) == paused
    capture(viewer, 'kids-playback-desktop')
    viewer.get_by_role('button', name='Save', exact=True).click()
    expect(viewer.get_by_role('button', name='Saved', exact=True)).to_be_visible()
    assert adult.request.get(origin + '/api/favorites').json() == {}
    viewer.get_by_role('link', name='Favorites', exact=True).click()
    expect(viewer.get_by_role('link', name=TITLE, exact=True)).to_be_visible()
    viewer.get_by_role('link', name=TITLE, exact=True).click()
    expect(video).to_be_visible()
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
    dialog.get_by_label('New password (optional)').fill(NEW_PASSCODE)
    dialog.get_by_label('Daily viewing limit (minutes)').fill('2')
    dialog.get_by_role('button', name='Save', exact=True).click()
    expect(parent.get_by_role('status').filter(has_text='Child account saved.')).to_be_visible()
    assert child.request.get(origin + '/api/session').status == 401
    assert mobile.request.get(origin + '/api/session').status == 401
    visit(viewer, '/kids')
    viewer.get_by_role('button', name=DISPLAY).click()
    viewer.get_by_label('Password', exact=True).fill(NEW_PASSCODE)
    viewer.get_by_role('button', name='Go to the library').click()
    expect(viewer.get_by_role('heading', name='What shall we watch?')).to_be_visible()
    assert time(child) == 60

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
    expect(parent.get_by_text('No child accounts yet', exact=True)).to_be_visible()
    assert child.request.get(origin + LOGIN).json() == {'enabled': True, 'children': []}
    assert not errors, errors
    print('PASS parental controls: separate sign-in, child favorites, search and 18+ filtering, actual playback, pause, quota, revoke, desktop and mobile')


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
