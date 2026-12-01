#!/usr/bin/env python3
"""Check local observability against known upstream, HTTP range and compressed response bytes.

    python3 scripts/metrics-smoke.py target/release/lune
"""
import json
import secrets
import sys
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
from smoke import CONFIG, FILM_ID, Client, arguments, check, setup


METRICS = '/api/admin/performance'


def run(binary):
    with setup(binary) as (app, upstream):
        client = app.client
        client.open(METRICS, status=401).close()
        app.login().close()
        viewer = Client(client.origin)
        name = 'metrics_viewer'
        secret = secrets.token_urlsafe(24)
        viewer.json('/api/register', method='POST', data={'username':name,'password':secret,'confirmPassword':secret})
        viewer.open(METRICS, status=403).close()
        client.json('/api/admin/user', method='POST', data={'action':'setAdmin','targetUsername':name})
        viewer.json('/api/login', method='POST', data={'username':name,'password':secret})
        check(viewer.json(METRICS)['ok'], 'administrator must be able to read metrics')
        config = upstream.config()
        config['cache_time'] = 600
        client.json(CONFIG, method='PUT', data=config)
        film = bytes(range(256)) * 400
        (upstream.media_dir / 'film.mp4').write_bytes(film)
        before = client.json(METRICS)['data']
        detail = f'/api/detail?source=fast&id={FILM_ID}&test=private-query'
        playback = client.json(detail)['playback_urls'][0]
        client.json(detail)
        client.open(f'/api/detail?source=broken&id={FILM_ID}', status=502).close()
        with client.open(playback, headers={'Range':'bytes=123-7123'}, status=206) as stream:
            content = stream.read()
            check(content == film[123:7124], 'upstream range content differs')
        with client.open('/', headers={'Accept-Encoding':'gzip'}) as web:
            check(web.headers.get('Content-Encoding') == 'gzip', 'expected compressed web response')
            compressed_bytes = len(web.read())
        with client.open('/', method='HEAD') as web:
            check(not web.read(), 'HEAD response must have no body')
        after = client.json(METRICS)['data']
        def increase(group, key):
            return after['routes'][group][key] - before['routes'].get(group, {}).get(key,0)
        check(increase('media','requests') == 1 and increase('media','bytes') == len(content), 'stream total differs from body read')
        check(increase('web','bytes') == compressed_bytes, 'HTTP body count differs from compressed bytes on wire')
        host = urlsplit(upstream.origin).hostname
        reads = after['upstreams'][host]
        check(reads['ok'] == reads['failed'] == reads['cacheHits'] == 1, 'wrong upstream success, failure or cache reads')
        check(reads['bytes'] > 0 and after['http']['statuses'][4] >= 1 and after['http']['statuses'][3] >= 2, 'expected actual statuses and catalog bytes')
        view = json.dumps(after)
        check('private-query' not in view and playback.split('/')[4] not in view and name not in view, 'raw URL, user, or grant visible in metrics')
        app.stop(); app.start()
        reset = client.json(METRICS)['data']
        check(not reset['upstreams'] and 'media' not in reset['routes'], 'restart should reset local metrics')
        print(f'PASS  guest/viewer/admin access, 206 body {len(content)} B, compressed web body {compressed_bytes} B, HEAD 0 B, upstream success/failure/cache, privacy and restart')


if __name__ == '__main__':
    run(arguments(__doc__).binary)
