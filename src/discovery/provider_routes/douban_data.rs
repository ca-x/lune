//! Ordered reads of the same Douban resource after the account's route has been authorized.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::http::{StatusCode, header};
use reqwest::RequestBuilder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    Acceleration, AppState,
    Channel::DoubanData,
    Error, HTTP, PROVIDER_TIMEOUT, Result,
    Route::{self, Auto, CmliussssCdnTencent, CorsProxyZwei, Direct},
    acceleration_enabled, body, douban_cookie, invalid_response, request, timeout_error, transport,
    upstream_error,
};

pub(super) const JSON_LIMIT: usize = 4 * 1024 * 1024;
const SUGGESTION_LIMIT: usize = 256 * 1024;
const SUGGESTION_TIMEOUT: Duration = Duration::from_secs(8);
const AUTO_HTTP_TIMEOUT: Duration = Duration::from_secs(4);
// Leave time for the route's shared cache refresh, even if another caller owns its lock.
const AUTO_ROUTE_BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    Fixed,
    Automatic,
}

impl Selection {
    pub(super) fn timeout(self, fixed: Duration) -> Duration {
        match self {
            Self::Fixed => fixed,
            Self::Automatic => AUTO_HTTP_TIMEOUT,
        }
    }

    pub(super) async fn bound<T>(self, attempt: impl Future<Output = T>) -> FetchResult<T> {
        match self {
            Self::Fixed => Ok(attempt.await),
            Self::Automatic => tokio::time::timeout(AUTO_ROUTE_BUDGET, attempt)
                .await
                .map_err(|_| DoubanFailure::unavailable(timeout_error())),
        }
    }
}

type ResolvedRoute = (Route, Url);

#[derive(PartialEq, Eq)]
pub(super) enum DoubanRoutes {
    Fixed(ResolvedRoute),
    Automatic([ResolvedRoute; 3]),
}

pub(super) async fn plan(
    state: &AppState,
    username: &str,
    config: &Value,
    route: Option<Route>,
    official: Url,
) -> Result<DoubanRoutes> {
    if route != Some(Auto) {
        return super::plan(state, username, DoubanData, config, route, official)
            .await
            .map(DoubanRoutes::Fixed);
    }
    if !acceleration_enabled(state, username, DoubanData, config).await? {
        return Err(Error::forbidden());
    }
    let acceleration = state.plugins.service::<Acceleration<0>>()?;
    let [official, tencent, zwei] = [Direct, CmliussssCdnTencent, CorsProxyZwei]
        .map(|route| acceleration.resolve(config, Some(route), official.clone()));
    Ok(DoubanRoutes::Automatic([official?, tencent?, zwei?]))
}

pub(super) type FetchResult<T> = std::result::Result<T, DoubanFailure>;

/// Keep upstream route failures distinct from application permission and input failures.
#[derive(Clone, Debug)]
pub(crate) enum DoubanFailure {
    Unavailable(Arc<Error>),
    UpstreamStatus { route: Route, status: StatusCode },
    Local(Arc<Error>),
}

impl DoubanFailure {
    pub(crate) fn unavailable(error: Error) -> Self {
        Self::Unavailable(Arc::new(error))
    }

    pub(super) fn send(error: reqwest::Error) -> Self {
        if error.is_builder() {
            upstream_error("Invalid provider request").into()
        } else {
            Self::unavailable(transport(error))
        }
    }

    fn can_switch(&self) -> bool {
        match self {
            Self::Unavailable(_) => true,
            Self::UpstreamStatus { route, status } => {
                // A relay's 401 or 404 does not settle access or existence on Douban.
                let relay_failure = *route != Direct
                    && matches!(*status, StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND);
                // Douban and relays use 403 and 418 to reject the requesting route.
                relay_failure
                    || matches!(
                        *status,
                        StatusCode::FORBIDDEN
                            | StatusCode::IM_A_TEAPOT
                            | StatusCode::REQUEST_TIMEOUT
                            | StatusCode::TOO_MANY_REQUESTS
                    )
                    || (status.is_server_error()
                        && *status != StatusCode::NETWORK_AUTHENTICATION_REQUIRED)
            }
            Self::Local(_) => false,
        }
    }

    pub(super) fn permits_stale(&self, selection: Selection) -> bool {
        match (selection, self) {
            (Selection::Automatic, failure) => failure.can_switch(),
            (Selection::Fixed, Self::Unavailable(_)) => true,
            (Selection::Fixed, Self::UpstreamStatus { status, .. }) => matches!(
                *status,
                StatusCode::REQUEST_TIMEOUT
                    | StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::INTERNAL_SERVER_ERROR
                    | StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            ),
            (Selection::Fixed, Self::Local(_)) => false,
        }
    }
}

impl From<Error> for DoubanFailure {
    fn from(error: Error) -> Self {
        Self::Local(Arc::new(error))
    }
}

