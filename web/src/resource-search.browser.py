"""Run against the local web app with Playwright and a Chromium executable.

python web/src/resource-search.browser.py http://127.0.0.1:5173 --chromium /path/to/chromium
"""
import argparse
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

ENGINES = [
    {'id': 'mikan', 'name': 'Mikan', 'adult': False, 'available': True},
    {'id': 'nyaa', 'name': 'Nyaa', 'adult': False, 'available': True},
    {'id': 'dmhy', 'name': 'DMHY', 'adult': False, 'available': False},
    {'id': 'restricted', 'name': 'Restricted fixture', 'adult': True, 'available': True},
]
SETTINGS = '/api/resource-search/settings'
SEARCH = '/api/resource-search'
READER = 'fixture_reader'
OTHER = 'fixture_other'
MAGNET = 'magnet:?xt=urn:btih:' + '1234567890abcdef1234' * 2


class ResourceAPI:
    def __init__(self):
        self.accounts = {user: {'adultConfirmed': False, 'selectedEngines': ['mikan', 'dmhy'],
                                'revision': 'default'} for user in (READER, OTHER)}
        self.plugins = dict.fromkeys(self.accounts, False)
        self.revision = 0
        self.saves = []
        self.searches = []
        self.hold_save = False
        self.hold_search = False
        self.reject_save = False
        self.finish_save = None
        self.finish_search = None

    def change(self, user, adult, engines):
        self.revision += 1
        self.accounts[user] = {'adultConfirmed': adult, 'selectedEngines': engines,
                               'revision': f'revision-{self.revision}'}

    def use(self, browser, origin, *, lang='en', width=1100, storage_only=False):
        context = browser.new_context(locale='zh-CN' if lang == 'zh' else 'en-US',
                                      viewport={'width': width, 'height': 844},
                                      service_workers='block', reduced_motion='reduce')
        context.add_init_script(f"if (self === top) localStorage.setItem('lune.language', '{lang}')")
        if storage_only:
            context.add_init_script('window.BroadcastChannel = undefined')
        self.sign_in(context, origin, READER)
        context.route('**/api/**', self.route)
        return context

    @staticmethod
    def sign_in(context, origin, user):
        context.add_cookies([{'name': 'fixture-account', 'value': user, 'url': origin}])

    def route(self, route):
        request = route.request
        parsed = urlsplit(request.url)
        if parsed.path == '/api/license/site':
            route.fulfill(json={})
            return
        params = {key: values[0] for key, values in parse_qs(parsed.query).items()}
        user = request.header_value('cookie').rsplit('fixture-account=', 1)[-1].split(';')[0]
        method = request.method
        if parsed.path in (SETTINGS, SEARCH, '/api/plugins', '/api/downloads/providers'):
            if params.get('expectedUser') != user:
                route.fulfill(status=409, json={'error': 'Active account changed'})
                return
        if parsed.path == '/api/session':
            route.fulfill(json={'username': user, 'role': 'member', 'admin': False})
        elif parsed.path == '/api/server-config':
            route.fulfill(json={'SiteName': 'LUNE'})
        elif parsed.path == '/api/plugins':
            if method == 'PUT':
                payload = request.post_data_json
                assert payload['id'] == 'resource-search'
                self.plugins[user] = payload['enabled']
                route.fulfill(json=payload)
            else:
                html = Path(__file__).resolve().parents[2] / 'src/plugins/builtins/resource-search/index.html'
                route.fulfill(json={'plugins': [{'id': 'resource-search', 'kind': 'tool', 'page': html.read_text(),
                                                   'enabled': self.plugins[user]}]})
        elif parsed.path == SETTINGS:
            if method == 'PUT':
                body = request.post_data_json
                self.saves.append((user, body))
                assert set(body) == {'adultConfirmed', 'selectedEngines', 'revision'}
                if self.hold_save:
                    self.hold_save = False
                    self.finish_save = lambda: self.save(route, user, body)
                else:
                    self.save(route, user, body)
            else:
                route.fulfill(json={**self.accounts[user], 'engines': ENGINES})
        elif parsed.path == SEARCH:
            assert self.plugins[user] and params['kind'] == 'magnet'
            self.searches.append((user, params))
            if self.hold_search:
                self.hold_search = False
                self.finish_search = lambda: self.search(route, user, params)
            else:
                self.search(route, user, params)
        elif parsed.path == '/api/downloads/providers':
            route.fulfill(json={'providers': []})
        else:
            route.fulfill(json={})

    def save(self, route, user, body):
        if body['revision'] != self.accounts[user]['revision']:
            route.fulfill(status=412, json={'error': 'Resource search settings changed'})
        elif self.reject_save or (not body['adultConfirmed'] and 'restricted' in body['selectedEngines']):
            self.reject_save = False
            route.fulfill(status=403, json={'error': 'Confirm your age to select adult search engines'})
        else:
            self.change(user, body['adultConfirmed'], body['selectedEngines'])
            route.fulfill(json={**self.accounts[user], 'engines': ENGINES})

    def search(self, route, user, params):
        config = self.accounts[user]
        if params['settingsRevision'] != config['revision']:
            route.fulfill(status=412, json={'error': 'Resource search settings changed'})
            return
        effective = [engine for engine in ENGINES if engine['available'] and
                     engine['id'] in config['selectedEngines'] and (not engine['adult'] or config['adultConfirmed'])]
        if 'provider' in params:
            effective = [engine for engine in effective if engine['id'] == params['provider']]
            assert len(effective) == 1
        assert effective
        route.fulfill(json={'kind': 'magnet', 'partial': False, 'results': [
            {'id': engine['id'], 'provider': engine['name'], 'title': f"{engine['name']} result",
             'variants': [{'magnet': MAGNET}]} for engine in effective
        ]})


