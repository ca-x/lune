use std::time::{Duration, Instant};

use axum::{body::Bytes, http::StatusCode};
use moka::{future::Cache, ops::compute::Op};
use sha2::{Digest, Sha256};
use url::Url;

use super::{Error, Result, Route};

const LIST_FRESH: Duration = Duration::from_secs(30 * 60);
const REUSE_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);
const STALE_RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct CacheKey {
    route: Route,
    destination: Url,
    credential: [u8; 32],
}

impl CacheKey {
    pub(super) fn new((route, destination): &(Route, Url), cookie: &str) -> Self {
        Self {
            route: *route,
            destination: destination.clone(),
            credential: Sha256::digest(cookie).into(),
        }
    }

    fn weight(&self) -> u32 {
        256 + self.destination.as_str().len() as u32
    }
}

#[derive(Clone)]
struct ListPage {
    bytes: Bytes,
    expires_at: Instant,
    refresh_at: Instant,
}

#[derive(Clone)]
pub(super) struct Poster {
    pub(super) bytes: Bytes,
    pub(super) mime: &'static str,
    pub(super) tag: String,
}

#[derive(Clone)]
pub(in crate::discovery) struct DoubanCache {
    lists: Cache<CacheKey, ListPage>,
    posters: Cache<CacheKey, Poster>,
}

impl Default for DoubanCache {
    fn default() -> Self {
        Self {
            lists: Cache::builder()
                .max_capacity(16 * 1024 * 1024)
                .weigher(|key: &CacheKey, value: &ListPage| key.weight() + value.bytes.len() as u32)
                .time_to_live(REUSE_LIMIT)
                .build(),
            posters: Cache::builder()
                .max_capacity(64 * 1024 * 1024)
                .weigher(|key: &CacheKey, value: &Poster| key.weight() + value.bytes.len() as u32)
                .time_to_live(REUSE_LIMIT)
                .build(),
        }
    }
}

fn temporary(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

impl DoubanCache {
    pub(super) async fn list(
        &self,
        key: CacheKey,
        load: impl Future<Output = Result<Bytes>>,
    ) -> Result<Bytes> {
        if let Some(page) = self.lists.get(&key).await
            && Instant::now() < page.refresh_at
        {
            return Ok(page.bytes);
        }

        // Recheck under Moka's per-key computation lock before refreshing hot entries.
        let mut failure = None;
        let result = self
            .lists
            .entry(key)
            .and_compute_with(|entry| {
                let failure = &mut failure;
                async move {
                    let previous = entry.map(|entry| entry.into_value());
                    if previous
                        .as_ref()
                        .is_some_and(|page| Instant::now() < page.refresh_at)
                    {
                        return Op::Nop;
                    }
                    let response = load.await;
                    let now = Instant::now();
                    match response {
                        Ok(bytes) => Op::Put(ListPage {
                            bytes,
                            expires_at: now + REUSE_LIMIT,
                            refresh_at: now + LIST_FRESH,
                        }),
                        Err(error) => {
                            if temporary(error.0)
                                && let Some(mut page) = previous
                                && now < page.expires_at
                            {
                                page.refresh_at = (now + STALE_RETRY).min(page.expires_at);
                                return Op::Put(page);
                            }
                            *failure = Some(error);
                            Op::Remove
                        }
                    }
                }
            })
            .await;
        match failure {
            Some(error) => Err(error),
            None => Ok(result.unwrap().into_value().bytes),
        }
    }

    pub(super) async fn poster(
        &self,
        key: CacheKey,
        load: impl Future<Output = Result<Poster>>,
    ) -> Result<Poster> {
        self.posters
            .try_get_with(key, load)
            .await
            .map_err(|error| Error(error.0, error.1.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn key(cookie: &str) -> CacheKey {
        CacheKey::new(
            &(
                Route::Direct,
                Url::parse("https://m.douban.com/test?start=20").unwrap(),
            ),
            cookie,
        )
    }

    #[tokio::test]
    async fn concurrent_list_misses_share_one_fetch_but_cookie_changes_do_not() {
        let cache = DoubanCache::default();
        let calls = AtomicUsize::new(0);
        let load = || async {
            calls.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok(Bytes::from_static(b"first"))
        };
        let (a, b) = tokio::join!(cache.list(key("a"), load()), cache.list(key("a"), load()));
        assert_eq!(a.unwrap(), b.unwrap());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        cache.list(key("b"), load()).await.unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn stale_lists_cover_transient_errors_only_within_the_original_deadline() {
        let cache = DoubanCache::default();
        let bytes = Bytes::from_static(b"last good");
        let insert = |expires_at| {
            cache.lists.insert(
                key(""),
                ListPage {
                    bytes: bytes.clone(),
                    expires_at,
                    refresh_at: Instant::now(),
                },
            )
        };
        let failed = |status| async move { Err(Error(status, "fixture".into())) };
        let still_valid = Instant::now() + Duration::from_secs(10);
        insert(still_valid).await;
        assert_eq!(
            cache
                .list(key(""), failed(StatusCode::TOO_MANY_REQUESTS))
                .await
                .unwrap(),
            bytes
        );
        assert_eq!(
            cache.lists.get(&key("")).await.unwrap().expires_at,
            still_valid
        );
        assert_eq!(
            cache
                .list(key(""), async { panic!("refresh cooldown was ignored") })
                .await
                .unwrap(),
            bytes
        );

        insert(still_valid).await;
        assert_eq!(
            cache
                .list(key(""), failed(StatusCode::FORBIDDEN))
                .await
                .unwrap_err()
                .0,
            StatusCode::FORBIDDEN
        );
        assert!(cache.lists.get(&key("")).await.is_none());
        insert(Instant::now()).await;
        assert_eq!(
            cache
                .list(key(""), failed(StatusCode::SERVICE_UNAVAILABLE))
                .await
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
