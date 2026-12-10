//! Authenticated discovery adapters for optional, administrator-controlled providers.

mod ai;
pub(crate) use ai::{
    AiRecommendations, PLUGIN_ID as AI_PLUGIN_ID, validate_settings as validate_ai_settings,
};
mod catalogues;
mod library;
pub(crate) use library::DoubanCatalog;
pub(crate) use provider_routes::{
    DoubanFailure, Route as DataRoute, douban_suggestion_subject, douban_suggestions,
    douban_title_search, read_suggestions,
};
mod feeds;
mod provider_routes;
pub(crate) use provider_routes::{Acceleration, public_defaults as provider_defaults};
mod services;
mod settings;
#[cfg(test)]
mod tests;
mod tmdb;
mod videos;

use std::time::Duration;

use axum::{
    Json, Router,
    routing::{get, post},
};
use reqwest::RequestBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::{AppState, Error};
use settings::Provider;

type Result<T> = std::result::Result<T, Error>;
type Listings = Result<Json<Listing>>;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/discovery/providers", get(settings::providers))
        .route("/api/youtube/popular", get(videos::youtube_popular))
        .route("/api/youtube/video", get(videos::youtube_video))
        .route("/api/youtube/search", get(videos::youtube_search))
        .route("/api/bilibili/popular", get(videos::bilibili_popular))
        .route("/api/bilibili/video", get(videos::bilibili_video))
        .route("/api/bilibili/search", get(videos::bilibili_search))
        .route(
            "/api/provider-image/{provider}",
            get(provider_routes::image),
        )
        .route("/api/bangumi/details", get(catalogues::bangumi_detail))
        .route("/api/douban/details", get(catalogues::douban_detail))
        .route("/api/bangumi/calendar", get(catalogues::bangumi))
        .route("/api/douban", get(catalogues::douban_list))
        .route("/api/douban/categories", get(catalogues::douban_categories))
        .route("/api/douban/top250", get(catalogues::douban_top250))
        .route("/api/douban/person", get(catalogues::douban_person))
        .route(
            "/api/parental-control/movies",
            get(catalogues::child_movies),
        )
        .route("/api/douban/recommends", get(catalogues::douban_recommends))
        .route("/api/tmdb/actor", get(tmdb::actor))
        .route("/api/tmdb/releases", get(tmdb::releases))
        .route("/api/tmdb/top-rated", get(tmdb::top_rated))
        .route("/api/release-calendar", get(tmdb::calendar))
        .route("/api/netdisk/search", get(services::netdisk))
        .route("/api/ai-recommend", post(ai::recommend))
        .route("/api/acg/{feed}", get(feeds::search))
        .route("/api/shortdrama/list", get(catalogues::drama_list))
        .route("/api/shortdrama/search", get(catalogues::drama_search))
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    image: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    subtitle: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    date: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    rating: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    weekday: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    access_code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    enclosure: String,
}

#[derive(Serialize, Default)]
struct Listing {
    items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

#[derive(Serialize, Default)]
struct PersonListing {
    items: Vec<Item>,
    total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Browse {
    page: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    q: String,
    page: Option<u32>,
}

const PAGE_SIZE: u32 = 20;
const TOP_LIST_LIMIT: u32 = 250;
const MAX_PAGE: u32 = 500;
fn page(v: Option<u32>) -> Result<u32> {
    let v = v.unwrap_or(1);
    if (1..=MAX_PAGE).contains(&v) {
        Ok(v)
    } else {
        Err(Error::bad("Invalid page"))
    }
}
fn next_page(page: u32, more: bool) -> Option<String> {
    (more && page < MAX_PAGE).then(|| (page + 1).to_string())
}
fn input(value: &str, max_chars: usize) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max_chars || value.contains('\0') {
        return Err(Error::bad("Invalid input"));
    }
    Ok(value)
}
fn text(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => String::new(),
    }
}
fn web_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}
fn link(raw: &Value) -> String {
    let Some(raw) = raw.as_str() else {
        return String::new();
    };
    let url = if raw.starts_with("//") {
        web_url(&format!("https:{raw}"))
    } else {
        web_url(raw)
    };
    url.map(String::from).unwrap_or_default()
}
fn invalid_response() -> Error {
    upstream_error("Invalid discovery provider response")
}
fn upstream_error(message: &str) -> Error {
    Error(axum::http::StatusCode::BAD_GATEWAY, message.to_owned())
}
fn rows<'a>(data: &'a Value, pointer: &str) -> Result<&'a [Value]> {
    data.pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(invalid_response)
}

// Limit decompressed bytes too. reqwest errors can carry credential-bearing URLs.
async fn bytes(request: RequestBuilder, timeout: Duration) -> Result<Vec<u8>> {
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut response = request
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| upstream_error("Discovery provider unavailable"))?;
    if !response.status().is_success() {
        return Err(upstream_error(&format!(
            "Discovery provider returned HTTP {}",
            response.status().as_u16()
        )));
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| invalid_response())? {
        if data.len() + chunk.len() > LIMIT {
            return Err(invalid_response());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
async fn json(request: RequestBuilder) -> Result<Value> {
    json_with_timeout(request, Duration::from_secs(18)).await
}
async fn json_with_timeout(request: RequestBuilder, timeout: Duration) -> Result<Value> {
    serde_json::from_slice(&bytes(request, timeout).await?).map_err(|_| invalid_response())
}