def save_button(page):
    return page.frame_locator('.resource-page iframe').get_by_role('button', name='Save settings', exact=True)


def engine_options(page, ids):
    combo = page.get_by_role('combobox', name='Search engine', exact=True)
    expect(combo).to_be_enabled()
    options = combo.locator('option')
    expect(options).to_have_count(len(ids))
    assert options.evaluate_all('(options) => options.map(option => option.value)') == ids
    return combo


def run_search(page, term=None):
    form = page.get_by_role('search', name='Magnet search')
    if term is not None:
        form.get_by_role('searchbox').fill(term)
    form.get_by_role('button', name='Search', exact=True).click()


def check_workflow(browser, origin, storage_only=False):
    api = ResourceAPI()
    context = api.use(browser, origin, storage_only=storage_only)
    page = context.new_page()
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    try:
        page.goto(origin + '/resources')
        expect(page.get_by_text('Enable the Resource search plugin to search for magnets.')).to_be_visible()
        page.get_by_role('link', name='Manage plugins', exact=True).click()
        toggle = page.get_by_role('switch', name='Resource search', exact=True)
        expect(toggle).not_to_be_checked()
        gear = page.get_by_role('link', name='Resource search settings', exact=True)
        expect(gear).to_have_attribute('href', '/resources?tab=settings')
        gear.press('Enter')
        frame = page.frame_locator('.resource-page iframe')
        age = frame.get_by_role('checkbox', name='I am 18 or older', exact=True)
        adult = frame.get_by_role('checkbox', name='Restricted fixture', exact=True)
        unavailable = frame.get_by_role('checkbox', name='DMHY', exact=True)
        nyaa = frame.get_by_role('checkbox', name='Nyaa', exact=True)
        expect(age).not_to_be_checked()
        expect(adult).to_be_disabled()
        expect(unavailable).to_be_disabled()
        assert adult.evaluate('(input) => input.disabled')
        nyaa.press('Space')
        page.keyboard.press('Tab')
        expect(save_button(page)).to_be_focused()

        age.press('Space')
        expect(adult).to_be_enabled()
        nyaa.focus()
        page.keyboard.press('Tab')
        expect(adult).to_be_focused()
        assert adult.evaluate("input => input.matches(':focus-visible') && getComputedStyle(input).outlineStyle === 'solid'")
        page.keyboard.press('Space')
        expect(adult).to_be_checked()
        assert not api.saves  # Checking the boxes only edits the draft.
        save_button(page).press('Enter')
        expect(frame.get_by_text('Search settings saved.', exact=True)).to_be_visible()
        assert api.saves == [(READER, {'adultConfirmed': True,
                                       'selectedEngines': ['mikan', 'nyaa', 'dmhy', 'restricted'],
                                       'revision': 'default'})]
        assert not api.plugins[READER]

        page.get_by_role('link', name='Back to search').click()
        expect(page.get_by_text('Enable the Resource search plugin to search for magnets.')).to_be_visible()
        page.get_by_role('link', name='Manage plugins', exact=True).click()
        toggle.press('Space')
        expect(toggle).to_be_checked()
        page.goto(origin + '/resources')
        combo = engine_options(page, ['', 'mikan', 'nyaa', 'restricted'])
        expect(combo.locator('option[value=""]')).to_have_text('All engines')
        run_search(page, 'Fixture')
        result = page.get_by_role('heading', name='Restricted fixture result', exact=True)
        expect(result).to_be_visible()
        assert 'provider' not in api.searches[-1][1]
        assert api.searches[-1][1]['settingsRevision'] == api.accounts[READER]['revision']
        combo.select_option('restricted')
        run_search(page)
        page.wait_for_function("document.querySelectorAll('.resource-list li').length === 1")
        assert api.searches[-1][1]['provider'] == 'restricted'

        editor = context.new_page()
        editor.on('pageerror', lambda error: errors.append(str(error)))
        editor.goto(origin + '/resources?tab=settings')
        editor_frame = editor.frame_locator('.resource-page iframe')
        editor_age = editor_frame.get_by_role('checkbox', name='I am 18 or older', exact=True)
        editor_adult = editor_frame.get_by_role('checkbox', name='Restricted fixture', exact=True)
        expect(editor_age).to_be_checked()
        editor_age.press('Space')
        expect(editor_adult).not_to_be_checked()
        expect(editor_adult).to_be_disabled()
        api.hold_save = True
        with editor.expect_request(lambda request: request.method == 'PUT' and urlsplit(request.url).path == SETTINGS):
            save_button(editor).press('Enter')
        expect(editor_frame.get_by_text('Saving search settings…', exact=True)).to_be_visible()
        expect(page.get_by_text('Syncing search settings…', exact=True)).to_be_visible()
        expect(page.locator('.resource-list')).to_have_count(0)
        expect(page.get_by_role('search')).to_have_count(0)
        assert api.finish_save is not None
        api.finish_save()
        expect(editor_frame.get_by_text('Search settings saved.', exact=True)).to_be_visible()
        assert api.saves[-1][1]['adultConfirmed'] is False and 'restricted' not in api.saves[-1][1]['selectedEngines']
        engine_options(page, ['', 'mikan', 'nyaa'])
        expect(result).to_have_count(0)
        run_search(page, 'Safe fixture')
        expect(page.get_by_role('heading', name='Nyaa result')).to_be_visible()
        expect(result).to_have_count(0)

        api.hold_search = True
        with page.expect_request(lambda request: urlsplit(request.url).path == SEARCH):
            run_search(page)
        expect(page.locator('.resource-list')).to_have_count(0)
        api.change(READER, False, ['mikan'])
        assert api.finish_search is not None
        api.finish_search()
        expect(page.get_by_text('Search settings have changed. Run the search again.', exact=True)).to_be_visible()
        engine_options(page, ['', 'mikan'])
        expect(page.locator('.resource-list')).to_have_count(0)

        page.get_by_role('link', name='Search settings', exact=True).click()
        expect(nyaa).not_to_be_checked()
        nyaa.press('Space')
        api.change(READER, False, ['nyaa'])  # Simulate a change outside this browser.
        save_button(page).press('Enter')
        expect(frame.get_by_role('alert')).to_contain_text('Review the current selection before saving.')
        mikan = frame.get_by_role('checkbox', name='Mikan', exact=True)
        expect(mikan).not_to_be_checked()
        expect(nyaa).to_be_checked()
        expect(save_button(page)).to_be_disabled()

        age.press('Space')
        adult.press('Space')
        api.reject_save = True
        save_button(page).press('Enter')
        expect(frame.get_by_role('alert')).to_contain_text('Confirm that you are 18 or older')
        expect(adult).to_be_disabled()
        expect(age).not_to_be_checked()
        nyaa.press('Space')
        save_button(page).press('Enter')
        expect(frame.get_by_text('Search settings saved.', exact=True)).to_be_visible()
        page.get_by_role('link', name='Back to search').click()
        expect(page.get_by_text('Select at least one available engine in search settings.')).to_be_visible()
        expect(page.get_by_role('search')).to_have_count(0)
        assert not errors, errors
    finally:
        context.close()


