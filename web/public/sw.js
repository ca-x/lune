/* Only anonymously fetchable build output belongs in Cache Storage. */
const SHELL = 'lune-pwa-shell-v5';
const PREVIOUS_SHELLS = ['lune-pwa-shell-v4', 'lune-pwa-shell-v3', 'lune-pwa-shell-v2', 'lune-pwa-shell-v1'];
const ASSETS = 'lune-pwa-assets-v1';
const INSTALL = 'lune-pwa-install-v1';
const INDEX = '/index.html';
const bundlePath = /^\/assets\/[\w.-]+-[\w-]{8}\.(js|css)$/;
const manifests = ['/manifest.webmanifest', '/manifest-en.webmanifest'];
const publicFiles = new Map([
  ['/earthrise.webp', /^image\/webp$/],
  ...manifests.map(path => [path, /^application\/(manifest\+json|json)$/]),
  ...['64', '180', '192', '512'].map(size => [`/icon-${size}.png`, /^image\/png$/]),
]);
const pages = new Set([
  '/', '/index.html', '/login', '/register', '/source-browser', '/search', '/play',
  '/favorites', '/history', '/play-stats', '/live', '/douban', '/discover', '/watch-room',
  '/emby', '/tvbox', '/plugins', '/admin', '/nas', '/resources', '/downloads', '/magnet',
]);

function mimeFor(path) {
  if (bundlePath.test(path)) return path.endsWith('.js') ? /^(application|text)\/(java|ecma)script$/ : /^text\/css$/;
  return publicFiles.get(path);
}
function publicResponse(response, path, mime) {
  const headers = response.headers;
  return response.status === 200 && response.type === 'basic' && !response.redirected &&
    response.url === self.location.origin + path && mime.test((headers.get('content-type') || '').split(';')[0].trim()) &&
    !/\b(private|no-store)\b/i.test(headers.get('cache-control') || '') &&
    !/(?:^|,)\s*(?:authorization|cookie|\*)\s*(?:,|$)/i.test(headers.get('vary') || '');
}
function anonymous(path, cache) {
  return fetch(path, { credentials: 'omit', mode: 'same-origin', redirect: 'error', referrerPolicy: 'no-referrer', cache });
}
function corePaths(html) {
  const paths = new Set();
  // Read the script and stylesheet tags emitted by Vite, never URLs in page content.
  for (const [tag] of html.matchAll(/<(?:script|link)\b[^>]*>/gi)) {
    const path = tag.match(/\b(?:src|href)=["']([^"']+)["']/i)?.[1];
    if (path && bundlePath.test(path)) paths.add(path);
  }
  return [...paths];
}

let refreshing;
function refreshShell() {
  if (!refreshing) refreshing = installShell().finally(() => { refreshing = undefined; });
  return refreshing;
}
async function installShell() {
  const shell = await caches.open(SHELL);
  const response = await anonymous(INDEX, 'no-store');
  if (!publicResponse(response, INDEX, /^text\/html$/)) throw Error('Public shell unavailable');
  const html = await response.clone().text();
  if (!html.includes('id="lune-offline"')) throw Error('Expected Lune shell');
  const core = corePaths(html);
  if (core.length > 16 || !core.some(path => path.endsWith('.js'))) throw Error('Expected production entry');
  core.push('/icon-64.png', '/earthrise.webp');
  const previous = await shell.match(INDEX);
  const previousHtml = previous && await previous.text();
  for (const path of core) {
    if (await shell.match(path)) continue;
    const asset = await anonymous(path, 'default');
    if (!publicResponse(asset, path, mimeFor(path))) throw Error('Incomplete build');
    await shell.put(path, asset);
  }
  // Publish HTML only after all its startup assets exist. Keep the prior entry for open tabs.
  if (previousHtml !== html) {
    let priorCore = corePaths(previousHtml || '');
    if (!previous) {
      // Keep a still-open tab's previous entry without allowing its worker to change our HTML.
      for (const cacheName of PREVIOUS_SHELLS) {
        const legacy = await caches.match(INDEX, { cacheName });
        if (!legacy) continue;
        priorCore = corePaths(await legacy.text());
        for (const path of priorCore.filter(path => !core.includes(path))) {
          const asset = await caches.match(path, { cacheName });
          if (asset && publicResponse(asset, path, mimeFor(path))) await shell.put(path, asset);
        }
        break;
      }
    }
    await shell.put(INDEX, response);
    const keep = new Set([INDEX, ...core, ...priorCore]);
    for (const request of await shell.keys()) {
      if (!keep.has(new URL(request.url).pathname)) await shell.delete(request);
    }
  }
}

