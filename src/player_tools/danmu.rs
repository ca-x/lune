use std::{num::NonZeroU64, sync::LazyLock, time::Duration};

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use url::Url;

use super::{AppState, Error, Reply};

const MAX_RESPONSE: usize = 8 * 1024 * 1024;
static REQUESTS: Semaphore = Semaphore::const_new(4);

/// Built-in dandanplay-compatible service used unless a custom one is set.
pub(super) const DEFAULT_API: (&str, &str) = ("https://smonedanmu.vercel.app", "smonetv");

/// One dandanplay-compatible endpoint: `<base>/<token>/api/v2` (token optional).
#[derive(Clone)]
struct Endpoint {
    base: Url,
}
impl Endpoint {
    fn new(address: &str, token: Option<&str>) -> Option<Self> {
        let token = token.unwrap_or("").trim();
        let mut base = Url::parse(address.trim()).ok()?;
        if !matches!(base.scheme(), "https" | "http")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || matches!(token, "." | "..")
        {
            return None;
        }
        {
            let mut path = base.path_segments_mut().ok()?;
            path.pop_if_empty();
            if !token.is_empty() {
                path.push(token);
            }
            path.extend(["api", "v2"]);
        }
        Some(Self { base })
    }
}

pub(super) struct Provider {
    endpoint: Endpoint,
    timeout: Duration,
}
impl Provider {
    pub(super) fn configured(config: &Value) -> Option<Self> {
        let cfg = &config["DanmuApiConfig"];
        if cfg["enabled"] != true {
            return None;
        }
        let (address, token) = match cfg["useCustomApi"].as_bool().unwrap_or(false) {
            true => (cfg["customApiUrl"].as_str()?, cfg["customToken"].as_str()),
            false => (DEFAULT_API.0, Some(DEFAULT_API.1)),
        };
        Some(Self {
            endpoint: Endpoint::new(address, token)?,
            timeout: Duration::from_secs(cfg["timeout"].as_u64().unwrap_or(15).clamp(1, 30)),
        })
    }

