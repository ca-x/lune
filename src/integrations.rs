//! Optional media integrations configured through the owner's raw site configuration.

mod checks;
mod emby;
#[cfg(test)]
mod tests;
mod tvbox;

pub(crate) use emby::{EmbyProviders, mask_emby_keys, restore_emby_keys};

use std::{sync::LazyLock, time::Duration};

use axum::{
    Router,
    http::StatusCode,
    routing::{get, post},
};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use url::Url;

use crate::{AppState, Error};

pub(crate) use tvbox::validate_settings as validate_tvbox;

type Result<T> = std::result::Result<T, Error>;

/// Session middleware guards every route in this router, including media GET/HEAD.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/admin/discovery/test", post(checks::test_draft))
        .route("/api/emby/admin/test", post(emby::test_draft))
        .route("/api/emby/sources", get(emby::sources))
        .route("/api/emby/{source}/views", get(emby::views))
        .route("/api/emby/{source}/items", get(emby::list))
        .route("/api/emby/{source}/search", get(emby::search))
        .route("/api/emby/{source}/items/{id}", get(emby::detail))
        .route("/api/emby/{source}/items/{id}/audio", get(emby::audio))
        .route("/api/emby/{source}/items/{id}/stream", get(emby::stream))
        .route("/api/tvbox/status", get(tvbox::status))
}

/// Device clients authenticate here independently of browser sessions.
pub(crate) fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/api/tvbox/config", get(tvbox::config))
        .route("/api/tvbox/search", get(tvbox::search))
        .route("/api/tvbox/site/{source}/{token}", get(tvbox::site))
}

fn upstream_error() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Media server request failed".into(),
    )
}

// These requests carry upstream credentials or target an explicitly configured CMS.
// A redirect must never change their destination. A read timeout still permits long streams.
static CLIENT: LazyLock<std::result::Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(30))
        .user_agent(concat!("Lune/", env!("CARGO_PKG_VERSION")))
        .build()
});

pub(crate) fn client() -> Result<&'static Client> {
    CLIENT.as_ref().map_err(Error::internal)
}

fn http_url(raw: &str) -> Option<Url> {
    Url::parse(raw.trim()).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && !url.authority().contains('@')
            && url.fragment().is_none()
    })
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

async fn fetch_json(request: RequestBuilder) -> Result<Value> {
    let response = request
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| upstream_error())?;
    read_json_response(response).await
}
async fn read_json_response(mut response: reqwest::Response) -> Result<Value> {
    const LIMIT: usize = 8 * 1024 * 1024;
    if !response.status().is_success()
        || response.content_length().is_some_and(|n| n > LIMIT as u64)
    {
        return Err(upstream_error());
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| upstream_error())? {
        if chunk.len() > LIMIT - data.len() {
            return Err(upstream_error());
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| upstream_error())
}
