use std::time::{Duration, Instant};

use axum::body::Bytes;
use moka::{future::Cache, ops::compute::Op};
use sha2::{Digest, Sha256};
use url::Url;

use super::fetch::{AttemptError, FetchResult, RouteFailure, Selection, Stale};
use super::invalid_response;
use super::{DoubanList, ListRefresh, ListRepresentation, Route, UpstreamValidators};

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

    fn tag_partition(&self, salt: &[u8; 32]) -> [u8; 32] {
        let mut tag = Sha256::new();
        // Keep deployment-specific routes and credential hashes opaque to clients.
        tag.update(salt);
        tag.update([self.source.route as u8, self.projection as u8]);
        tag.update(self.source.credential);
        tag.update(self.source.destination.as_str());
        tag.finalize().into()
    }
}

#[derive(Clone)]
struct ListPage {
    representation: ListRepresentation,
    validators: UpstreamValidators,
    expires_at: Instant,
    refresh_at: Instant,
    failure: Option<RouteFailure>,
}

type ListAttempt = std::result::Result<ListRepresentation, AttemptError<ListRepresentation>>;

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
            failure: None,
        }
    }

    fn reusable(&self, now: Instant, selection: Selection) -> bool {
        now < self.refresh_at
            && self
                .failure
                .as_ref()
                .is_none_or(|error| error.permits_stale(selection))
    }

    fn into_attempt(self) -> ListAttempt {
        match self.failure {
            None => Ok(self.representation),
            Some(failure) => Err(AttemptError {
                failure,
                stale: Some(Stale {
                    value: self.representation,
                    expires_at: self.expires_at,
                }),
            }),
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
    tag_salt: [u8; 32],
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
            tag_salt: rand::random(),
        }
    }
}

impl DoubanCache {
    pub(super) async fn list<F: Future<Output = FetchResult<ListRefresh>>>(
        &self,
        key: ListKey,
        selection: Selection,
        load: impl FnOnce(UpstreamValidators) -> F,
    ) -> ListAttempt {
        if let Some(page) = self.lists.get(&key).await
            && page.reusable(Instant::now(), selection)
        {
            return page.into_attempt();
        }
        let refresh = self.refresh(key.clone(), selection, load);
        match selection.bound(refresh).await {
            Ok(result) => result,
            Err(failure) => {
                // A fixed-route caller could still be refreshing this entry.
                let stale = self.lists.get(&key).await.map(|page| Stale {
                    value: page.representation,
                    expires_at: page.expires_at,
                });
                Err(AttemptError { failure, stale })
            }
        }
    }

    async fn refresh<F: Future<Output = FetchResult<ListRefresh>>>(
        &self,
        key: ListKey,
        selection: Selection,
        load: impl FnOnce(UpstreamValidators) -> F,
    ) -> ListAttempt {
        // Recheck under Moka's per-key computation lock before refreshing hot entries.
        let partition = key.tag_partition(&self.tag_salt);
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
                    if previous
                        .as_ref()
                        .is_some_and(|page| page.reusable(now, selection))
                    {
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
                                _ => ListRepresentation::new(bytes, partition),
                            };
                            Op::Put(ListPage::validated(representation, validators, now))
                        }
                        Ok(ListRefresh::NotModified(validators)) => {
                            let Some(page) = previous.filter(|page| !page.validators.is_empty())
                            else {
                                *failure = Some(RouteFailure::unavailable(invalid_response()));
                                return Op::Remove;
                            };
                            Op::Put(ListPage::validated(
                                page.representation,
                                page.validators.updated(validators),
                                now,
                            ))
                        }
                        Err(error) => {
                            if error.permits_stale(selection)
                                && let Some(mut page) = previous
                                && now < page.expires_at
                            {
                                page.refresh_at = (now + STALE_RETRY).min(page.expires_at);
                                page.failure = Some(error);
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
            Some(error) => Err(error.into()),
            None => result
                .into_entry()
                .expect("a successful lookup retains a listing")
                .into_value()
                .into_attempt(),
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
        load: impl Future<Output = FetchResult<Poster>>,
    ) -> FetchResult<Poster> {
        self.posters
            .try_get_with(key, load)
            .await
            .map_err(|error| error.as_ref().clone())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::discovery::Result;
    use axum::http::StatusCode;

    async fn fixed<F: Future<Output = FetchResult<ListRefresh>>>(
        cache: &DoubanCache,
        key: ListKey,
        load: impl FnOnce(UpstreamValidators) -> F,
    ) -> Result<ListRepresentation> {
        cache
            .list(key, Selection::Fixed, load)
            .await
            .or_else(AttemptError::fixed_result)
    }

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
        let (a, b) = tokio::join!(fixed(&cache, key("a"), load), fixed(&cache, key("a"), load));
        assert_eq!(a.unwrap().bytes, b.unwrap().bytes);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let mut route = key("a");
        route.source.route = Route::Custom;
        let mut url = key("a");
        url.source.destination.set_query(Some("start=40"));
        let mut child = key("a");
        child.projection = DoubanList::ChildMovies;
        for partition in [key("b"), route, url, child] {
            fixed(&cache, partition, load).await.unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[tokio::test]
    async fn stale_lists_cover_transient_errors_only_within_the_original_deadline() {
        let cache = DoubanCache::default();
        let bytes = Bytes::from_static(b"last good");
        let representation = ListRepresentation::new(bytes.clone(), [0; 32]);
        let insert = |expires_at| {
            cache.lists.insert(
                key(""),
                ListPage {
                    representation: representation.clone(),
                    validators: UpstreamValidators::default(),
                    expires_at,
                    refresh_at: Instant::now(),
                    failure: None,
                },
            )
        };
        let failed = |status| {
            move |_| async move {
                Err(RouteFailure::UpstreamStatus {
                    route: Route::Direct,
                    status,
                })
            }
        };
        let still_valid = Instant::now() + Duration::from_secs(10);
        insert(still_valid).await;
        assert_eq!(
            fixed(&cache, key(""), failed(StatusCode::TOO_MANY_REQUESTS))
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
            fixed(&cache, key(""), |_| async {
                panic!("refresh cooldown was ignored")
            })
            .await
            .unwrap()
            .bytes,
            bytes
        );

        insert(still_valid).await;
        assert_eq!(
            fixed(&cache, key(""), failed(StatusCode::FORBIDDEN))
                .await
                .unwrap_err()
                .0,
            StatusCode::FORBIDDEN
        );
        assert!(cache.lists.get(&key("")).await.is_none());
        insert(Instant::now()).await;
        assert_eq!(
            fixed(&cache, key(""), failed(StatusCode::SERVICE_UNAVAILABLE))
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
                    representation: ListRepresentation::new(
                        Bytes::from_static(b"expired"),
                        [0; 32],
                    ),
                    validators: UpstreamValidators {
                        etag: Some("\"old\"".parse().unwrap()),
                        last_modified: None,
                    },
                    expires_at: now,
                    refresh_at: now,
                    failure: None,
                },
            )
            .await;
        let result = fixed(&cache, key(""), |validators| async move {
            assert!(validators.is_empty());
            Ok(ListRefresh::NotModified(UpstreamValidators::default()))
        })
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::BAD_GATEWAY);
        assert!(cache.lists.get(&key("")).await.is_none());
    }
}
