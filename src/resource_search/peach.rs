//! Magnet sources identified in Peach's resource search chain.

mod javdb;
mod manko;
#[cfg(test)]
mod tests;

use std::{collections::HashSet, future::Future};

use futures_util::{StreamExt, stream};

use super::{
    Error, Instant, Resource, ResourceSearch, Search, StatusCode, Url, Variant, endpoint,
    feeds::{Provider, magnet_resource},
    invalid, magnet, provider_url,
};

pub(super) use javdb::search as javdb;
pub(super) use manko::search as manko;

#[derive(Clone, Debug)]
pub(super) struct Endpoints {
    pub(super) javdb: Option<Url>,
    pub(super) manko: Option<Url>,
    pub(super) sukebei: Option<Url>,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            javdb: endpoint("MAGNET_JAVDB_BASE_URL", "https://javdb.com"),
            manko: endpoint("MAGNET_MANKO_BASE_URL", "https://healertanker.com"),
            sukebei: endpoint("MAGNET_SUKEBEI_BASE_URL", "https://sukebei.nyaa.si"),
        }
    }
}

type MagnetResults = Result<(Vec<Resource>, bool), Error>;

// Keep two-hop searches within the same deadline and limit traffic to each origin.
const MAX_DETAILS: usize = 4;

fn work_id(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

async fn collect_details<T, F>(
    works: Vec<T>,
    limit: usize,
    lookup: impl FnMut(T) -> F,
) -> MagnetResults
where
    F: Future<Output = MagnetResults>,
{
    let more_works = works.len() > MAX_DETAILS;
    let mut requests = stream::iter(works.into_iter().take(MAX_DETAILS))
        .map(lookup)
        .buffered(2);
    let (mut results, mut seen) = (Vec::new(), HashSet::new());
    let (mut partial, mut failure) = (false, None);
    while let Some(response) = requests.next().await {
        match response {
            Ok((rows, incomplete)) => {
                partial |= incomplete;
                for row in rows {
                    if seen.insert(row.id.clone()) {
                        results.push(row);
                    }
                    if results.len() == limit {
                        return Ok((results, partial));
                    }
                }
            }
            Err(error) => {
                partial = true;
                if failure.is_none() || error.0 == StatusCode::GATEWAY_TIMEOUT {
                    failure = Some(error);
                }
            }
        }
    }
    if results.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok((results, partial || more_works))
}
