//! Apple CMS and IPTV catalogs backed by administrator-configured upstreams.

mod cache;
mod cms;
mod diagnostics;
mod live;
mod relay;
mod search;
#[cfg(test)]
mod tests;

use self::cache::{CacheKind, CatalogCache};
use crate::AppState;
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
#[cfg(test)]
use reqwest::Client;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use url::Url;

type Params = HashMap<String, String>;
type Result<T> = std::result::Result<T, Failure>;
#[derive(Debug, Clone, Copy)]
struct Failure(StatusCode, &'static str);
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
const BAD_SOURCE: Failure = Failure(StatusCode::FORBIDDEN, "未启用该资源站");
const UPSTREAM: Failure = Failure(StatusCode::BAD_GATEWAY, "上游返回了无效数据");
const TIMEOUT: Failure = Failure(StatusCode::REQUEST_TIMEOUT, "资源站请求超时");
fn field<'a>(query: &'a Params, key: &str) -> Result<&'a str> {
    query
        .get(key)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or(Failure(StatusCode::BAD_REQUEST, "缺少必要参数"))
}
fn url(value: &str) -> Result<Url> {
    Url::parse(value)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
        .ok_or(Failure(StatusCode::BAD_GATEWAY, "资源站地址无效"))
}

#[derive(Default, Clone)]
struct Source {
    key: String,
    disabled: bool,
    adult: bool,
    weight: u64,
    name: String,
    address: String,
    detail: String,
    epg: String,
    ua: String,
}
impl Source {
    fn load(value: &Value, names: &[&str], address: &str) -> Vec<Self> {
        let mut sources = Vec::new();
        let Some(entries) = names.iter().find_map(|key| value.get(key)) else {
            return sources;
        };
        let mut add = |key: &str, v: &Value| {
            if key.is_empty() {
                return;
            }
            let Some(endpoint) = v
                .get(address)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            let attr = |k: &str| v[k].as_str().unwrap_or_default().trim().to_owned();
            sources.push(Source {
                key: key.into(),
                disabled: v["disabled"] == true,
                adult: v["is_adult"] == true,
                weight: v["weight"].as_u64().unwrap_or(50).min(100),
                name: v["name"].as_str().unwrap_or(key).to_string(),
                address: endpoint.trim().into(),
                detail: attr("detail"),
                epg: attr("epg"),
                ua: attr("ua"),
            });
        };
        if let Some(map) = entries.as_object() {
            for (key, v) in map {
                add(key, v);
            }
        }
        if let Some(list) = entries.as_array() {
            for v in list {
                if let Some(key) = v["key"].as_str() {
                    add(key, v);
                }
            }
        }
        sources
    }
    fn summary(&self) -> Value {
        json!({"key":self.key,"name":self.name})
    }
    fn endpoint(&self, params: &[(&str, &str)]) -> Result<Url> {
        let mut endpoint = url(&self.address)?;
        endpoint
            .query_pairs_mut()
            .extend_pairs(params.iter().copied());
        Ok(endpoint)
    }
}
/// Viewer-level permissions take precedence over user groups and then the site defaults.
pub(crate) struct SourceAccess<'a> {
    adults: bool,
    enabled: Vec<&'a Value>,
}
impl<'a> SourceAccess<'a> {
    pub(crate) fn new(value: &'a Value, username: &str) -> Self {
        let users = &value["UserConfig"];
        let viewer = users["Users"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|u| u["username"] == username);
        let tags = viewer.and_then(|u| u["tags"].as_array());
        let groups: Vec<_> = users["Tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|g| tags.is_some_and(|t| t.contains(&g["name"])))
            .collect();
        let group_explicit: Vec<_> = groups
            .iter()
            .filter_map(|g| g["showAdultContent"].as_bool())
            .collect();
        let adults = viewer
            .and_then(|u| u["showAdultContent"].as_bool())
            .or_else(|| (!group_explicit.is_empty()).then(|| group_explicit.contains(&true)))
            .unwrap_or_else(|| {
                value["SiteConfig"]["ShowAdultContent"]
                    .as_bool()
                    .unwrap_or(false)
            });
        let mut enabled: Vec<&Value> = viewer
            .and_then(|u| u["enabledApis"].as_array())
            .into_iter()
            .flatten()
            .collect();
        if enabled.is_empty() {
            enabled.extend(
                groups
                    .iter()
                    .flat_map(|g| g["enabledApis"].as_array().into_iter().flatten()),
            );
        }
        Self { adults, enabled }
    }
    pub(crate) fn permits(&self, key: &str, adult: bool) -> bool {
        (!adult || self.adults)
            && (self.enabled.is_empty() || self.enabled.iter().any(|v| v.as_str() == Some(key)))
    }
}
struct Sources {
    username: String,
    sites: Vec<Source>,
    lives: Vec<Source>,
    ttl: Duration,
    pages: usize,
    include_filtered: bool,
}
impl Sources {
    fn new(value: &Value, username: &str) -> Self {
        let access = SourceAccess::new(value, username);
        let site = &value["SiteConfig"];
        let pages = site["SearchDownstreamMaxPage"]
            .as_u64()
            .or_else(|| value["search_max_page"].as_u64())
            .or_else(|| {
                std::env::var("NEXT_PUBLIC_SEARCH_MAX_PAGE")
                    .ok()?
                    .parse()
                    .ok()
            })
            .unwrap_or(5)
            .clamp(1, 50) as usize;
        let include_filtered = site["DisableYellowFilter"]
            .as_bool()
            .or_else(|| value["disable_yellow_filter"].as_bool())
            .unwrap_or_else(|| {
                std::env::var("NEXT_PUBLIC_DISABLE_YELLOW_FILTER").is_ok_and(|v| v == "true")
            });
        Self {
            username: username.to_owned(),
            sites: Source::load(value, &["SourceConfig", "api_site"], "api")
                .into_iter()
                .filter(|s| !s.disabled && access.permits(&s.key, s.adult))
                .collect(),
            lives: Source::load(value, &["LiveConfig", "live_sources", "lives"], "url")
                .into_iter()
                .filter(|s| !s.disabled)
                .collect(),
            ttl: Duration::from_secs(
                value["cache_time"]
                    .as_u64()
                    .or_else(|| site["SiteInterfaceCacheTime"].as_u64())
                    .unwrap_or(7200)
                    .min(604800),
            ),
            pages,
            include_filtered,
        }
    }
    fn site(&self, key: &str) -> Result<&Source> {
        self.sites.iter().find(|s| s.key == key).ok_or(BAD_SOURCE)
    }
    fn live(&self, key: &str) -> Result<&Source> {
        self.lives
            .iter()
            .find(|s| s.key == key)
            .ok_or(Failure(StatusCode::NOT_FOUND, "频道信息未找到"))
    }
}

impl axum::extract::FromRequestParts<AppState> for Sources {
    type Rejection = Failure;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self> {
        let user = parts
            .extensions
            .get::<crate::account::User>()
            .ok_or(Failure(StatusCode::UNAUTHORIZED, "Unauthorized"))?;
        Ok(Self::new(
            &state
                .config()
                .await
                .map_err(|_| Failure(StatusCode::INTERNAL_SERVER_ERROR, "读取配置失败"))?,
            &user.username,
        ))
    }
}
#[derive(Clone)]
pub(crate) struct Catalog {
    pub(crate) metrics: crate::metrics::Metrics,
    cache: Arc<Mutex<CatalogCache>>,
    slots: Arc<Semaphore>,
    request_budget: Arc<Semaphore>,
    relay: Arc<relay::Relay>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            slots: Arc::new(Semaphore::new(24)),
            request_budget: Arc::new(Semaphore::new(256)),
            metrics: Default::default(),
            relay: Default::default(),
        }
    }
}
fn http_failure(err: reqwest::Error) -> Failure {
    if err.is_timeout() {
        TIMEOUT
    } else {
        Failure(StatusCode::BAD_GATEWAY, "资源站响应失败")
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/sources", get(sources))
        .route("/api/source-test", get(diagnostics::probe))
        .route("/api/admin/performance", get(diagnostics::performance))
        .route("/api/source-test/sources", get(diagnostics::sources))
        .route("/api/source-weights", get(diagnostics::weights))
        .route(
            "/api/admin/live/refresh",
            axum::routing::post(diagnostics::refresh),
        )
        .route(
            "/api/admin/cache",
            get(diagnostics::stats).delete(diagnostics::clear),
        )
        .route("/api/source-browser/sites", get(sites))
        .route("/api/source-browser/categories", get(cms::category_list))
        .route("/api/source-browser/list", get(cms::list))
        .route("/api/source-browser/search", get(cms::browse_search))
        .route("/api/detail", get(cms::detail))
        .route("/api/search", get(search::search))
        .route("/api/search/ws", get(search::progressive))
        .route("/api/search/one", get(search::one))
        .route("/api/search/resources", get(sources))
        .route("/api/search/suggestions", get(search::suggestions))
        .route("/api/media/relay/{token}/{name}", get(relay::serve))
        .route("/api/live/sources", get(live::sources))
        .route("/api/live/channels", get(live::channels))
        .route("/api/live/merged", get(live::merged))
        .route("/api/live/epg", get(live::epg))
}
async fn sources(cfg: Sources) -> Result<Json<Value>> {
    Ok(Json(json!(
        cfg.sites.iter().map(Source::summary).collect::<Vec<_>>()
    )))
}
async fn sites(cfg: Sources) -> Result<Json<Value>> {
    Ok(Json(
        json!({"sources":cfg.sites.iter().map(Source::summary).collect::<Vec<_>>()}),
    ))
}

pub(crate) async fn tracked_episode_count(
    state: &AppState,
    user: &str,
    source: &str,
    id: &str,
) -> std::result::Result<usize, crate::Error> {
    let as_error = |f: Failure| crate::Error(f.0, f.1.into());
    cms::validate_id(id).map_err(as_error)?;
    let cfg = Sources::new(&state.config().await?, user);
    let site = cfg.site(source).map_err(as_error)?;
    let detail = cms::lookup_detail(state, site, cfg.ttl, id)
        .await
        .map_err(as_error)?;
    detail["episodes"]
        .as_array()
        .map(Vec::len)
        .filter(|&count| count > 0)
        .ok_or_else(|| crate::Error(StatusCode::NOT_FOUND, "暂无可播放剧集".into()))
}