impl From<DoubanFailure> for Error {
    fn from(failure: DoubanFailure) -> Self {
        match failure {
            DoubanFailure::Unavailable(error) | DoubanFailure::Local(error) => {
                Error(error.0, error.1.clone())
            }
            DoubanFailure::UpstreamStatus { status, .. } => Error(
                status,
                format!("Provider returned HTTP {}", status.as_u16()),
            ),
        }
    }
}

#[derive(Debug)]
pub(super) struct Stale<T> {
    pub(super) value: T,
    pub(super) expires_at: Instant,
}

impl<T> Stale<T> {
    fn usable(self) -> Option<T> {
        (Instant::now() < self.expires_at).then_some(self.value)
    }
}

#[derive(Debug)]
pub(super) struct AttemptError<T> {
    pub(super) failure: DoubanFailure,
    pub(super) stale: Option<Stale<T>>,
}

impl<T> AttemptError<T> {
    pub(super) fn fixed_result(self) -> Result<T> {
        if self.failure.permits_stale(Selection::Fixed)
            && let Some(value) = self.stale.and_then(Stale::usable)
        {
            return Ok(value);
        }
        Err(self.failure.into())
    }
}

impl<T> From<DoubanFailure> for AttemptError<T> {
    fn from(failure: DoubanFailure) -> Self {
        Self {
            failure,
            stale: None,
        }
    }
}

impl DoubanRoutes {
    pub(super) async fn load<T, F: Future<Output = std::result::Result<T, AttemptError<T>>>>(
        &self,
        mut fetch: impl FnMut(ResolvedRoute, Selection) -> F,
    ) -> Result<T> {
        let routes = match self {
            Self::Fixed(route) => {
                return fetch(route.clone(), Selection::Fixed)
                    .await
                    .or_else(AttemptError::fixed_result);
            }
            Self::Automatic(routes) => routes,
        };

        let mut first_failure = None;
        let mut stale = Vec::new();
        for route in routes {
            match fetch(route.clone(), Selection::Automatic).await {
                Ok(value) => return Ok(value),
                Err(error) if error.failure.can_switch() => {
                    first_failure.get_or_insert(error.failure);
                    stale.extend(error.stale);
                }
                Err(error) => return Err(error.failure.into()),
            }
        }
        // A previously validated result can help after all routes have failed. It
        // keeps its original expiry even if the remaining attempts take a while.
        stale
            .into_iter()
            .find_map(Stale::usable)
            .ok_or_else(|| first_failure.expect("every automatic route failed").into())
    }
}

pub(super) fn json_request(
    config: &Value,
    route: ResolvedRoute,
    timeout: Duration,
) -> Result<RequestBuilder> {
    Ok(request(DoubanData, config, route)?
        .header(header::ACCEPT, "application/json")
        .timeout(timeout))
}

pub(super) fn successful(
    response: reqwest::Response,
    route: Route,
) -> FetchResult<reqwest::Response> {
    let status = response.status();
    if status.is_success() {
        Ok(response)
    } else if status.is_client_error() || status.is_server_error() {
        Err(DoubanFailure::UpstreamStatus { route, status })
    } else {
        Err(DoubanFailure::unavailable(upstream_error(
            "Unexpected provider response",
        )))
    }
}

pub(super) async fn json_body(response: reqwest::Response, limit: usize) -> FetchResult<Value> {
    let body = body(response, limit)
        .await
        .map_err(DoubanFailure::unavailable)?;
    serde_json::from_slice(&body).map_err(|_| DoubanFailure::unavailable(invalid_response()))
}

pub(in crate::discovery) async fn douban_subject<T>(
    state: &AppState,
    username: &str,
    config: &Value,
    requested: Option<Route>,
    official: Url,
    decode: impl Fn(&Value) -> Result<T>,
) -> Result<T> {
    let routes = plan(state, username, config, requested, official).await?;
    routes
        .load(|resolved, selection| {
            let decode = &decode;
            async move {
                let route = resolved.0;
                let request = json_request(config, resolved, selection.timeout(PROVIDER_TIMEOUT))
                    .map_err(DoubanFailure::from)?;
                let response = request.send().await.map_err(DoubanFailure::send)?;
                let value = json_body(successful(response, route)?, JSON_LIMIT).await?;
                Ok(decode(&value).map_err(DoubanFailure::unavailable)?)
            }
        })
        .await
}

/// An authorized set of candidate lookups, comparable after an in-flight read.
#[derive(PartialEq, Eq)]
pub(crate) struct SuggestionRoutes {
    routes: DoubanRoutes,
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
    let routes = plan(state, username, config, route, url).await?;
    let primary = match &routes {
        DoubanRoutes::Fixed(route) | DoubanRoutes::Automatic([route, ..]) => route,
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
                let lookup = json_request(config, resolved, selection.timeout(SUGGESTION_TIMEOUT))
                    .map_err(DoubanFailure::from)
                    .and_then(|r| r.build().map_err(DoubanFailure::send))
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
    let response = client.execute(request).await.map_err(DoubanFailure::send)?;
    json_body(successful(response, route)?, SUGGESTION_LIMIT).await
}
