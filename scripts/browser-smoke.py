#!/usr/bin/env python3
"""Optional browser smoke. Requires Python Playwright, Chromium and ffmpeg (libx264).

    python -m playwright install chromium
    python scripts/browser-smoke.py target/release/lune [--chromium /path/to/chromium]

For the stdlib-only CI suite run scripts/smoke.py with the same binary.
"""

import re
import shutil
import subprocess
import sys
from urllib.parse import parse_qs, urlsplit

# Keep the test import and generated media out of the checkout.
sys.dont_write_bytecode = True
from smoke import CONFIG, FILM_ID, KEY, TITLE, arguments, check, setup


def generate_media(directory):
    ffmpeg = shutil.which('ffmpeg')
    if not ffmpeg:
        raise SystemExit('Browser smoke requires ffmpeg on PATH with the libx264 encoder.')
    common = [ffmpeg, '-hide_banner', '-loglevel', 'error', '-nostdin', '-y']
    subprocess.run(common + ['-f', 'lavfi', '-i', 'testsrc2=size=256x144:rate=12', '-t', '12',
                             '-c:v', 'libx264', '-threads', '2', '-preset', 'ultrafast',
                             '-pix_fmt', 'yuv420p', '-g', '12', '-sc_threshold', '0',
                             '-movflags', '+faststart', 'film.mp4'], cwd=directory, check=True, timeout=45)
    subprocess.run(common + ['-i', 'film.mp4', '-c', 'copy', '-f', 'hls', '-hls_time', '1',
                             '-hls_playlist_type', 'vod', '-hls_segment_filename', 'part%02d.ts',
                             'live.m3u8'], cwd=directory, check=True, timeout=30)


def assert_layout(page, selector):
    selector.wait_for()
    check(page.evaluate('document.documentElement.scrollWidth <= window.innerWidth + 1'),
          f'horizontal overflow on {urlsplit(page.url).path}')
    rect = selector.bounding_box()
    view = page.viewport_size
    check(rect and rect['x'] >= -1 and rect['x'] + rect['width'] <= view['width'] + 1,
          f'content exceeds viewport: {rect} in {view}')


def login(page, app, english):
    username, secret, submit = ('Username', 'Password', 'Sign in') if english else ('用户名', '密码', '登录')
    page.get_by_label(username, exact=True).fill(app.owner)
    page.get_by_label(secret, exact=True).fill(app.secret)
    page.get_by_role('button', name=submit, exact=True).click()
    page.get_by_role('heading', name='Library' if english else '片库', exact=True).wait_for()
    check_identity(page, english)
    for next_english in (not english, english):
        menu = '账户菜单' if next_english else 'Account menu'
        switch = '切换至英文' if next_english else 'Switch to Chinese'
        page.get_by_role('button', name=menu, exact=True).click()
        page.get_by_role('button', name=switch, exact=True).click()
        page.keyboard.press('Escape')
        page.get_by_role('heading', name='Library' if next_english else '片库', exact=True).wait_for()
        check_identity(page, next_english)


def check_identity(page, english):
    from playwright.sync_api import expect

    expect(page.locator('html')).to_have_attribute('lang', 'en' if english else 'zh-CN')
    product = re.compile('Lune', re.IGNORECASE) if english else re.compile('月白')
    expect(page).to_have_title(product)
    name = page.locator('.brand').first.inner_text().strip()
    wrong_script = r'[\u3400-\u9fff]' if english else r'[a-zA-Z]'
    check(product.search(name) and not re.search(wrong_script, name + page.title()),
          f'mixed or missing localized product name: {name!r}, {page.title()!r}')


