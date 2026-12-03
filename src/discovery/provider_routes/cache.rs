use std::time::{Duration, Instant};

use axum::{body::Bytes, http::StatusCode};
use moka::{future::Cache, ops::compute::Op};
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    DoubanList, Error, ListRefresh, ListRepresentation, Result, Route, UpstreamValidators,
    invalid_response,
};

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

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct ListKey {
    source: CacheKey,
    projection: DoubanList,
}

impl ListKey {
    pub(super) fn new(resolved: &(Route, Url), cookie: &str, projection: DoubanList) -> Self {
        Self {
            source: CacheKey::new(resolved, cookie),
            projection,
        }
    }
}

#[derive(Clone)]
struct ListPage {
    representation: ListRepresentation,
    validators: UpstreamValidators,
    expires_at: Instant,
    refresh_at: Instant,
}

impl ListPage {
    fn validated(
        representation: ListRepresentation,
        validators: UpstreamValidators,
        now: Instant,
    ) -> Self {
        Self {
            representation,
            validators,
            expires_at: now + REUSE_LIMIT,
            refresh_at: now + LIST_FRESH,
        }
    }
}

#[derive(Clone)]
pub(super) struct Poster {
    pub(super) bytes: Bytes,
    pub(super) mime: &'static str,
    pub(super) tag: String,
}

#[derive(Clone)]
pub(in crate::discovery) struct DoubanCache {
    lists: Cache<ListKey, ListPage>,
    posters: Cache<CacheKey, Poster>,
}

impl Default for DoubanCache {
    fn default() -> Self {
        Self {
            lists: Cache::builder()
                .max_capacity(16 * 1024 * 1024)
                .weigher(|key: &ListKey, page: &ListPage| {
                    key.source.weight()
                        + page.representation.bytes.len() as u32
                        + page.validators.weight()
                })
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
    pub(super) async fn list<F: Future<Output = Result<ListRefresh>>>(
        &self,
        key: ListKey,
        load: impl FnOnce(UpstreamValidators) -> F,
    ) -> Result<ListRepresentation> {
        if let Some(page) = self.lists.get(&key).await
            && Instant::now() < page.refresh_at
        {
            return Ok(page.representation);
        }

        // Recheck under Moka's per-key computation lock before refreshing hot entries.
        let mut failure = None;
        let result = self
            .lists
            .entry(key)
            .and_compute_with(|entry| {
                let failure = &mut failure;
                async move {
                    let now = Instant::now();
                    let previous = entry
                        .map(|entry| entry.into_value())
                        .filter(|page| now < page.expires_at);
                    if previous.as_ref().is_some_and(|page| now < page.refresh_at) {
                        return Op::Nop;
                    }
                    let validators = previous
                        .as_ref()
                        .map(|page| page.validators.clone())
                        .unwrap_or_default();
                    let response = load(validators).await;
                    let now = Instant::now();
                    match response {
                        Ok(ListRefresh::Updated { bytes, validators }) => {
                            let representation = match previous {
                                Some(page) if page.representation.bytes == bytes => {
                                    page.representation
                                }
                                _ => ListRepresentation::new(bytes),
                            };
                            Op::Put(ListPage::validated(representation, validators, now))
                        }
                        Ok(ListRefresh::NotModified(validators)) => {
                            let Some(page) = previous.filter(|page| !page.validators.is_empty())
                            else {
                                *failure = Some(invalid_response());
                                return Op::Remove;
                            };
                            Op::Put(ListPage::validated(
                                page.representation,
                                page.validators.updated(validators),
                                now,
                            ))
                        }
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
            None => Ok(result
                .into_entry()
                .expect("a successful lookup retains a listing")
                .into_value()
                .representation),
        }
    }

    #[cfg(test)]
    pub(super) async fn expire_listing(&self, key: &ListKey) {
        let mut page = self.lists.get(key).await.expect("cached listing");
        page.refresh_at = Instant::now();
        self.lists.insert(key.clone(), page).await;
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

    fn key(cookie: &str) -> ListKey {
        ListKey::new(
            &(
                Route::Direct,
                Url::parse("https://m.douban.com/test?start=20").unwrap(),
            ),
            cookie,
            DoubanList::Recommendations,
        )
    }

    #[tokio::test]
    async fn concurrent_list_misses_share_one_fetch_within_each_partition() {
        let cache = DoubanCache::default();
        let calls = AtomicUsize::new(0);
        let load = |_| async {
            calls.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok(ListRefresh::Updated {
                bytes: Bytes::from_static(b"first"),
                validators: UpstreamValidators::default(),
            })
        };
        let (a, b) = tokio::join!(cache.list(key("a"), load), cache.list(key("a"), load));
        assert_eq!(a.unwrap().bytes, b.unwrap().bytes);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let mut route = key("a");
        route.source.route = Route::Custom;
        let mut url = key("a");
        url.source.destination.set_query(Some("start=40"));
        let mut child = key("a");
        child.projection = DoubanList::ChildMovies;
        for partition in [key("b"), route, url, child] {
            cache.list(partition, load).await.unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[tokio::test]
    async fn stale_lists_cover_transient_errors_only_within_the_original_deadline() {
        let cache = DoubanCache::default();
        let bytes = Bytes::from_static(b"last good");
        let representation = ListRepresentation::new(bytes.clone());
        let insert = |expires_at| {
            cache.lists.insert(
                key(""),
                ListPage {
                    representation: representation.clone(),
                    validators: UpstreamValidators::default(),
                    expires_at,
                    refresh_at: Instant::now(),
                },
            )
        };
        let failed = |status| move |_| async move { Err(Error(status, "fixture".into())) };
        let still_valid = Instant::now() + Duration::from_secs(10);
        insert(still_valid).await;
        assert_eq!(
            cache
                .list(key(""), failed(StatusCode::TOO_MANY_REQUESTS))
                .await
                .unwrap()
                .bytes,
            bytes
        );
        assert_eq!(
            cache.lists.get(&key("")).await.unwrap().expires_at,
            still_valid
        );
        assert_eq!(
            cache
                .list(key(""), |_| async {
                    panic!("refresh cooldown was ignored")
                })
                .await
                .unwrap()
                .bytes,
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

    #[tokio::test]
    async fn a_listing_past_the_reuse_deadline_cannot_validate_a_not_modified_response() {
        let cache = DoubanCache::default();
        let now = Instant::now();
        cache
            .lists
            .insert(
                key(""),
                ListPage {
                    representation: ListRepresentation::new(Bytes::from_static(b"expired")),
                    validators: UpstreamValidators {
                        etag: Some("\"old\"".parse().unwrap()),
                        last_modified: None,
                    },
                    expires_at: now,
                    refresh_at: now,
                },
            )
            .await;
        let result = cache
            .list(key(""), |validators| async move {
                assert!(validators.is_empty());
                Ok(ListRefresh::NotModified(UpstreamValidators::default()))
            })
            .await;
        assert_eq!(result.unwrap_err().0, StatusCode::BAD_GATEWAY);
        assert!(cache.lists.get(&key("")).await.is_none());
    }
}
