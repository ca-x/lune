"""Exercise hosted library settings against a temporary Lune server in Chromium."""

import argparse
import runpy
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).parent / 'player-tools/aggregate.browser.py'))


def add(page, title):
    frame = page.frame_locator(f'iframe[title="{title}"]')
    frame.locator('#add summary').press('Enter')
    values = dict(id='test', name='Test', url='https://example.com', token='library-test')
    for key, value in values.items():
        frame.locator(f'#add input[name={key}]').fill(value)
    assert frame.locator('html').evaluate('el => el.scrollWidth <= el.clientWidth')
    frame.locator('#add button[type=submit]').press('Enter')
    expect(frame.locator('[role=status]')).to_contain_text('Draft updated')
    return frame


def verify(app, browser, options):
    app.login().close()
    for kind in ('openlist', 'xiaoya'):
        app.client.json('/api/plugins?expectedUser=' + app.owner, method='PUT', data={'id': kind, 'enabled': True})
    context, page, errors, _ = shared['launch'](app, browser, options, 'en-US', 320)
    try:
        page.goto(app.client.origin + '/downloads?tab=openlist')
        frame = add(page, 'OpenList')
        frame.locator('#save').press('Enter')
        expect(frame.locator('[role=status]')).to_contain_text('instances saved')
        config = '/api/downloads/openlist?expectedUser=' + app.owner
        result = app.client.json(config)
        assert result['config']['OpenListConfig']['instances'][0]['token'] == {'stored': True}
        frame.locator('#manage summary').press('Enter')
        frame.locator('select').select_option('test')
        expect(frame.locator('#manage [name=token]')).to_have_value('')
        frame.locator('#manage [name=url]').fill('https://example.org')
        frame.locator('#manage [type=submit]').press('Enter')
        expect(frame.locator('.feedback')).to_contain_text('Re-enter')
        frame.locator('#manage [type=button]').press('Enter')
        app.client.json(config, method='PUT', headers={'If-Match': result['revision']},
                        data={'OpenListConfig': {'instances': []}})
        frame.locator('#save').press('Enter')
        expect(frame.locator('.feedback')).to_contain_text('Settings changed')
        frame.locator('#reload').press('Enter')
        expect(frame.locator('.feedback')).to_be_hidden()
        page.goto(app.client.origin + '/admin?section=sources&sourcesTab=add')
        add(page, 'OpenList')
        add(page, 'Xiaoya')
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('--chromium', type=Path)
    parser.add_argument('--dist', type=Path)
    args = parser.parse_args()
    with shared['setup'](args.binary.resolve()) as (app, _), sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium)
        verify(app, browser, args)
        browser.close()
        print('PASS: hosted library drafts, narrow layout, token masking, server change and revision conflict')