def choose_theme(page, english, choice):
    from playwright.sync_api import expect

    panel_name = 'Appearance' if english else '外观'
    page.get_by_role('button', name=panel_name, exact=True).click()
    panel = page.get_by_role('dialog', name=panel_name, exact=True)
    assert_layout(page, panel)
    modes = panel.get_by_role('group', name='Display mode' if english else '显示模式', exact=True)
    labels = ('System', 'Light', 'Dark') if english else ('跟随系统', '浅色', '深色')
    expect(modes.get_by_role('radio')).to_have_count(len(labels))
    for label in labels:
        expect(modes.get_by_role('radio', name=label, exact=True)).to_be_attached()
    radio = modes.get_by_role('radio', name=choice, exact=True)
    # The visible label and its native input share the same pointer target.
    modes.locator('label').filter(has=page.get_by_role('radio', name=choice, exact=True)).click()
    expect(radio).to_be_checked()
    page.keyboard.press('Escape')
    expect(panel).to_be_hidden()


def expect_theme(page, theme):
    from playwright.sync_api import expect

    expect(page.locator('html')).to_have_attribute('data-theme', theme)


def play(page, name, mobile=False):
    video = page.locator('video')
    assert_layout(page, video)
    try:
        # A mobile browser can defer the first HLS segment until a user starts playback.
        page.wait_for_function("document.querySelector('video')?.src", timeout=15_000)
        if not mobile:
            page.get_by_role('button', name='Playback and buffering', exact=True).wait_for()
            video.focus()
        if video.evaluate('v => v.paused'):
            if mobile:
                page.get_by_role('button', name=re.compile(r'^(Play|播放)$')).tap()
            else:
                page.keyboard.press('Space')
        start, frames = video.evaluate('v => [v.currentTime, v.getVideoPlaybackQuality().totalVideoFrames]')
        page.wait_for_function('''([start, frames]) => {
            const v = document.querySelector('video');
            return v && !v.paused && !v.seeking && !v.error && v.videoWidth > 0 &&
                v.currentTime >= start + 2 && v.getVideoPlaybackQuality().totalVideoFrames >= frames + 5;
        }''', arg=[start, frames], timeout=15_000)
        if not mobile:
            page.keyboard.press('Space')
            page.wait_for_function("""() => {
                const v = document.querySelector('video');
                return v.paused && !v.ended && v.currentTime < v.duration - 2;
            }""", timeout=2000)
        end = video.evaluate('v => v.currentTime')
    except Exception as error:
        state = video.evaluate('''v => ({time: v.currentTime, readyState: v.readyState,
            networkState: v.networkState, error: v.error?.message, paused: v.paused})''')
        raise AssertionError(f'{name} playback failed: {state}') from error
    print(f'PASS  {name} decoded frames, currentTime {start:.2f}s → {end:.2f}s', flush=True)
    return end


