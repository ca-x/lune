//! Account-scoped resource search and on-demand torrent health checks.
mod feeds;
mod health;
mod magnet;
mod movie;
mod music;
mod peach;
pub(crate) mod settings;
#[cfg(test)]
mod tests;

use std::{collections::HashSet, env, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{sync::Semaphore, time::Instant};
use url::Url;

use crate::{
    AppState, Error,
    account::{self, User},
    plugins,
};

const MAX_BODY: usize = 1024 * 1024;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const PLUGIN_ID: &str = "resource-search";

#[derive(Clone)]
pub(crate) struct ResourceSearch {
    http: Option<Client>,
    movies: Option<Url>,
    magnets: Option<Url>,
    music: Option<Url>,
    feeds: [Option<Url>; 4],
    peach: peach::Endpoints,
    health: health::TrackerHealth,
    slots: Arc<Semaphore>,
    request_timeout: Duration,
    search_timeout: Duration,
}

impl Default for ResourceSearch {
    fn default() -> Self {
        Self {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("Lune/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(3))
                .build()
                .ok(),
            movies: endpoint("YTS_API_BASE_URL", "https://movies-api.accel.li/api/v2"),
            magnets: endpoint("MAGNET_BASE_URL", "https://cilisousuo.co"),
            music: endpoint(
                "JOOX_API_BASE_URL",
                "https://cache.api.joox.com/openjoox/v2",
            ),
            feeds: [
                endpoint("MAGNET_MIKAN_BASE_URL", "https://mikanani.me"),
                endpoint("MAGNET_NYAA_BASE_URL", "https://nyaa.si"),
                endpoint("MAGNET_ACGRIP_BASE_URL", "https://acg.rip"),
                endpoint("MAGNET_DMHY_BASE_URL", "https://share.dmhy.org"),
            ],
            peach: peach::Endpoints::default(),
            health: health::TrackerHealth::default(),
            slots: Arc::new(Semaphore::new(6)),
            request_timeout: REQUEST_TIMEOUT,
            search_timeout: SEARCH_TIMEOUT,
        }
    }
}

fn endpoint(variable: &str, default: &str) -> Option<Url> {
    let value = match env::var(variable) {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => default.to_owned(),
        Err(env::VarError::NotUnicode(_)) => return None,
    };
    base_url(&value)
}

fn base_url(value: &str) -> Option<Url> {
    let mut url = Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url[url::Position::BeforeUsername..url::Position::BeforeHost].is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.path_segments_mut().ok()?.pop_if_empty().push("");
    Some(url)
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Movie,
    Magnet,
    Music,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Lang {
    #[default]
    Zh,
    En,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Search {
    expected_user: String,
    kind: Kind,
    q: String,
    #[serde(default)]
    lang: Lang,
    limit: Option<usize>,
    quality: Option<String>,
    provider: Option<feeds::Provider>,
    settings_revision: Option<String>,
}

impl Search {
    fn validate(&self) -> Result<(), Error> {
        if !(1..=120).contains(&self.q.trim().chars().count())
            || self.q.chars().any(char::is_control)
        {
            return Err(Error::bad("Invalid search term"));
        }
        if !(1..=20).contains(&self.limit()) {
            return Err(Error::bad("Invalid result limit"));
        }
        if (self.provider.is_some() || self.settings_revision.is_some())
            && self.kind != Kind::Magnet
        {
            return Err(Error::bad("Invalid magnet provider"));
        }
        if let Some(value) = &self.quality
            && (self.kind != Kind::Movie
                || !matches!(
                    value.as_str(),
                    "480p" | "720p" | "1080p" | "1080p.x265" | "2160p" | "3D"
                ))
        {
            return Err(Error::bad("Invalid movie quality"));
        }
        Ok(())
    }
    fn limit(&self) -> usize {
        self.limit.unwrap_or(10)
    }
}

#[derive(Debug, Serialize)]
struct Results {
    kind: Kind,
    results: Vec<Resource>,
    partial: bool,
}

#[derive(Debug, Serialize)]
struct Resource {
    id: String,
    title: String,
    provider: &'static str,
    variants: Vec<Variant>,
    #[serde(flatten)]
    metadata: Metadata,
}

#[derive(Debug, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum Metadata {
    Movie {
        #[serde(skip_serializing_if = "Option::is_none")]
        year: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        imdb_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rating: Option<f64>,
    },
    Magnet {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sources: Vec<&'static str>,
    },
    Music {
        #[serde(skip_serializing_if = "Option::is_none")]
        artist: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        release_date: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        track_count: Option<u64>,
        official_url: String,
    },
}

#[derive(Debug, Serialize, Default)]
struct Variant {
    magnet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seeds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peers: Option<u64>,
}

fn text(value: &Value, max: usize) -> Option<String> {
    let value = value.as_str()?.trim();
    (!value.is_empty() && !value.chars().any(char::is_control))
        .then(|| value.chars().take(max).collect())
}

fn invalid() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Invalid resource provider response".into(),
    )
}
fn timed_out() -> Error {
    Error(
        StatusCode::GATEWAY_TIMEOUT,
        "Resource provider timed out".into(),
    )
}
fn transport(err: reqwest::Error) -> Error {
    if err.is_timeout() {
        timed_out()
    } else {
        Error(
            StatusCode::BAD_GATEWAY,
            "Resource provider unavailable".into(),
        )
    }
}
fn provider_url(base: &Option<Url>, path: &str) -> Result<Url, Error> {
    base.as_ref()
        .and_then(|base| base.join(path).ok())
        .ok_or_else(|| {
            Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Invalid resource provider configuration".into(),
            )
        })
}