const pending = new Map();
async function warmAsset(path) {
  if (await (await caches.open(SHELL)).match(path)) return;
  const cache = await caches.open(ASSETS);
  if (await cache.match(path)) return;
  if (!pending.has(path)) {
    pending.set(path, (async () => {
      const response = await anonymous(path, 'default');
      if (publicResponse(response, path, mimeFor(path))) await cache.put(path, response);
    })().finally(() => pending.delete(path)));
  }
  await pending.get(path);
}
async function trimAssets() {
  const cache = await caches.open(ASSETS);
  const keys = await cache.keys();
  await Promise.all(keys.slice(0, Math.max(0, keys.length - 80)).map(key => cache.delete(key)));
}
async function installManifests() {
  // Earlier workers may still be trimming their shell during an upgrade.
  // Publish the localized install metadata independently of those shell entries.
  const cache = await caches.open(INSTALL);
  await Promise.all(manifests.map(async path => {
    const response = await anonymous(path, 'no-cache');
    if (!publicResponse(response, path, mimeFor(path))) throw Error('Public manifest unavailable');
    await cache.put(path, response);
  }));
}
self.addEventListener('install', event => {
  event.waitUntil(Promise.all([refreshShell(), installManifests()]).then(() => self.skipWaiting()));
});
self.addEventListener('activate', event => {
  event.waitUntil(self.clients.claim().then(() => Promise.all(PREVIOUS_SHELLS.map(name => caches.delete(name)))));
});
self.addEventListener('message', event => {
  if (event.origin !== self.location.origin || event.data?.type !== 'warm' || !Array.isArray(event.data.paths)) return;
  const paths = [...new Set(event.data.paths.slice(0, 32).filter(p => typeof p === 'string' && bundlePath.test(p)))];
  event.waitUntil((async () => {
    if (event.data.refresh === true) await refreshShell();
    // First-session chunks may already be in the HTTP cache. Bound parallel transfers on slow links.
    for (let i = 0; i < paths.length; i += 3) await Promise.allSettled(paths.slice(i, i + 3).map(warmAsset));
    await trimAssets();
  })().catch(() => {}));
});

async function publicFile(request, path) {
  const cacheName = manifests.includes(path) ? INSTALL : (path === '/icon-64.png' || path === '/earthrise.webp') ? SHELL : ASSETS;
  // Manifest and icon names are stable across releases. Revalidate their content on use.
  try {
    const response = await anonymous(path, 'no-cache');
    if (!publicResponse(response, path, mimeFor(path))) return fetch(request);
    try {
      const cache = await caches.open(cacheName);
      await cache.put(path, response.clone());
    } catch { /* Still return the online response when storage is unavailable. */ }
    return response;
  } catch {
    const cached = await (await caches.open(cacheName)).match(path);
    return cached || fetch(request);
  }
}
async function asset(request, path) {
  try {
    const shell = await caches.open(SHELL);
    const cache = await caches.open(ASSETS);
    const cached = await shell.match(path) || await cache.match(path);
    if (cached) return cached;
    const response = await anonymous(path, 'default');
    if (publicResponse(response, path, mimeFor(path))) {
      try { await cache.put(path, response.clone()); await trimAssets(); } catch { /* Storage may be full. */ }
      return response;
    }
  } catch { /* Storage and anonymous requests can be unavailable behind a login proxy. */ }
  return fetch(request);
}
async function navigate(request) {
  let cached;
  try { cached = await (await caches.open(SHELL)).match(INDEX); } catch { /* Use the network. */ }
  if (!cached) return fetch(request);
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 4000);
  try {
    const live = await fetch(request, { signal: controller.signal });
    if (![502, 503, 504].includes(live.status)) return live;
  } catch { /* Use the last complete public shell. */ }
  finally { clearTimeout(timer); }
  const html = (await cached.text()).replace('<html ', '<html data-lune-offline ');
  const headers = new Headers(cached.headers);
  for (const key of ['content-encoding', 'content-length', 'etag']) headers.delete(key);
  headers.set('cache-control', 'no-store');
  return new Response(html, { headers });
}
self.addEventListener('fetch', event => {
  const request = event.request;
  if (request.method !== 'GET' || request.cache === 'no-store' || request.headers.has('range') || request.headers.has('authorization')) return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (request.mode === 'navigate') {
    if (pages.has(url.pathname)) event.respondWith(navigate(request));
  } else if (!url.search && !url.hash && mimeFor(url.pathname)) {
    event.respondWith(publicFiles.has(url.pathname) ? publicFile(request, url.pathname) : asset(request, url.pathname));
  }
});