def keyboard(page):
    video = page.locator('video')
    heading = page.get_by_role('heading', name=TITLE, exact=True)
    if not video.evaluate('v => v.paused'):
        video.focus()
        page.keyboard.press('Space')
        page.wait_for_function("document.querySelector('video').paused && !document.querySelector('video').ended")
    heading.click()
    focus = page.evaluate("document.activeElement.tagName + '#' + document.activeElement.id")
    check(page.evaluate("document.activeElement.matches('body, html, main#content')"), 'expected page keyboard focus')
    start = video.evaluate('v => v.currentTime')
    scroll = page.evaluate('window.scrollY')
    page.keyboard.press('Space')
    try:
        page.wait_for_function("t => document.querySelector('video').currentTime > t + 0.25", arg=start, timeout=2000)
    except Exception as error:
        raise AssertionError(f'Space did not start the paused video with focus on {focus}') from error
    page.keyboard.press('Space')
    page.wait_for_function("document.querySelector('video').paused && !document.querySelector('video').ended", timeout=2000)
    check(abs(page.evaluate('window.scrollY') - scroll) < 2, 'Space scrolled instead of controlling the player')
    paused = video.evaluate('v => v.currentTime')
    page.keyboard.press('ArrowRight')
    page.wait_for_function("t => Math.abs(document.querySelector('video').currentTime - t) < 0.1", arg=paused + 5)
    page.keyboard.press('ArrowLeft')
    page.wait_for_function("document.querySelector('video').currentTime < 3")
    page.keyboard.press('f')
    page.wait_for_function('!!document.fullscreenElement')
    page.keyboard.press('f')
    page.wait_for_function('!document.fullscreenElement')
    # A focused form control retains its own normal arrow-key behavior.
    settings = page.get_by_role('button', name='Playback and buffering', exact=True)
    settings.press('Enter')
    speed = page.get_by_role('combobox', name='Playback speed')
    speed.focus()
    speed.press('ArrowDown')
    check(speed.input_value() == '1.25', 'ArrowDown did not change the focused speed selector')
    check(video.evaluate('v => v.paused && v.volume === 1'), 'page shortcut consumed a form control key')
    page.keyboard.press('Escape')
    check(settings.evaluate('el => el === document.activeElement'), 'closing settings did not return focus')
    # Settings group related fields under titled cards.
    settings.press('Enter')
    groups = page.locator('.player-tools .pt-group-title')
    groups.first.wait_for()
    check(groups.all_inner_texts()[:3] == ['General', 'Seek', 'Picture and sound'], f'unexpected groups {groups.all_inner_texts()}')
    check(page.locator('.player-tools .pt-fields').count() >= 4, 'settings fields are not grouped into cards')
    pin = page.get_by_role('button', name='Always show controls', exact=True)
    check(pin.is_visible(), 'keep-controls pin is missing')
    pin.click()
    check(pin.get_attribute('aria-pressed') == 'true', 'keep-controls pin did not activate')
    check(page.evaluate("localStorage.getItem('lune.autoHidePlayerTools') === 'false'"), 'keep-controls pin did not persist')
    pin.click()
    keys = page.locator('.player-tools details summary', has_text=re.compile('键盘快捷键|Keyboard shortcuts'))
    keys.click()
    check(page.locator('.player-tools .pt-keys kbd').count() >= 10, 'shortcut reference is incomplete')
    keys.click()
    page.keyboard.press('Escape')
    check(settings.evaluate('el => el === document.activeElement'), 'closing settings did not return focus')
    # Clicking the video pauses it and focuses the element; every shortcut must
    # keep working from there.
    video.evaluate('v => { v.currentTime = 0; return v.play(); }')
    page.wait_for_timeout(400)
    page.locator('.art-video-player').click(position={'x': 5, 'y': 5})
    page.wait_for_function("document.querySelector('video').paused", timeout=2000)
    check(page.evaluate("document.activeElement === document.querySelector('video')"),
          'clicking the video should focus it')
    end = video.evaluate('v => v.duration')

    def seek(key, target, *, shift=False, at_least=True):
        page.keyboard.press(f'Shift+{key}' if shift else key)
        page.wait_for_timeout(250)
        current = video.evaluate('v => v.currentTime')
        check(current >= target if at_least else current <= target,
              f'{key} seeked to {current:.3f}, expected {"<=" if not at_least else ">="} {target:.3f}')

    video.evaluate('v => { v.currentTime = 2; }')
    seek('l', end - 0.1)
    notice = page.locator('.art-notice-inner').inner_text()
    check('10' in notice, f'seek notice missing: {notice}')
    seek('j', 2.1, at_least=False)
    seek('ArrowRight', 6.9)
    seek('ArrowLeft', 2.1, at_least=False)
    seek('ArrowRight', end - 0.1, shift=True)
    video.evaluate('v => { v.currentTime = 5; }')
    page.wait_for_timeout(100)
    seek(',', 4.99, at_least=False)
    # The MP4 fixture has one keyframe per second, so Chrome may snap a
    # one-frame step back to the keyframe. Only require it not to go backwards.
    page.keyboard.press('.')
    page.wait_for_timeout(250)
    check(video.evaluate('v => v.currentTime') >= 4.99, '. stepped backwards')
    # Frame steps do nothing while playing.
    video.evaluate('v => { v.currentTime = 5; return v.play(); }')
    page.keyboard.press(',')
    page.wait_for_timeout(150)
    check(video.evaluate('v => v.currentTime >= 5'), 'frame step moved a playing video')
    video.evaluate('v => v.pause()')
    page.wait_for_timeout(100)
    seek('Home', 0.05, at_least=False)
    seek('End', end - 0.1)
    page.keyboard.press('ArrowDown')
    check(video.evaluate('v => Math.abs(v.volume - 0.9) < 1e-6'), 'ArrowDown did not lower the volume')
    page.keyboard.press('ArrowUp')
    check(video.evaluate('v => v.volume === 1'), 'ArrowUp did not restore the volume')
    page.keyboard.press('m')
    check(video.evaluate('v => v.muted'), 'M did not mute')
    page.keyboard.press('m')
    # The same keys work with nothing focused, as after a scroll or a click on
    # the page around the player.
    page.evaluate("document.activeElement.blur()")
    check(page.evaluate("document.activeElement === document.body"), 'blur did not return focus to the page')
    video.evaluate('v => { v.currentTime = 2; }')
    seek('ArrowRight', 6.9)
    page.keyboard.press('k')
    page.wait_for_function("!document.querySelector('video').paused", timeout=2000)
    page.keyboard.press('k')
    page.wait_for_function("document.querySelector('video').paused", timeout=2000)
    print('PASS  Page-focused playback, seeking, fullscreen and native speed selector keyboard controls', flush=True)