impl ResourceSearch {
    async fn fetch(&self, url: Url, lang: Lang, deadline: Instant) -> Result<Vec<u8>, Error> {
        // One deadline covers connect, headers and the decompressed response body.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        let client = self
            .http
            .as_ref()
            .ok_or_else(|| Error(StatusCode::SERVICE_UNAVAILABLE, "Search unavailable".into()))?;
        let mut response = client
            .get(url)
            .header(
                reqwest::header::ACCEPT_LANGUAGE,
                match lang {
                    Lang::Zh => "zh-TW,zh;q=0.9",
                    Lang::En => "en",
                },
            )
            .timeout(self.request_timeout.min(remaining))
            .send()
            .await
            .map_err(transport)?;
        if !response.status().is_success() {
            return Err(Error(
                StatusCode::BAD_GATEWAY,
                "Resource provider unavailable".into(),
            ));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BODY as u64)
        {
            return Err(invalid());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if chunk.len() > MAX_BODY - body.len() {
                return Err(invalid());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    async fn search(&self, search: &Search, engines: &[feeds::Provider]) -> Result<Results, Error> {
        let _slot = self.slots.try_acquire().map_err(|_| {
            Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Resource search is busy".into(),
            )
        })?;
        let deadline = Instant::now() + self.search_timeout;
        let (results, partial) = match search.kind {
            Kind::Movie => (self.movie(search, deadline).await?, false),
            Kind::Music => (self.music(search, deadline).await?, false),
            Kind::Magnet => self.magnets(search, deadline, engines).await?,
        };
        Ok(Results {
            kind: search.kind,
            results,
            partial,
        })
    }
}

async fn authorize(state: &AppState, username: &str, digest: &str) -> Result<(), Error> {
    let viewer = account::session_user(state, digest).await?;
    if viewer.username != username {
        return Err(Error::unauthorized());
    }
    if !plugins::enabled(state, username, PLUGIN_ID).await? {
        return Err(Error::forbidden());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewerScope {
    expected_user: String,
}

fn verify_user(expected_user: &str, user: &User) -> Result<(), Error> {
    if expected_user != user.username {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    Ok(())
}

async fn search(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Query(search): Query<Search>,
) -> Result<Json<Results>, Error> {
    verify_user(&search.expected_user, &user)?;
    let digest = account::session_digest(&headers)?;
    authorize(&state, &user.username, &digest).await?;
    search.validate()?;
    let service = state.plugins.service::<ResourceSearch>()?;
    let selection = if search.kind == Kind::Magnet {
        let settings = settings::load(&state.db, &user.username).await?;
        if search
            .settings_revision
            .as_deref()
            .is_some_and(|rev| rev != settings.revision)
        {
            return Err(settings::changed());
        }
        let engines = settings.engines(&service, search.provider)?;
        Some((settings.revision, engines))
    } else {
        None
    };
    let engines = selection
        .as_ref()
        .map_or(&[][..], |(_, engines)| engines.as_slice());
    let result = service.search(&search, engines).await;
    authorize(&state, &user.username, &digest).await?;
    if let Some((revision, _)) = selection
        && revision != settings::load(&state.db, &user.username).await?.revision
    {
        return Err(settings::changed());
    }
    result.map(Json)
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/resource-search", get(search))
        .route("/api/resource-search/health", post(health::check))
        .merge(settings::routes())
        .layer(DefaultBodyLimit::max(12 * 1024))
}
