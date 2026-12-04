//! Authorized Douban candidate lookups used by NAS metadata matching.
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    AppState,
    Channel::DoubanData,
    Error, HTTP, Result, Route, douban_cookie,
    fetch::{FetchResult, RouteFailure, Routes, json_body, json_request, successful},
    plan,
};

const SUGGESTION_LIMIT: usize = 256 * 1024;
const SUGGESTION_TIMEOUT: Duration = Duration::from_secs(8);

/// An authorized set of candidate lookups, comparable after an in-flight read.
#[derive(PartialEq, Eq)]
pub(crate) struct SuggestionRoutes {
    routes: Routes,
    credential: [u8; 32],
}

/// Prepare the fixed search endpoint using the same account and route policy as details.
pub(crate) async fn douban_suggestions(
    state: &AppState,
    username: &str,
    config: &Value,
    route: Option<Route>,
    title: &str,
) -> Result<SuggestionRoutes> {
    let mut url =
        Url::parse("https://movie.douban.com/j/subject_suggest").expect("fixed Douban URL");
    url.query_pairs_mut().append_pair("q", title);
    let routes = plan(state, username, DoubanData, config, route, url).await?;
    let primary = match &routes {
        Routes::Fixed(route) | Routes::Automatic([route, ..]) => route,
    };
    let credential = Sha256::digest(douban_cookie(config, primary)).into();
    Ok(SuggestionRoutes { routes, credential })
}

impl SuggestionRoutes {
    /// Load each route through the NAS cache and its candidate decoder.
    pub(crate) async fn load<T, F: Future<Output = FetchResult<T>>>(
        &self,
        config: &Value,
        mut fetch: impl FnMut(Route, reqwest::Request) -> F,
    ) -> Result<T> {
        self.routes
            .load(|resolved, selection| {
                let route = resolved.0;
                let lookup = json_request(
                    DoubanData,
                    config,
                    resolved,
                    selection.timeout(SUGGESTION_TIMEOUT),
                )
                .map_err(RouteFailure::from)
                .and_then(|r| r.build().map_err(RouteFailure::send))
                .map(|r| fetch(route, r));
                async move { Ok(selection.bound(lookup?).await??) }
            })
            .await
    }
}

/// Read a prepared Douban candidate request within its decompressed size limit.
pub(crate) async fn read_suggestions(
    route: Route,
    request: reqwest::Request,
) -> FetchResult<Value> {
    let client = HTTP.as_ref().map_err(Error::internal)?;
    let response = client.execute(request).await.map_err(RouteFailure::send)?;
    json_body(successful(response, route)?, SUGGESTION_LIMIT).await
}