def fullscreen_title(page):
    from playwright.sync_api import expect

    stage = page.locator('.cinema-stage')
    heading = stage.locator('.cinema-heading')
    frame = stage.locator('.art-media')
    for name, active in (('Web fullscreen', '.cinema-stage[data-web-fullscreen]'),
                         ('Fullscreen', '.cinema-stage:fullscreen')):
        button = page.get_by_role('button', name=name, exact=True)
        button.click()
        expect(page.locator(active)).to_be_visible()
        bounds = stage.bounding_box()
        page.mouse.move(bounds['x'] + 30, bounds['y'] + bounds['height'] / 2)
        expect(heading).to_have_css('opacity', '0')
        original = frame.bounding_box()
        check(abs(original['y'] - bounds['y']) <= 1, 'fullscreen header reserved layout space')
        page.mouse.move(bounds['x'] + 30, bounds['y'] + 12)
        expect(heading).to_have_css('opacity', '1')
        check(frame.bounding_box() == original, 'hover changed the video frame')
        page.mouse.move(bounds['x'] + 30, bounds['y'] + bounds['height'] / 2)
        expect(heading).to_have_css('opacity', '0')
        button.click()
        expect(page.locator(active)).to_have_count(0)
        expect(heading).to_have_css('opacity', '1')
    print('PASS  Both fullscreen modes reveal the title on hover without moving the video', flush=True)


def browse_filters(page):
    from playwright.sync_api import expect

    # Each ordering is distinct, so an inert control cannot accidentally pass.
    titles = page.locator('.film-card strong')
    expect(titles).to_have_text([TITLE, 'Zenith', 'Apparition'])
    toggle = page.get_by_role('button', name='Filter and sort')
    toggle.click()
    sort = page.get_by_role('combobox', name='Sort this page')
    sort.select_option(label='Title A–Z')
    expect(titles).to_have_text(['Apparition', TITLE, 'Zenith'])
    sort.select_option(label='Title Z–A')
    expect(titles).to_have_text(['Zenith', TITLE, 'Apparition'])
    sort.select_option(label='Newest first')
    expect(titles).to_have_text([TITLE, 'Apparition', 'Zenith'])
    sort.select_option(label='Oldest first')
    expect(titles).to_have_text(['Zenith', 'Apparition', TITLE])
    page.get_by_role('combobox', name='Year on this page').select_option('2014')
    expect(titles).to_have_text(['Apparition'])
    search = page.get_by_role('searchbox', name='Search this source')
    search.fill(TITLE)
    search.press('Enter')
    expect(titles).to_have_text([TITLE])
    page.reload()
    expect(titles).to_have_text([TITLE])
    expect(search).to_have_value(TITLE)
    expect(sort).to_have_value('oldest')
    toggle.click()
    expect(search).to_be_hidden()
    print('PASS  In-source search, title/year ordering, year filter and restored browse URL', flush=True)


