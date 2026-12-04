//! Bounded reads of one authorized provider resource through the selected routes.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::http::{StatusCode, header};
use reqwest::RequestBuilder;
use serde_json::Value;
use url::Url;

use super::{
    Channel, Error, Result, Route, body, invalid_response, request, timeout_error, transport,
    upstream_error,
};

pub(super) const JSON_LIMIT: usize = 4 * 1024 * 1024;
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
                .map_err(|_| RouteFailure::unavailable(timeout_error())),
        }
    }
}

pub(super) type ResolvedRoute = (Route, Url);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Routes {
    Fixed(ResolvedRoute),
    Automatic([ResolvedRoute; 3]),
}

pub(super) type FetchResult<T> = std::result::Result<T, RouteFailure>;

/// Keep upstream route failures distinct from application permission and input failures.
#[derive(Clone, Debug)]
pub(crate) enum RouteFailure {
    Unavailable(Arc<Error>),
    UpstreamStatus { route: Route, status: StatusCode },
    Local(Arc<Error>),
}

impl RouteFailure {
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
                // Only the original provider can settle access or existence.
                let relay_failure = !matches!(route, Route::Direct | Route::Server)
                    && matches!(*status, StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND);
                // Providers and relays use 403 and 418 to reject the requesting route.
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

impl From<Error> for RouteFailure {
    fn from(error: Error) -> Self {
        Self::Local(Arc::new(error))
    }
}

impl From<RouteFailure> for Error {
    fn from(failure: RouteFailure) -> Self {
        match failure {
            RouteFailure::Unavailable(error) | RouteFailure::Local(error) => {
                Error(error.0, error.1.clone())
            }
            RouteFailure::UpstreamStatus { status, .. } => Error(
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
    pub(super) failure: RouteFailure,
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

impl<T> From<RouteFailure> for AttemptError<T> {
    fn from(failure: RouteFailure) -> Self {
        Self {
            failure,
            stale: None,
        }
    }
}

impl Routes {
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
    channel: Channel,
    config: &Value,
    route: ResolvedRoute,
    timeout: Duration,
) -> Result<RequestBuilder> {
    Ok(request(channel, config, route)?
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
        Err(RouteFailure::UpstreamStatus { route, status })
    } else {
        Err(RouteFailure::unavailable(upstream_error(
            "Unexpected provider response",
        )))
    }
}

pub(super) async fn json_body(response: reqwest::Response, limit: usize) -> FetchResult<Value> {
    let body = body(response, limit)
        .await
        .map_err(RouteFailure::unavailable)?;
    serde_json::from_slice(&body).map_err(|_| RouteFailure::unavailable(invalid_response()))
}

pub(super) async fn send(request: RequestBuilder, route: Route) -> FetchResult<reqwest::Response> {
    successful(request.send().await.map_err(RouteFailure::send)?, route)
}