def check_account_switch(browser, origin):
    api = ResourceAPI()
    api.plugins[READER] = True
    api.change(READER, True, ['restricted'])
    context = api.use(browser, origin, lang='zh', width=390)
    page = context.new_page()
    try:
        page.goto(origin + '/resources')
        search = page.get_by_role('search', name='磁力搜索')
        search.get_by_role('searchbox').fill('测试资源')
        search.get_by_role('button', name='搜索', exact=True).click()
        adult_result = page.get_by_role('heading', name='Restricted fixture result', exact=True)
        expect(adult_result).to_be_visible()
        assert api.searches[-1][1]['lang'] == 'zh'

        api.sign_in(context, origin, OTHER)
        with page.expect_response(lambda res: urlsplit(res.url).path == SETTINGS and res.status == 409):
            page.evaluate("document.dispatchEvent(new Event('visibilitychange', {bubbles: true}))")
        alert = page.get_by_role('alert')
        expect(alert).to_contain_text('登录账号已变更')
        expect(adult_result).to_have_count(0)
        expect(search).to_have_count(0)
        alert.get_by_role('button', name='立即刷新').click()
        expect(page.get_by_text('启用资源搜索插件即可搜索磁力链接。', exact=False)).to_be_visible()
        page.get_by_role('link', name='搜索设置', exact=True).click()
        expect(page.get_by_role('heading', name='资源搜索设置', exact=True)).to_be_visible()
        frame = page.frame_locator('.resource-page iframe')
        expect(frame.get_by_role('checkbox', name='我已经满了18岁')).not_to_be_checked()
        expect(frame.get_by_role('checkbox', name='Restricted fixture', exact=True)).to_be_disabled()
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
    finally:
        context.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('url')
    parser.add_argument('--chromium', help='Path to Chromium or Chrome')
    args = parser.parse_args()
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium)
        check_workflow(browser, args.url.rstrip('/'))
        print('Resource search settings, revision conflicts, and BroadcastChannel sync passed')
        check_workflow(browser, args.url.rstrip('/'), storage_only=True)
        print('Resource search settings passed with storage-event synchronization')
        check_account_switch(browser, args.url.rstrip('/'))
        print('Resource search account isolation and mobile Chinese UI passed')