def featured_titles(page):
    from playwright.sync_api import expect

    current = page.locator('.primary-nav a[aria-current="page"]')
    expect(current).to_have_text('Library')
    feature = page.get_by_role('region', name='In focus', exact=True)
    title = feature.get_by_role('heading')
    expect(title).to_have_text(TITLE)
    next_title = feature.get_by_role('button', name='Next featured title')
    next_title.click()
    expect(title).to_have_text('Zenith')
    next_title.press('ArrowLeft')
    expect(title).to_have_text(TITLE)
    feature.get_by_role('link', name='Play', exact=True).click()
    expect(page.get_by_role('heading', name=TITLE, exact=True)).to_be_visible()
    expect(current).to_have_text('Library')
    page.wait_for_function('''() => {
        const v = document.querySelector('video');
        return v && !v.paused && v.currentTime > 0.25 && v.getVideoPlaybackQuality().totalVideoFrames > 0;
    }''')
    page.go_back()
    expect(feature).to_be_visible()
    expect(current).to_have_text('Library')
    print('PASS  Featured title carousel, keyboard navigation and Library selection through playback', flush=True)


def grouped_watch_history(page):
    from playwright.sync_api import expect

    base = {
        'title': 'Harbor Report', 'year': '2026', 'total_episodes': 8,
        'total_time': 2400, 'cover': '',
    }
    stamp = page.evaluate('Date.now()') + 1000
    for source, name, episode, label, offset, position in (
        ('fast', 'Observatory', 1, 'Arrival', 2, 100),
        ('fast', 'Observatory', 2, 'The Crossing', 1, 320),
        ('slow', 'Archive', 4, 'The Crossing', 0, 670),
    ):
        check(page.request.post('/api/playrecords', data={
            'key': f'{source}+history-fixture',
            'record': {**base, 'source_name': name, 'index': episode,
                       'episode_label': label, 'save_time': stamp - offset, 'play_time': position},
        }).ok, 'could not save grouped history fixture')

    page.goto('/history')
    cards = page.locator('.watch-card').filter(has_text='Harbor Report')
    expect(cards).to_have_count(2)
    latest = cards.first
    check(parse_qs(urlsplit(latest.get_attribute('href')).query) == {
        'source': ['slow'], 'id': ['history-fixture'], 'episode': ['4'], 't': ['670'],
    }, 'the grouped card lost the newest source, episode or progress')
    sources = latest.locator('xpath=../..').locator('details')
    trigger = sources.locator('summary')
    trigger.focus()
    page.keyboard.press('Enter')
    expect(sources.get_by_text('Last played', exact=True)).to_be_visible()
    alternate = sources.get_by_role('link', name=re.compile('Observatory'))
    expect(alternate).to_have_attribute('href', re.compile(r'source=fast.*episode=2.*t=320'))
    page.get_by_role('button', name='List', exact=True).click()
    expect(cards).to_have_count(2)
    viewport = page.viewport_size
    page.set_viewport_size({'width': 320, 'height': 780})
    assert_layout(page, latest)
    page.set_viewport_size(viewport)
    print('PASS  Watch history groups sources, keeps distinct episodes and resumes each source at its own position', flush=True)


