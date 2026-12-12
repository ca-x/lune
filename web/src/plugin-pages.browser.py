"""Run with uv run --with playwright python web/src/plugin-pages.browser.py BINARY."""

import argparse
import runpy
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

shared = runpy.run_path(str(Path(__file__).parent / 'player-tools/aggregate.browser.py'))


def verify(app, browser, options, directory):
    app.stop()
    app.env['LUNE_PLUGIN_PAGES'] = str(directory)
    app.start()
    app.login().close()
    process = app.process.pid
    folder = directory / 'smart-source'
    folder.mkdir()
    override = folder / 'index.html'
    context, page, errors, _ = shared['launch'](app, browser, options, 'en-US', 320)
    try:
        frame = page.frame_locator('.smart-source-settings iframe')
        def open_settings():
            page.goto(app.client.origin + '/plugins')
            page.get_by_role('button', name='Smart source selection settings').click()
            assert app.process.pid == process

        open_settings()
        parallel = frame.get_by_role('switch', name='Prepare sources in parallel')
        parallel.check()
        page.wait_for_function("localStorage.getItem('lune.parallelSources') === 'true'")
        for version in (1, 2):
            override.write_text(f'<h1>Revision {version}</h1>' + '''
              <output></output><script>
                (async () => {
                  const info = await lune.call('host.info');
                  const {revision, values} = await lune.call('settings.read');
                  if (info.plugin !== 'smart-source') throw new Error('Unexpected identity');
                  const saved = await lune.call('settings.write', {revision, values:{count:(values.count || 0)+1}});
                  document.querySelector('output').textContent = saved.values.count;
                })();
              </script>''', encoding='utf-8')
            open_settings()
            expect(frame.get_by_role('heading')).to_have_text(f'Revision {version}')
            expect(frame.locator('output')).to_have_text(str(version))
            assert frame.locator('body').evaluate('''() => {
              try { return parent.document === document; } catch (err) { return err.name === 'SecurityError'; }
            }''')
        override.unlink()
        open_settings()
        expect(parallel).to_be_checked()
        assert frame.locator('body').evaluate('body => body.scrollWidth <= innerWidth')
        app.client.json('/api/plugins?expectedUser=' + app.owner, method='PUT', data={'id': 'watch-together', 'enabled': True})
        page.goto(app.client.origin + '/watch-room')
        scenes = page.frame_locator('iframe[title="Viewing background"]')
        entry = page.frame_locator('iframe[title="Room actions"]')
        for label in ['Moonrise', 'Sunrise', 'Pine lake']:
            button = scenes.get_by_role('button', name=label)
            button.click()
            expect(button).to_have_attribute('aria-pressed', 'true')
            page.wait_for_function('document.querySelector(".wr-scenery")?.naturalWidth === 1600')
        assert scenes.locator('body').evaluate('body => body.scrollWidth <= innerWidth')
        page.reload()
        expect(scenes.get_by_role('button', name='Pine lake')).to_have_attribute('aria-pressed', 'true')
        entry.get_by_label('Room name').fill('Moon cinema')
        entry.get_by_role('button', name='Create room').click()
        page.wait_for_url('**/watch-room?room=*')
        expect(page.locator('.wr-scenery')).to_be_visible()
        scenes.get_by_role('button', name='Default').click()
        expect(page.locator('.wr-scenery')).to_have_count(0)
        page.goto(app.client.origin + '/watch-room')
        expect(scenes.get_by_role('button', name='Default')).to_have_attribute('aria-pressed', 'true')
        page.goto(app.client.origin + '/admin?section=discovery')
        douban = page.frame_locator('iframe[title="Douban"]')
        expect(douban.get_by_role('checkbox')).to_be_enabled()
        page.get_by_role('tab', name='AI recommendations').click()
        ai = page.frame_locator('iframe[title="AI recommendations"]')
        ai.get_by_label('Model ID').press_sequentially('model-draft')
        ai.get_by_label('OpenAI-compatible API address').fill('https://example.org/v1')
        ai.get_by_role('checkbox').check()
        expect(ai.get_by_label('Model ID')).to_have_value('model-draft')
        expect(ai.locator('input[type="password"]')).to_have_count(0)
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('--chromium', type=Path)
    parser.add_argument('--dist', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as root, shared['setup'](args.binary.resolve()) as (app, _), sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium)
        verify(app, browser, args, Path(root))
        browser.close()
        print('PASS: same-process page upgrades, persisted settings, sandbox, narrow layout and rollback')
