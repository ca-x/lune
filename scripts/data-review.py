#!/usr/bin/env python3
"""Check authoritative state, conditional writes and crash recovery on a disposable SQLite database."""

from concurrent.futures import ThreadPoolExecutor
import copy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

sys.dont_write_bytecode = True
from smoke import CONFIG, HOST, arguments, check, setup


def conditional_save(app):
    with app.client.open(CONFIG) as response:
        tag, original = response.headers['ETag'], json.load(response)
    cookie = '; '.join(f'{c.name}={c.value}' for c in app.client.cookies)
    ready = threading.Barrier(2)
    def write(label):
        draft = dict(original, SiteConfig=dict(original['SiteConfig'], SiteName=label))
        req = Request(app.client.origin + CONFIG, method='PUT', data=json.dumps(draft).encode(),
                      headers={'Content-Type': 'application/json', 'Cookie': cookie, 'If-Match': tag})
        ready.wait(timeout=10)
        try:
            with urlopen(req, timeout=12) as res:
                return res.status, label
        except HTTPError as err:
            return err.code, label
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = sorted(pool.map(write, ['Cinema A', 'Cinema B']))
    check([r[0] for r in results] == [200, 412], str(results))
    check(app.client.json(CONFIG)['SiteConfig']['SiteName'] == results[0][1], 'winning edit was lost')
    print('PASS  Two editors sharing a revision produced one commit and one HTTP 412')


def crash(app):
    expected = {}
    for n in range(12):
        key = f'local+{n}'
        row = dict(title=f'Archive {n}', source_name='Local', index=n+1, play_time=11*n, total_time=180)
        app.client.json('/api/playrecords', method='POST', data={'key':key, 'record':row})
        expected[key] = row
    app.process.kill()
    app.process.wait(timeout=5)
    path = app.cwd.parent / 'lune.sqlite3'
    with sqlite3.connect(f'file:{path}?mode=ro', uri=True) as db:
        check(db.execute('PRAGMA quick_check').fetchone() == ('ok',), 'database integrity')
        check(db.execute('PRAGMA journal_mode').fetchone() == ('wal',), 'WAL expected')
        check(not db.execute('PRAGMA foreign_key_check').fetchall(), 'orphaned references')
        rows = dict(db.execute("SELECT key, value FROM library_entries WHERE username=? AND kind='record'",(app.owner,)))
        check(rows.keys() == expected.keys(), 'missing/extra keys in recovered database')
        for key, row in expected.items():
            stored = json.loads(rows[key]); check(all(stored[k] == v for k,v in row.items()), key)
    app.start()
    seen = app.client.json('/api/playrecords')
    check(all(all(seen[key][k] == v for k, v in row.items()) for key,row in expected.items()), 'restart reads differ')
    print('PASS  SIGKILL after 12 acknowledged writes, independent SQL key/value and API readback match')


def verify_subscription(app):
    started, release = threading.Event(), threading.Event()
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            started.set(); release.wait(timeout=8)
            body = json.dumps({'api_site':{'remote':{'name':'Remote','api':'https://example.org/cms'}},
                               'SiteConfig':{'SiteName':'external'}, 'UserConfig':{'AllowRegister':False}}).encode()
            self.send_response(200); self.send_header('Content-Length',str(len(body))); self.end_headers(); self.wfile.write(body)
        def log_message(self, *_): pass
    with ThreadingHTTPServer((HOST,0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
        try:
            before = app.client.json(CONFIG)
            before['ConfigSubscribtion'] = {'URL':f'http://{HOST}:{server.server_port}/feed', 'AutoUpdate':True}
            app.client.json(CONFIG, method='PUT', data=before)
            app.stop(); app.start()
            check(started.wait(5), 'automatic refresh never started')
            draft = copy.deepcopy(before); draft['api_site'] = {'manual': {'name':'Edited during refresh','api':'https://example.org/second'}}
            app.client.json(CONFIG, method='PUT', data=draft); release.set()
            # A fresh boot is the next independent, eligible refresh. Check the blocked result first.
            time.sleep(.3)
            check(app.client.json(CONFIG) == draft, 'in-flight response overwrote manual edit')
            app.stop(); app.start()
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                seen = app.client.json(CONFIG)
                if seen['ConfigSubscribtion'].get('LastCheck'): break
                time.sleep(.05)
            check(set(seen['api_site']) == {'manual','remote'}, 'eligible refresh did not merge media')
            check(seen['SiteConfig'] == draft['SiteConfig'] and seen['UserConfig'] == draft['UserConfig'], 'unexpected policy change')
        finally:
            release.set(); server.shutdown(); thread.join()
    print('PASS  Delayed subscription respected a concurrent edit, next refresh merged only media')


if __name__ == '__main__':
    with setup(arguments(__doc__).binary) as (app, _):
        app.login().close()
        conditional_save(app)
        crash(app)
        verify_subscription(app)