def desktop(page, app, upstream):
    from playwright.sync_api import expect

    page.goto('/login')
    page.get_by_label('用户名', exact=True).wait_for()
    check_identity(page, english=False)
    choose_theme(page, False, '跟随系统')
    page.emulate_media(color_scheme='dark')
    expect_theme(page, 'dark')
    page.emulate_media(color_scheme='light')
    expect_theme(page, 'light')
    light = page.locator('html').evaluate('el => getComputedStyle(el).backgroundColor')
    page.get_by_role('button', name='切换至英文', exact=True).click()
    check_identity(page, english=True)
    choose_theme(page, True, 'Dark')
    expect_theme(page, 'dark')
    page.reload()
    page.get_by_label('Username', exact=True).wait_for()
    check_identity(page, english=True)
    expect_theme(page, 'dark')
    root = page.locator('html')
    check(root.get_attribute('lang') == 'en' and root.evaluate('el => getComputedStyle(el).backgroundColor') != light,
          'language and visible theme must persist after reload')
    login(page, app, english=True)
    nav = page.get_by_role('navigation', name='Main navigation')
    assert_layout(page, nav)
    page.get_by_role('button', name='Account menu').click()
    page.get_by_role('link', name='Administration').click()
    config = page.request.get(CONFIG).json()
    config.update(upstream.config())
    check(page.request.put(CONFIG, data=config).ok, 'fixture configuration upload failed')
    page.reload()
    page.get_by_role('tab', name='Search', exact=True).click()
    page.get_by_role('spinbutton', name='Search pages per source').fill('4')
    with page.expect_response(lambda r: urlsplit(r.url).path == CONFIG and r.request.method == 'PUT') as saved:
        page.get_by_role('button', name='Save configuration').click()
    check(saved.value.ok, f'site settings PUT returned HTTP {saved.value.status}')
    config['SiteConfig']['SearchDownstreamMaxPage'] = 4
    check(page.request.get(CONFIG).json() == config, 'site form must preserve other settings')
    check(page.locator('#config-file').count() == 0, 'administration must use structured fields')
    nav.get_by_role('link', name='Library').click()
    sources = page.get_by_role('combobox', name='Video source')
    expect(sources).to_have_value('')
    cards = page.locator('a.film-card')
    for title in (TITLE, TITLE + ' Archive'):
        card = cards.filter(has=page.get_by_text(title, exact=True))
        expect(card).to_have_count(1)
        target = urlsplit(card.get_attribute('href'))
        check(target.path == '/play' and parse_qs(target.query) == {'title': [title], 'year': ['2026']},
              'default library must link to the title across all sources')
    sources.select_option('fast')
    card = cards.filter(has=page.get_by_text(TITLE, exact=True))
    expect(card).to_have_attribute('href', re.compile(r'[?&]source=fast(?:&|$)'))
    check(parse_qs(urlsplit(card.get_attribute('href')).query)['id'] == [FILM_ID], 'specific source lost the CMS ID')
    featured_titles(page)
    page.get_by_role('button', name='Movies', exact=True).click()
    browse_filters(page)
    network = page.context.new_cdp_session(page)
    network.send('Network.enable')
    network.send('Network.emulateNetworkConditions', {'offline': False, 'latency': 350,
                                                      'downloadThroughput': 125_000, 'uploadThroughput': 125_000})
    upstream.slow_started.clear()
    upstream.release_slow.clear()
    try:
        page.get_by_role('searchbox').fill(TITLE)
        page.get_by_role('button', name='Submit search').click()
        page.get_by_role('heading', name='Search results').wait_for()
        result = page.locator('.search-results').get_by_role('link').filter(has=page.get_by_text(TITLE, exact=True))
        result.wait_for(timeout=6_000)
        expect(result.get_by_text('Observatory', exact=True)).to_be_visible()
        check(upstream.slow_started.wait(2), 'search page did not query the slow CMS')
        check(not page.get_by_role('link', name=re.compile(TITLE + ' Archive')).count(),
              'slow CMS result rendered before the delayed source responded')
    finally:
        upstream.release_slow.set()
        network.send('Network.emulateNetworkConditions', {'offline': False, 'latency': 0,
                                                          'downloadThroughput': -1, 'uploadThroughput': -1})
        network.detach()
    page.get_by_role('link', name=re.compile(TITLE + ' Archive')).wait_for()
    result.click()
    page.get_by_role('heading', name=TITLE, exact=True).wait_for()
    page.get_by_role('button', name='Save', exact=True).click()
    page.get_by_role('button', name='Saved', exact=True).wait_for()
    position = play(page, 'Desktop MP4')
    check(upstream.media_requested['.mp4'].is_set(), 'MP4 fixture never requested')
    # A timeupdate can save before pause. Wait for the final position in the database.
    page.wait_for_function('''async ([key, position]) => {
        const response = await fetch('/api/playrecords');
        return (await response.json())[key]?.play_time >= Math.floor(position);
    }''', arg=[KEY, position], timeout=10_000, polling=200)
    app.stop()
    app.start()
    page.goto('/history')
    page.get_by_role('heading', name='Watch history').wait_for()
    page.get_by_role('link', name=re.compile(TITLE)).click()
    page.get_by_role('button', name='Saved', exact=True).wait_for()
    page.wait_for_function('''position => {
        const v = document.querySelector('video');
        return v && v.readyState >= 1 && Math.abs(v.currentTime - Math.floor(position)) < 1;
    }''', arg=position, timeout=10_000)
    print('PASS  Desktop language/theme, structured site settings, progressive search, favorite and resume after restart', flush=True)
    keyboard(page)
    fullscreen_title(page)
    grouped_watch_history(page)