    async fn fetch(
        &self,
        state: &AppState,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Value, Error> {
        let _permit = REQUESTS
            .try_acquire()
            .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "danmu_busy".into()))?;
        let mut url = self.endpoint.base.clone();
        url.path_segments_mut()
            .map_err(|_| upstream())?
            .extend(path);
        url.query_pairs_mut().extend_pairs(query.iter().copied());
        let mut response = state
            .http
            .get(url)
            .timeout(self.timeout)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| upstream())?;
        let mut data = Vec::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| upstream())? {
            if bytes.len() > MAX_RESPONSE - data.len() {
                return Err(upstream());
            }
            data.extend_from_slice(&bytes);
        }
        serde_json::from_slice(&data).map_err(|_| upstream())
    }

    async fn find(&self, state: &AppState, term: &str) -> Result<Vec<Show>, Error> {
        let data = self
            .fetch(state, &["search", "anime"], &[("keyword", term)])
            .await?;
        Ok(data["animes"]
            .as_array()
            .ok_or_else(upstream)?
            .iter()
            .filter_map(|item| {
                Some(Show {
                    anime_id: positive(&item["animeId"])?,
                    anime_title: label(&item["animeTitle"])?,
                    episodes: list(&item["episodes"]),
                })
            })
            .take(40)
            .collect())
    }

    async fn list_episodes(&self, state: &AppState, id: u64) -> Result<Vec<Episode>, Error> {
        let data = self
            .fetch(state, &["bangumi", &id.to_string()], &[])
            .await?;
        let episodes = &data["bangumi"]["episodes"];
        if !episodes.is_array() {
            return Err(upstream());
        }
        Ok(list(episodes))
    }
}
fn upstream() -> Error {
    Error(StatusCode::BAD_GATEWAY, "danmu_unavailable".into())
}
async fn provider(state: &AppState) -> Result<Provider, Error> {
    Provider::configured(&state.config().await?)
        .ok_or_else(|| Error(StatusCode::SERVICE_UNAVAILABLE, "danmu_disabled".into()))
}
fn keyword(value: &str) -> Result<&str, Error> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 180 {
        Err(Error::bad("invalid_title"))
    } else {
        Ok(value)
    }
}
fn positive(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
}
fn label(value: &Value) -> Option<String> {
    Some(value.as_str()?.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(180).collect())
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Show {
    anime_id: u64,
    anime_title: String,
    episodes: Vec<Episode>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    episode_id: u64,
    episode_title: String,
    number: Option<u64>,
}
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:第\s*([0-9]+)\s*[集话話]|\b(?:ep(?:isode)?\.?\s*|e)([0-9]+)\b|^([0-9]+)(?:\s|$))",
    )
    .expect("episode number pattern")
});
fn list(value: &Value) -> Vec<Episode> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ep| {
            let title = label(&ep["episodeTitle"]).unwrap_or_default();
            let number = positive(&ep["episodeNumber"]).or_else(|| {
                NUMBER
                    .captures(&title)?
                    .iter()
                    .skip(1)
                    .flatten()
                    .next()?
                    .as_str()
                    .parse()
                    .ok()
            });
            Some(Episode {
                episode_id: positive(&ep["episodeId"])?,
                episode_title: title,
                number,
            })
        })
        .take(1500)
        .collect()
}
fn matched(episodes: &[Episode], n: u32) -> Option<&Episode> {
    let mut numbered = episodes.iter().filter(|ep| ep.number == Some(n.into()));
    if let Some(ep) = numbered.next() {
        return numbered.next().is_none().then_some(ep);
    }
    if episodes.iter().all(|ep| ep.number.is_none()) {
        episodes.get(n.checked_sub(1)? as usize)
    } else {
        None
    }
}
#[derive(Deserialize)]
pub(super) struct Search {
    keyword: String,
}
pub(super) async fn search(State(state): State<AppState>, Query(q): Query<Search>) -> Reply {
    let term = keyword(&q.keyword)?;
    Ok(Json(
        json!({"animes": provider(&state).await?.find(&state,term).await?}),
    ))
}
#[derive(Deserialize)]
pub(super) struct ByShow {
    anime_id: NonZeroU64,
}
pub(super) async fn episodes(State(state): State<AppState>, Query(q): Query<ByShow>) -> Reply {
    Ok(Json(
        json!({"episodes":provider(&state).await?.list_episodes(&state,q.anime_id.get()).await?}),
    ))
}
#[derive(Deserialize)]
pub(super) struct Selection {
    episode_id: Option<NonZeroU64>,
    title: Option<String>,
    episode: Option<std::num::NonZeroU32>,
}
#[derive(Serialize)]
struct Comment {
    time: f64,
    text: String,
    color: String,
    mode: u8,
}
fn normalize(data: &Value) -> Result<Vec<Comment>, Error> {
    let mut comments: Vec<_> = data["comments"]
        .as_array()
        .ok_or_else(upstream)?
        .iter()
        .filter_map(|c| {
            let mut fields = c["p"].as_str()?.split(',');
            let time: f64 = fields.next()?.trim().parse().ok()?;
            let text = c["m"].as_str()?.trim();
            if !(0.0..=86400.0).contains(&time) || text.is_empty() || text.chars().count() > 180 {
                return None;
            }
            let mode = match fields.next() {
                Some("5") => 1,
                Some("4") => 2,
                _ => 0,
            };
            let rgb = fields
                .next()
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|v| *v <= 0xffffff)
                .unwrap_or(0xffffff);
            Some(Comment {
                time,
                text: text.into(),
                color: format!("#{rgb:06x}"),
                mode,
            })
        })
        .collect();
    comments.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.text.cmp(&b.text)));
    comments.dedup_by(|a, b| a.time == b.time && a.text == b.text);
    let stride = comments.len().div_ceil(12000).max(1);
    Ok(comments.into_iter().step_by(stride).collect())
}
pub(super) async fn comments(State(state): State<AppState>, Query(q): Query<Selection>) -> Reply {
    let provider = provider(&state).await?;
    let episode_id = if let Some(id) = q.episode_id {
        Some(id.get())
    } else {
        let title = keyword(q.title.as_deref().unwrap_or_default())?;
        let mut shows = provider
            .find(&state, title)
            .await?
            .into_iter()
            .filter(|s| s.anime_title.to_lowercase() == title.to_lowercase());
        if let Some(mut show) = shows.next()
            && shows.next().is_none()
        {
            if show.episodes.is_empty() {
                show.episodes = provider.list_episodes(&state, show.anime_id).await?;
            }
            matched(&show.episodes, q.episode.map_or(1, |n| n.get())).map(|e| e.episode_id)
        } else {
            None
        }
    };
    let items = if let Some(id) = episode_id {
        normalize(
            &provider
                .fetch(&state, &["comment", &id.to_string()], &[("format", "json")])
                .await?,
        )?
    } else {
        Vec::new()
    };
    Ok(Json(
        json!({"danmu":items,"total":items.len(),"episode_id":episode_id}),
    ))
}

#[derive(Deserialize)]
pub(super) struct Probe {
    url: String,
    token: Option<String>,
}
/// Admin connectivity check for a candidate server, reporting exactly the
/// server being configured (the built-in default is never substituted).
pub(super) async fn test(
    State(state): State<AppState>,
    axum::Extension(user): axum::Extension<crate::account::User>,
    Query(q): Query<Probe>,
) -> Reply {
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    let endpoint =
        Endpoint::new(&q.url, q.token.as_deref()).ok_or_else(|| Error::bad("invalid_url"))?;
    let timeout = Duration::from_secs(8);
    let probe = Provider { endpoint, timeout };
    let shows = probe.find(&state, "流浪地球").await;
    let (ok, count, error, first) = match shows {
        Ok(list) => (true, list.len(), None, list.first().map(|s| s.anime_id)),
        Err(error) => (false, 0, Some(error.1), None),
    };
    // Second probe: episode listing proves the bangumi route works too.
    let episodes_ok = match first {
        Some(id) => probe.list_episodes(&state, id).await.is_ok(),
        None => false,
    };
    Ok(Json(
        json!({"ok":ok,"count":count,"episodesOk":episodes_ok,"error":error}),
    ))
}
