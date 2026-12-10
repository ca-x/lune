//! Resolve NAS metadata for a viewer through their authorized Douban data routes.
use super::{access, index};
use crate::{
    AppState, Error,
    account::User,
    discovery::{self, DataRoute, DoubanCatalog, DoubanFailure},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use mediascrape::{
    FilenameParser, MediaKind, SimpleParser,
    providers::douban::{Candidate, exact_candidate, suggestion_url, valid_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{OnceCell, Semaphore};

static UPSTREAM: Semaphore = Semaphore::const_new(8);
const MAX_SEARCHES: usize = 96;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/nas/items/{id}/metadata", get(lookup).post(bind))
        .route(
            "/api/nas/items/{id}/metadata/match",
            post(match_browser_candidates).layer(DefaultBodyLimit::max(256 * 1024)),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    source: String,
    route: Option<DataRoute>,
    #[serde(default)]
    candidates: bool,
    #[serde(default)]
    preview: bool,
    expected_user: Option<String>,
}

async fn authorized_item(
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
    if item.kind != "video" && !(item.is_dir && options.preview && !writing) {
        return Err(Error::bad("Metadata requires a video"));
    }
    Ok((item, config))
}

#[derive(Serialize)]
struct Search {
    title: String,
    year: Option<String>,
    kind: &'static str,
}

fn search_name(name: &str) -> Search {
    let query = SimpleParser.parse(name);
    Search {
        title: query
            .as_ref()
            .map_or_else(String::new, |query| query.title.chars().take(120).collect()),
        year: query
            .as_ref()
            .and_then(|query| query.year)
            .map(|year| year.to_string()),
        kind: if query.is_some_and(|query| query.kind != MediaKind::Movie) {
            "tv"
        } else {
            "movie"
        },
    }
}

fn search_item(item: &index::Item) -> Search {
    let name = if item.kind == "video" {
        &item.path
    } else {
        &item.name
    };
    search_name(name)
}

pub(super) fn display_title(item: &index::Item) -> Option<String> {
    if item.kind != "video" {
        return None;
    }
    let query = SimpleParser.parse(&item.path)?;
    if query.title.is_empty() {
        return None;
    }
    match (query.season, query.episode) {
        (Some(season), Some(episode)) => {
            Some(format!("{} · S{season:02}E{episode:02}", query.title))
        }
        _ => Some(query.title),
    }
}

fn suggestions(raw: &Value) -> Result<Vec<Candidate>, Error> {
    mediascrape::providers::douban::suggestions(raw)
        .map_err(|_| Error::upstream("Invalid Douban suggestions"))
}

fn exact<'a>(search: &Search, hits: &'a [Candidate]) -> Option<&'a str> {
    let kind = (search.kind == "tv").then_some("tv");
    exact_candidate(&search.title, search.year.as_deref(), kind, hits).map(|hit| hit.id.as_str())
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
    if m.len() >= MAX_SEARCHES {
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
        let _permit = UPSTREAM.acquire().await;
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
    let (item, cfg) = authorized_item(&s, &u, &id, &q, false).await?;
    let search = search_item(&item);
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
            let (current, config) = authorized_item(&s, &live, &id, &q, false).await?;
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
    Ok(Json(match_result(
        &item,
        &search,
        &hits,
        personal && should_search,
    )))
}

// A custom proxy's address stays in the browser. Only its bounded suggestion rows
// are returned to LUNE so all transport modes use the same mediascrape matcher.
async fn match_browser_candidates(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Options>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    if q.route != Some(DataRoute::Custom)
        || !crate::plugins::enabled(&s, &u.username, "douban-data").await?
    {
        return Err(Error::forbidden());
    }
    let (item, _) = authorized_item(&s, &u, &id, &q, false).await?;
    let hits = suggestions(&raw).map_err(|_| Error::bad("Invalid Douban suggestions"))?;
    let search = search_item(&item);
    Ok(Json(match_result(&item, &search, &hits, false)))
}

fn match_result(
    item: &index::Item,
    search: &Search,
    hits: &[Candidate],
    browser_search: bool,
) -> Value {
    let suppressed = item.match_overridden && item.douban_id.is_none();
    let matched = item.douban_id.as_deref().or_else(|| {
        if suppressed {
            None
        } else {
            exact(search, hits)
        }
    });
    let browser_target = browser_search.then(|| suggestion_url(&search.title).to_string());
    json!({"search":search,"boundId":item.douban_id,"matchId":matched,"suppressed":suppressed,"browserSearch":browser_search,"browserTarget":browser_target,"candidates":hits})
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
    let (item, _) = authorized_item(&s, &u, &id, &q, true).await?;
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
    fn numbered_episode_uses_show_folder_and_keeps_match_type() {
        let episode = index::Item {
            id: String::new(),
            source_id: String::new(),
            path: "剧集/黑暗荣耀/Season 2/03.mkv".into(),
            name: "03.mkv".into(),
            kind: "video".into(),
            is_dir: false,
            parent_id: None,
            size: 10,
            local_year: None,
            series_id: None,
            douban_id: None,
            match_overridden: false,
        };
        let search = search_item(&episode);
        assert_eq!((search.title.as_str(), search.kind), ("黑暗荣耀", "tv"));
        let hits = suggestions(&json!([
            {"id":"17", "type":"movie", "title":"黑暗荣耀"},
            {"id":"19", "type":"tv", "title":"黑暗荣耀"}
        ]))
        .unwrap();
        assert_eq!(exact(&search, &hits), Some("19"));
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