def mobile(page, app, upstream):
    from playwright.sync_api import expect

    page.goto('/login')
    page.get_by_label('用户名', exact=True).wait_for()
    check_identity(page, english=False)
    page.get_by_role('button', name='切换至英文', exact=True).click()
    check_identity(page, english=True)
    choose_theme(page, True, 'Light')
    page.emulate_media(color_scheme='dark')
    expect_theme(page, 'light')
    page.get_by_role('button', name=re.compile('Switch to Chinese', re.IGNORECASE)).click()
    check_identity(page, english=False)
    login(page, app, english=False)
    nav = page.get_by_role('navigation', name='移动导航')
    assert_layout(page, nav)
    current = nav.locator('a[aria-current="page"]')
    page.locator('.film-card').filter(has=page.get_by_text(TITLE, exact=True)).click()
    expect(page.get_by_role('heading', name=TITLE, exact=True)).to_be_visible()
    expect(current).to_have_text('片库')
    video = page.locator('.art-video')
    page.wait_for_function('''() => {
        const video = document.querySelector('.art-video');
        return video?.readyState >= 2 && !video.seeking;
    }''')
    play(page, 'Mobile MP4', mobile=True)
    web_fullscreen = page.get_by_role('button', name='网页全屏', exact=True)
    player = page.locator('.art-media')
    for width in (320, 375, 390):
        page.set_viewport_size({'width': width, 'height': 844})
        for label in ('播放器设置', '网页全屏', '全屏'):
            button = page.get_by_role('button', name=label, exact=True)
            bounds = button.bounding_box()
            frame = player.bounding_box()
            assert bounds and frame, f'{label} missing at {width}px'
            assert bounds['width'] >= 44 and bounds['height'] >= 44
            assert frame['x'] <= bounds['x'] <= frame['x'] + frame['width'] - bounds['width'] + 1
    settings = page.get_by_role('button', name='播放器设置', exact=True)
    settings.click()
    panel = page.locator('.art-lune-panel')
    panel.get_by_role('button', name='片头片尾', exact=True).click()
    expect(panel.get_by_role('heading', name='片头片尾')).to_be_visible()
    panel.get_by_role('button', name='关闭设置').click()
    web_fullscreen.click()
    stage = page.locator('.cinema-stage[data-web-fullscreen]')
    fit = stage.get_by_role('button', name='铺满画面', exact=True)
    expect(stage.locator('.art-control-time')).to_be_visible()
    expect(video).to_have_css('object-fit', 'contain')
    position = video.evaluate('v => { window.videoBeforeRotation = v; return v.currentTime; }')
    page.set_viewport_size({'width': 844, 'height': 390})
    expect(stage).to_be_visible()
    assert stage.bounding_box() == {'x': 0, 'y': 0, 'width': 844, 'height': 390}
    assert video.evaluate('(v, position) => v === window.videoBeforeRotation && v.currentTime >= position && !v.paused', position)
    fit.press('Enter')
    expect(video).to_have_css('object-fit', 'cover')
    expect(fit).to_have_attribute('aria-pressed', 'true')
    page.set_viewport_size({'width': 390, 'height': 844})
    assert_layout(page, stage)
    expect(video).to_have_css('object-fit', 'cover')
    fit.press('Enter')
    expect(video).to_have_css('object-fit', 'contain')
    web_fullscreen.press('Escape')
    expect(stage).to_have_count(0)
    print('PASS  Mobile fullscreen follows rotation without replacing playback, and fill toggles in both orientations', flush=True)
    current.click()
    expect(page.get_by_role('heading', name='片库', exact=True)).to_be_visible()
    print('PASS  Mobile Library selection through playback and return via the selected tab', flush=True)
    nav.get_by_role('link', name='收藏').click()
    expect(current).to_have_text('收藏')
    page.get_by_role('heading', name='我的收藏').wait_for()
    page.get_by_role('link', name=re.compile(TITLE)).wait_for()
    nav.get_by_role('link', name='直播').click()
    page.get_by_role('heading', name='电视直播').wait_for()
    page.get_by_role('button', name='Lune One Local', exact=True).click()
    page.get_by_role('heading', name='Lune One').wait_for()
    play(page, 'Mobile HLS via M3U channel', mobile=True)
    check(all(upstream.media_requested[ext].is_set() for ext in ('.m3u8', '.ts')),
          'expected requests for the HLS manifest and a transport stream segment')


