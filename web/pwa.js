import { localizedSiteName } from './src/messages';

// App publishes the resolved public site name in application-name. Remember only
// that label for the generic offline shell; the brand manifest keeps one app ID.
const root = document.documentElement;
const offline = root.hasAttribute('data-lune-offline');
const brandKey = 'lune.installSiteName';
function nameMeta(key) {
  let meta = document.head.querySelector(`meta[name="${key}"]`);
  if (!meta) {
    meta = document.createElement('meta');
    meta.name = key;
    document.head.append(meta);
  }
  return meta;
}
const appName = nameMeta('application-name');
const appleName = nameMeta('apple-mobile-web-app-title');
const customName = value => localizedSiteName(value, 'zh') === '月白' ? '' : value;
function savedSiteName() {
  try { return localStorage.getItem(brandKey) || ''; } catch { return ''; }
}
function syncInstallName() {
  const chinese = root.lang.toLowerCase().split('-')[0] === 'zh';
  const name = localizedSiteName(appName.content, chinese ? 'zh' : 'en');
  if (appName.content !== name) appName.content = name;
  if (!customName(appleName.content) && appleName.content !== name) appleName.content = name;
  if (!customName(document.title) && document.title !== name) document.title = name;
  const manifest = document.head.querySelector('link[rel="manifest"]');
  const href = chinese ? '/manifest.webmanifest' : '/manifest-en.webmanifest';
  if (manifest && manifest.getAttribute('href') !== href) manifest.href = href;
}
// The public config can arrive after the first paint or fail on a weak link.
// Start with the last published name until App receives its next config.
if (!customName(appName.content)) appName.content = customName(appleName.content) || savedSiteName();
syncInstallName();
new MutationObserver(() => {
  if (!offline) {
    const name = customName(appName.content);
    try {
      if (name) localStorage.setItem(brandKey, name);
      else localStorage.removeItem(brandKey);
    } catch { /* Storage is optional. */ }
  }
  syncInstallName();
}).observe(appName, { attributes: true, attributeFilter: ['content'] });
new MutationObserver(syncInstallName).observe(root, { attributes: true, attributeFilter: ['lang'] });

// Development serves source modules. Only production output has immutable entry URLs.
if (import.meta.env.PROD && window.isSecureContext && 'serviceWorker' in navigator) {
  if (document.documentElement.hasAttribute('data-lune-offline')) {
    window.addEventListener('online', () => location.reload(), { once: true });
  } else {
    const firstVisit = !navigator.serviceWorker.controller;
    let controlTime = Infinity;
    if (firstVisit) navigator.serviceWorker.addEventListener('controllerchange', () => {
      controlTime = performance.now();
    }, { once: true });

    navigator.serviceWorker.register('/sw.js?locale=2', { scope: '/', updateViaCache: 'none' })
      .then(() => navigator.serviceWorker.ready)
      .then((registration) => {
        const sent = new Set();
        const warm = (entries, refresh = false) => {
          const paths = [];
          for (const entry of entries) {
            if (entry.startTime > controlTime || sent.size >= 32) continue;
            const url = new URL(entry.name, location.origin);
            if (url.origin !== location.origin || url.search || url.hash || sent.has(url.pathname)) continue;
            if (/^\/assets\/[\w.-]+-[\w-]{8}\.(js|css)$/.test(url.pathname)) {
              sent.add(url.pathname);
              paths.push(url.pathname);
            }
          }
          if (refresh || paths.length) registration.active?.postMessage({ type: 'warm', paths, refresh });
        };
        // On a slow link a route chunk can start before clients.claim() and finish after load.
        // Send only public build paths, including those late completions.
        warm(performance.getEntriesByType('resource'), true);
        if (firstVisit && 'PerformanceObserver' in window) {
          const observer = new PerformanceObserver((list) => warm(list.getEntries()));
          observer.observe({ type: 'resource', buffered: true });
          window.addEventListener('pagehide', () => observer.disconnect(), { once: true });
        } else if (firstVisit && document.readyState !== 'complete') {
          window.addEventListener('load', () => warm(performance.getEntriesByType('resource')), { once: true });
        }
      })
      .catch(() => { /* The online client also runs when offline storage is unavailable. */ });
  }
}
