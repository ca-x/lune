//! Derived upstream bytes are shared only after the caller's current source policy is checked.
use super::{
    Catalog, Duration, Failure, Result, Source, StatusCode, TIMEOUT, UPSTREAM, Url, http_failure,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Instant,
};
use tokio::sync::watch;

const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
const CACHE_LIMIT: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CacheKind {
    Vod,
    Search,
    Live,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    configured: Url,
    target: Url,
    ua: String,
    ttl: Duration,
    kind: CacheKind,
}
struct Entry {
    key: Key,
    at: Instant,
    document: Document,
}
// A redirected document carries its response URL even on cache hits or shared reads.
#[derive(Clone, Debug)]
pub(super) struct Document {
    pub(super) url: Url,
    pub(super) bytes: Arc<[u8]>,
}
type Outcome = Result<Document>;

#[derive(Default)]
pub(super) struct CatalogCache {
    entries: VecDeque<Entry>,
    pending: HashMap<Key, watch::Receiver<Option<Outcome>>>,
    size: usize,
}
impl CatalogCache {
    fn insert(&mut self, key: Key, document: Document) {
        self.retain(|entry| entry.key != key);
        self.size += document.bytes.len();
        self.entries.push_back(Entry {
            key,
            at: Instant::now(),
            document,
        });
        while self.size > CACHE_LIMIT || self.entries.len() > MAX_ENTRIES {
            if let Some(old) = self.entries.pop_front() {
                self.size -= old.document.bytes.len();
            }
        }
    }
    fn retain(&mut self, keep: impl FnMut(&Entry) -> bool) -> usize {
        let before = self.entries.len();
        self.entries.retain(keep);
        self.size = self.entries.iter().map(|e| e.document.bytes.len()).sum();
        before - self.entries.len()
    }
    pub(super) fn discard(&mut self, body: &Arc<[u8]>) {
        self.retain(|e| !Arc::ptr_eq(&e.document.bytes, body));
    }
    pub(super) fn remove_expired(&mut self) -> usize {
        self.retain(|e| e.at.elapsed() < e.key.ttl)
    }
    pub(super) fn clear(&mut self, kind: Option<CacheKind>) -> usize {
        // Detach pending readers in the same critical section. An old worker can deliver
        // to its original callers, but cannot publish or replace a newer generation.
        let matches = |key: &Key| kind.is_none_or(|kind| kind == key.kind);
        self.pending.retain(|key, _| !matches(key));
        self.retain(|entry| !matches(&entry.key))
    }
    pub(super) fn stats(&self) -> Value {
        let count = |kind| self.entries.iter().filter(|e| e.key.kind == kind).count();
        json!({"total":self.entries.len(), "bytes":self.size, "maxBytes":CACHE_LIMIT,
            "search":count(CacheKind::Search), "live":count(CacheKind::Live), "vod":count(CacheKind::Vod),
            "expired":self.entries.iter().filter(|e| e.at.elapsed() >= e.key.ttl).count()})
    }
}
impl Catalog {
    pub(super) async fn fetch(
        &self,
        source: &Source,
        target: Url,
        ttl: Duration,
        kind: CacheKind,
    ) -> Result<Arc<[u8]>> {
        Ok(self
            .fetch_from(source, &target, &target, ttl, kind)
            .await?
            .bytes)
    }
    pub(super) async fn fetch_from(
        &self,
        source: &Source,
        configured: &Url,
        target: &Url,
        ttl: Duration,
        kind: CacheKind,
    ) -> Outcome {
        let key = Key {
            source: source.key.clone(),
            configured: configured.clone(),
            target: target.clone(),
            ua: source.ua.clone(),
            ttl,
            kind,
        };
        let mut rx = {
            let mut cache = self.cache.lock().await;
            if let Some(entry) = cache
                .entries
                .iter()
                .rev()
                .find(|e| e.key == key && e.at.elapsed() < ttl)
            {
                self.metrics.cache_read(target, false);
                return Ok(entry.document.clone());
            }
            if let Some(rx) = cache.pending.get(&key).filter(|r| r.has_changed().is_ok()) {
                self.metrics.cache_read(target, true);
                rx.clone()
            } else {
                let permit = self
                    .request_budget
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Failure(StatusCode::SERVICE_UNAVAILABLE, "资源站请求繁忙"))?;
                cache.pending.retain(|_, rx| rx.has_changed().is_ok());
                let (tx, rx) = watch::channel(None);
                cache.pending.insert(key.clone(), rx.clone());
                let catalog = self.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    catalog.fill(key, tx).await;
                });
                rx
            }
        };
        rx.changed().await.map_err(|_| UPSTREAM)?;
        rx.borrow().clone().unwrap_or(Err(UPSTREAM))
    }
    async fn fill(self, key: Key, tx: watch::Sender<Option<Outcome>>) {
        let result = tokio::time::timeout(Duration::from_secs(10), self.download(&key))
            .await
            .unwrap_or(Err(TIMEOUT));
        let mut cache = self.cache.lock().await;
        if cache
            .pending
            .get(&key)
            .is_some_and(|current| current.same_channel(&tx.subscribe()))
        {
            cache.pending.remove(&key);
            if !key.ttl.is_zero()
                && let Ok(body) = &result
            {
                cache.insert(key, body.clone());
            }
        }
        tx.send_replace(Some(result));
    }
    async fn download(&self, key: &Key) -> Outcome {
        let _permit = self.slots.acquire().await.map_err(|_| UPSTREAM)?;
        let mut measured = self.metrics.upstream(&key.target);
        let (url, response) = self
            .relay
            .response(
                &key.configured,
                &key.ua,
                key.target.clone(),
                &axum::http::HeaderMap::new(),
            )
            .await?;
        let mut response = response.error_for_status().map_err(http_failure)?;
        if response
            .content_length()
            .is_some_and(|len| len > RESPONSE_LIMIT as u64)
        {
            return Err(UPSTREAM);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(http_failure)? {
            measured.bytes += chunk.len() as u64;
            if data.len() + chunk.len() > RESPONSE_LIMIT {
                return Err(UPSTREAM);
            }
            data.extend_from_slice(&chunk);
        }
        measured.ok = true;
        Ok(Document {
            url,
            bytes: data.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::HeaderMap, routing::get};
    use futures_util::poll;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    async fn server(router: Router) -> (Url, tokio::task::JoinHandle<()>) {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/feed", socket.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        (url, task)
    }

    #[tokio::test]
    async fn concurrent_misses_share_work_across_cancellation_and_clear_rejects_old_fill() {
        let hits = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let release_new = Arc::new(Notify::new());
        let handler = {
            let (hits, started, release) = (hits.clone(), started.clone(), release.clone());
            let release_new = release_new.clone();
            move || {
                let ordinal = hits.fetch_add(1, Ordering::SeqCst) + 1;
                let (started, release) = (started.clone(), release.clone());
                let release_new = release_new.clone();
                async move {
                    if ordinal == 1 {
                        started.notify_one();
                        release.notified().await;
                    } else if ordinal == 3 {
                        started.notify_one();
                        release_new.notified().await;
                    }
                    format!("revision-{ordinal}")
                }
            }
        };
        let (target, server) = server(Router::new().route("/feed", get(handler))).await;
        let catalog = Catalog::default();
        let site = Source::default();
        let fetch = || {
            catalog.fetch(
                &site,
                target.clone(),
                Duration::from_secs(60),
                CacheKind::Live,
            )
        };
        let mut first = Box::pin(fetch());
        assert!(poll!(&mut first).is_pending());
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        let mut readers = (0..12).map(|_| Box::pin(fetch())).collect::<Vec<_>>();
        for reader in &mut readers {
            assert!(poll!(reader).is_pending());
        }
        drop(first);
        drop(readers.pop());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // A different category is independent of the active live request.
        let vod = catalog
            .fetch(
                &site,
                target.clone(),
                Duration::from_secs(60),
                CacheKind::Vod,
            )
            .await
            .unwrap();
        assert_eq!(&*vod, b"revision-2");
        assert_eq!(catalog.cache.lock().await.clear(Some(CacheKind::Live)), 0);
        let mut fresh = Box::pin(fetch());
        assert!(poll!(&mut fresh).is_pending());
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        release.notify_one();
        for reader in readers {
            let original = tokio::time::timeout(Duration::from_secs(2), reader)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&*original, b"revision-1");
        }
        // Finishing the old read while the replacement is pending must keep the new coordination intact.
        let mut after_old = Box::pin(fetch());
        assert!(poll!(&mut after_old).is_pending());
        release_new.notify_one();
        for reader in [fresh, after_old] {
            assert_eq!(&*reader.await.unwrap(), b"revision-3");
        }
        assert_eq!(&*fetch().await.unwrap(), b"revision-3");
        let stats = catalog.cache.lock().await.stats();
        assert_eq!(stats["vod"], 1);
        assert_eq!(stats["live"], 1);
        assert_eq!(stats["bytes"], 20);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        let measured = &catalog.metrics.snapshot()["upstreams"][target.host_str().unwrap()];
        assert_eq!(measured["ok"], 3);
        assert_eq!(measured["cacheHits"], 1);
        assert_eq!(measured["joined"], 13);
        assert_eq!(measured["bytes"], 30);
        server.abort();
    }

    #[tokio::test]
    async fn upstream_failure_wakes_every_waiter_and_next_request_retries() {
        let hits = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let handler = {
            let (hits, release) = (hits.clone(), release.clone());
            move || {
                let ordinal = hits.fetch_add(1, Ordering::SeqCst);
                let release = release.clone();
                async move {
                    if ordinal == 0 {
                        release.notified().await;
                        (StatusCode::SERVICE_UNAVAILABLE, "offline")
                    } else {
                        (StatusCode::OK, "ready")
                    }
                }
            }
        };
        let (target, server) = server(Router::new().route("/feed", get(handler))).await;
        let catalog = Catalog::default();
        let site = Source::default();
        let fetch = || {
            catalog.fetch(
                &site,
                target.clone(),
                Duration::from_secs(60),
                CacheKind::Vod,
            )
        };
        let mut readers = (0..8).map(|_| Box::pin(fetch())).collect::<Vec<_>>();
        for reader in &mut readers {
            assert!(poll!(reader).is_pending());
        }
        release.notify_one();
        for reader in readers {
            assert!(
                tokio::time::timeout(Duration::from_secs(2), reader)
                    .await
                    .unwrap()
                    .is_err()
            );
        }
        assert_eq!(catalog.cache.lock().await.stats()["total"], 0);
        assert_eq!(&*fetch().await.unwrap(), b"ready");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn independent_source_ua_url_kind_ttl_and_expiration_observe_origin_responses() {
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let handler = move |headers: HeaderMap| {
            let n = count.fetch_add(1, Ordering::SeqCst) + 1;
            async move { format!("{}-{n}", headers["user-agent"].to_str().unwrap()) }
        };
        let (url, server) = server(Router::new().route("/feed", get(handler))).await;
        let catalog = Catalog::default();
        let a = Source {
            key: "a".into(),
            ua: "test-a".into(),
            ..Default::default()
        };
        let b = Source {
            key: "b".into(),
            ..a.clone()
        };
        let alt = Source {
            ua: "test-b".into(),
            ..a.clone()
        };
        let variant = {
            let mut u = url.clone();
            u.set_query(Some("edition=2"));
            u
        };
        let minute = Duration::from_secs(60);
        let alternatives = [
            (&a, &url, &url, minute, CacheKind::Live, "test-a-1"),
            (&a, &url, &url, minute, CacheKind::Live, "test-a-1"),
            (&b, &url, &url, minute, CacheKind::Live, "test-a-2"),
            (&alt, &url, &url, minute, CacheKind::Live, "test-b-3"),
            (&a, &url, &variant, minute, CacheKind::Live, "test-a-4"),
            (&a, &variant, &url, minute, CacheKind::Live, "test-a-5"),
            (&a, &url, &url, minute, CacheKind::Search, "test-a-6"),
            (
                &a,
                &url,
                &url,
                Duration::from_secs(30),
                CacheKind::Live,
                "test-a-7",
            ),
            (&a, &url, &url, Duration::ZERO, CacheKind::Live, "test-a-8"),
            (&a, &url, &url, Duration::ZERO, CacheKind::Live, "test-a-9"),
        ];
        for (site, configured, target, ttl, kind, expected) in alternatives {
            let body = catalog
                .fetch_from(site, configured, target, ttl, kind)
                .await
                .unwrap();
            assert_eq!(&*body.bytes, expected.as_bytes());
        }
        // Model elapsed cache time deterministically without sleeping.
        let mut cache = catalog.cache.lock().await;
        for entry in &mut cache.entries {
            entry.at -= Duration::from_secs(70);
        }
        assert_eq!(cache.stats()["expired"], 7);
        drop(cache);
        assert_eq!(
            &*catalog
                .fetch(&a, url, minute, CacheKind::Live)
                .await
                .unwrap(),
            b"test-a-10"
        );
        let mut cache = catalog.cache.lock().await;
        assert_eq!(cache.remove_expired(), 6);
        assert_eq!(cache.stats()["total"], 1);
        server.abort();
    }
}