def run(args, playwright):
    with setup(args.binary) as (app, upstream):
        app.stop()
        app.env.update(HTTPS_PROXY=upstream.origin, HTTP_PROXY=upstream.origin, NO_PROXY='127.0.0.1,localhost')
        app.start()
        app.login().close()
        config = app.client.json(CONFIG)
        config['DoubanConfig'] = {'enabled': False}
        app.client.json(CONFIG, method='PUT', data=config)
        generate_media(upstream.media_dir)
        browser = playwright.chromium.launch(executable_path=args.chromium)
        try:
            for scenario, viewport, touch in [(desktop, (1280, 800), False), (mobile, (390, 844), True)]:
                context = browser.new_context(base_url=app.client.origin, locale='zh-CN', color_scheme='light',
                                              viewport={'width': viewport[0], 'height': viewport[1]},
                                              is_mobile=touch, has_touch=touch)
                errors = []
                allowed = {urlsplit(app.client.origin).netloc, urlsplit(upstream.origin).netloc}

                def local_only(route):
                    if urlsplit(route.request.url).netloc in allowed:
                        route.continue_()
                    else:
                        errors.append('unexpected external request: ' + urlsplit(route.request.url).netloc)
                        route.abort()

                try:
                    context.route(re.compile(r'^https?://'), local_only)
                    page = context.new_page()
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    page.set_default_timeout(10_000)
                    scenario(page, app, upstream)
                    check(not errors, f'{scenario.__name__}: {errors}')
                finally:
                    context.close()
        finally:
            browser.close()


if __name__ == '__main__':
    args = arguments(__doc__, browser=True)
    try:
        from playwright.sync_api import sync_playwright
    except ModuleNotFoundError:
        sys.exit('Browser smoke requires Python Playwright. Install playwright in your test environment.')
    with sync_playwright() as driver:
        run(args, driver)
