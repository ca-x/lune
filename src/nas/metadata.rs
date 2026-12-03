//! Look up one selected video on behalf of its viewer. Scans and streams never enter this module.
use super::{access, index};
use crate::{
    AppState, Error,
    account::User,
    discovery::{self, DataRoute, DoubanCatalog, DoubanFailure},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::OnceCell;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/nas/items/{id}/metadata", get(lookup).post(bind))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    source: String,
    route: Option<DataRoute>,
    #[serde(default)]
    candidates: bool,
    expected_user: Option<String>,
}

async fn video(
    state: &AppState,
    user: &User,
    id: &str,
    options: &Options,
    writing: bool,
) -> Result<(index::Item, Value), Error> {
    access(state, user, writing).await?;
    if options
        .expected_user
        .as_ref()
        .is_some_and(|u| u != &user.username)
    {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    let config = state.config().await?;
    state
        .plugins
        .service::<DoubanCatalog>()?
        .require(state, &user.username, &config)
        .await?;
    let item = index::item(&state.db, &options.source, id).await?;
    if item.kind != "video" {
        return Err(Error::bad("Metadata requires a video"));
    }
    Ok((item, config))
}

static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:18[89]|19\d|20\d)\d").expect("year expression"));
static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)(?:^|[\s._\[({-])(?:s\d{1,2}e\d{1,3}|\d{3,4}[pi]|2160p|4k|uhd|web[\s._-]?(?:dl|rip)|blu[\s._-]?ray|bd[\s._-]?rip|x26[45]|h[\s._-]?26[45]|hevc|remux|hdr(?:10\+?)?|dolby[\s._-]?vision|douban(?:id)?[\s.:_-]*\d+)(?:$|[^a-z0-9])|第[零〇一二三四五六七八九十百\d]+[季集]").expect("release expression")
});
static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s._\[-])s\d{1,2}e\d{1,3}|第[零〇一二三四五六七八九十百\d]+[季集]")
        .expect("episode expression")
});
#[derive(Serialize)]
struct Search {
    title: String,
    year: Option<String>,
    kind: &'static str,
}
fn search_name(name: &str) -> Search {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut end = RELEASE.find(stem).map_or(stem.len(), |m| m.start());
    // A leading number can be the title itself (1917, 2001 A Space Odyssey).
    let year = YEAR
        .find_iter(&stem[..end])
        .filter(|m| {
            let before = &stem[..m.start()];
            before.chars().any(char::is_alphanumeric)
                && !before.ends_with(|c: char| c.is_ascii_alphanumeric())
                && !stem[m.end()..].starts_with(|c: char| c.is_ascii_alphanumeric())
        })
        .last();
    if let Some(m) = year {
        end = m.start();
    }
    let title = stem[..end]
        .trim_matches(|c: char| c.is_whitespace() || "._-([{（【)]}）】".contains(c))
        .replace(['.', '_'], " ");
    Search {
        title: title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(120)
            .collect(),
        year: year.map(|m| m.as_str().to_owned()),
        kind: if EPISODE.is_match(stem) {
            "tv"
        } else {
            "movie"
        },
    }
}
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}
#[derive(Clone, Debug, Serialize)]
struct Candidate {
    id: String,
    title: String,
    year: String,
    alias: String,
    kind: String,
}
fn short(v: &Value, cap: usize) -> String {
    match v {
        Value::String(s) => s.trim().chars().take(cap).collect(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn suggestions(raw: &Value) -> Result<Vec<Candidate>, Error> {
    let rows = raw
        .as_array()
        .ok_or_else(|| Error(StatusCode::BAD_GATEWAY, "Invalid Douban suggestions".into()))?;
    let mut hits: Vec<Candidate> = Vec::new();
    if rows.len() > 32 {
        return Err(Error(
            StatusCode::BAD_GATEWAY,
            "Too many Douban suggestions".into(),
        ));
    }
    if rows.iter().any(|row| {
        row["type"]
            .as_str()
            .is_none_or(|kind| kind.trim().is_empty())
    }) {
        return Err(Error(
            StatusCode::BAD_GATEWAY,
            "Invalid Douban suggestions".into(),
        ));
    }
    for row in rows {
        let id = short(&row["id"], 17);
        let title = short(&row["title"], 160);
        let kind = row["type"].as_str().unwrap_or("");
        if !valid_id(&id)
            || title.is_empty()
            || !matches!(kind, "movie" | "tv")
            || hits.iter().any(|h| h.id == id)
        {
            continue;
        }
        hits.push(Candidate {
            id,
            title,
            year: short(&row["year"], 8),
            alias: short(&row["sub_title"], 160),
            kind: kind.into(),
        });
    }
    Ok(hits)
}
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn exact<'a>(search: &Search, hits: &'a [Candidate]) -> Option<&'a str> {
    let title = fold(&search.title);
    if title.is_empty() {
        return None;
    }
    let mut matching = hits.iter().filter(|h| {
        (fold(&h.title) == title || fold(&h.alias) == title)
            && search.year.as_ref().is_none_or(|y| *y == h.year)
    });
    let first = matching.next()?;
    matching.next().is_none().then_some(&first.id)
}

// Resolve permissions and the actual destination before every cache read. Neither cache keys nor upstream headers are logged.
struct Entry {
    created: Instant,
    hits: Arc<OnceCell<SearchResult>>,
}
struct SearchResult {
    finished: Instant,
    value: Result<Vec<Candidate>, DoubanFailure>,
}
static SEARCHES: LazyLock<Mutex<HashMap<[u8; 32], Entry>>> = LazyLock::new(Mutex::default);
fn slot(key: [u8; 32]) -> Result<Arc<OnceCell<SearchResult>>, Error> {
    let mut m = SEARCHES.lock().map_err(Error::internal)?;
    m.retain(|_, e| {
        Arc::strong_count(&e.hits) > 1
            || e.hits.get().is_some_and(|r| {
                r.finished.elapsed() < Duration::from_secs(if r.value.is_ok() { 120 } else { 5 })
            })
    });
    if let Some(e) = m.get(&key) {
        return Ok(e.hits.clone());
    }
    if m.len() >= 32 {
        let oldest = m
            .iter()
            .filter(|(_, e)| Arc::strong_count(&e.hits) == 1)
            .min_by_key(|(_, e)| e.created)
            .map(|(k, _)| *k);
        if let Some(old) = oldest {
            m.remove(&old);
        } else {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many metadata lookups".into(),
            ));
        }
    }
    let hits = Arc::new(OnceCell::new());
    m.insert(
        key,
        Entry {
            created: Instant::now(),
            hits: hits.clone(),
        },
    );
    Ok(hits)
}
fn lookup_key(user: &str, route: DataRoute, request: &reqwest::Request) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update([route as u8]);
    for value in [user.as_bytes(), request.url().as_str().as_bytes()]
        .into_iter()
        .chain(
            request
                .headers()
                .iter()
                .flat_map(|(k, v)| [k.as_str().as_bytes(), v.as_bytes()]),
        )
    {
        hash.update(value.len().to_le_bytes());
        hash.update(value);
    }
    hash.finalize().into()
}
async fn cached(
    user: &str,
    route: DataRoute,
    request: reqwest::Request,
) -> Result<Vec<Candidate>, DoubanFailure> {
    let key = lookup_key(user, route, &request);
    let cell = slot(key)?;
    cell.get_or_init(|| async {
        let value = discovery::read_suggestions(route, request)
            .await
            .and_then(|raw| suggestions(&raw).map_err(DoubanFailure::unavailable));
        SearchResult {
            finished: Instant::now(),
            value,
        }
    })
    .await
    .value
    .clone()
}
async fn lookup(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Options>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let (item, cfg) = video(&s, &u, &id, &q, false).await?;
    let search = search_name(&item.name);
    let suppressed = item.match_overridden && item.douban_id.is_none();
    let should_search =
        !search.title.is_empty() && (q.candidates || (item.douban_id.is_none() && !suppressed));
    let mut hits = Vec::new();
    // A personal custom prefix is browser-only. The server never accepts its URL or falls back to a different route.
    let personal = q.route == Some(DataRoute::Custom);
    if personal {
        if !crate::plugins::enabled(&s, &u.username, "douban-data").await? {
            return Err(Error::forbidden());
        }
    } else if should_search || q.route.is_some_and(|r| r != DataRoute::Site) {
        let routes =
            discovery::douban_suggestions(&s, &u.username, &cfg, q.route, &search.title).await?;
        if should_search {
            let result = routes
                .load(&cfg, |route, request| cached(&u.username, route, request))
                .await;
            let live = crate::account::session_user(&s, &crate::account::session_digest(&headers)?)
                .await?;
            if live.username != u.username {
                return Err(Error::unauthorized());
            }
            let (current, config) = video(&s, &live, &id, &q, false).await?;
            let current_routes =
                discovery::douban_suggestions(&s, &live.username, &config, q.route, &search.title)
                    .await?;
            if current.name != item.name
                || current.douban_id != item.douban_id
                || current.match_overridden != item.match_overridden
                || current_routes != routes
            {
                return Err(Error(
                    StatusCode::CONFLICT,
                    "Metadata lookup changed".into(),
                ));
            }
            hits = result?;
        }
    }
    let matched = item.douban_id.as_deref().or_else(|| {
        if suppressed {
            None
        } else {
            exact(&search, &hits)
        }
    });
    Ok(Json(
        json!({"search":search,"boundId":item.douban_id,"matchId":matched,"suppressed":suppressed,"browserSearch":personal && should_search,"candidates":hits}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    douban_id: Value,
}
async fn bind(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Options>,
    headers: HeaderMap,
    Json(b): Json<Binding>,
) -> Result<Json<Value>, Error> {
    let (item, _) = video(&s, &u, &id, &q, true).await?;
    let value = match &b.douban_id {
        Value::Null => None,
        Value::String(id) if valid_id(id) => Some(id.as_str()),
        _ => return Err(Error::bad("Invalid Douban ID")),
    };
    index::set_match_guarded(&s, &u, &headers, &item.source_id, &item.id, value).await?;
    Ok(Json(json!({"doubanId":value})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_release_info_without_losing_numeric_titles() {
        for (file, title, year, kind) in [
            ("1917.2019.1080p.mkv", "1917", Some("2019"), "movie"),
            (
                "2001.A.Space.Odyssey.1968.BluRay.mkv",
                "2001 A Space Odyssey",
                Some("1968"),
                "movie",
            ),
            (
                "流浪地球2（2023）.2160p.mp4",
                "流浪地球2",
                Some("2023"),
                "movie",
            ),
            ("黑暗荣耀.S01E01.WEB-DL.mkv", "黑暗荣耀", None, "tv"),
            ("月球 [douban-1292052].mp4", "月球", None, "movie"),
        ] {
            let s = search_name(file);
            assert_eq!(
                (s.title.as_str(), s.year.as_deref(), s.kind),
                (title, year, kind),
                "{file}"
            );
        }
    }
    #[test]
    fn aliases_require_unique_subject_and_compatible_year() {
        let raw = json!([
            {"id":"17","type":"movie","title":"月球","sub_title":"Moon","year":"2009"},
            {"id":"17","type":"movie","title":"月球","year":"2009"},
            {"id":"21","type":"movie","title":"Moon","year":"2020"},
            {"id":"22","type":"celebrity","title":"Moon","year":"2009"},
            {"id":"3/../../x","type":"movie","title":"Moon","year":"2009"}
        ]);
        let all = suggestions(&raw).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(exact(&search_name("Moon.2009.mp4"), &all), Some("17"));
        assert_eq!(exact(&search_name("Moon.2020.mp4"), &all), Some("21"));
        assert_eq!(exact(&search_name("Moon.mp4"), &all), None);
        assert_eq!(exact(&search_name("Moon.2024.mp4"), &all), None);
        assert!(suggestions(&json!(vec![raw; 33])).is_err());
        assert!(suggestions(&json!([{}])).is_err());
        assert!(
            suggestions(&json!([{"type":"celebrity"}]))
                .unwrap()
                .is_empty()
        );
    }
}
