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
static NEXT_REQUEST: tokio::sync::Mutex<Option<tokio::time::Instant>> =
    tokio::sync::Mutex::const_new(None);
const MAX_SEARCHES: usize = 1024;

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
    #[serde(skip)]
    season: Option<u32>,
}

fn search_name(name: &str) -> Search {
    if let Some((title, year)) = quoted_movie_title(name) {
        return Search {
            title: clean_title(title),
            year: Some(year.to_owned()),
            kind: "movie",
            season: None,
        };
    }
    let query = SimpleParser.parse(name);
    let (mut title, mut year) = query.as_ref().map_or_else(
        || (String::new(), None),
        |query| {
            (
                clean_title(&query.title),
                query.year.map(|year| year.to_string()),
            )
        },
    );
    if let Some((name, embedded)) = year_suffix(&title) {
        year.get_or_insert_with(|| embedded.to_owned());
        title = name.to_owned();
    }
    Search {
        title,
        year,
        kind: if query
            .as_ref()
            .is_some_and(|query| query.kind != MediaKind::Movie)
        {
            "tv"
        } else {
            "movie"
        },
        season: query.and_then(|query| query.season),
    }
}

fn year_suffix(title: &str) -> Option<(&str, &str)> {
    static YEAR: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(\p{Han}{2,})((?:19|20)\d{2})$").expect("joined release year pattern")
    });
    let captures = YEAR.captures(title)?;
    Some((captures.get(1)?.as_str(), captures.get(2)?.as_str()))
}

fn quoted_movie_title(path: &str) -> Option<(&str, &str)> {
    static TITLES: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^\[((?:18|19|20)\d{2})(?:\]|\[)[\[［]([^\]］\[]+)[\]］]")
            .expect("year and title tags")
    });
    let tags = TITLES.captures(path.rsplit('/').next()?)?;
    Some((tags.get(2)?.as_str().trim(), tags.get(1)?.as_str()))
}

pub(super) fn clean_title(title: &str) -> String {
    static RELEASE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:[\s._-]+(?:未删减|无删减|加长版|完整版|国粤|国英|中英|国语|粤语|双语|双字|中字|无水印)|(?:未删减版?|无删减版?)$|[0-9]+[-~至][0-9]+季全.*$)")
            .expect("release suffix pattern")
    });
    let title = RELEASE
        .find(title)
        .map_or(title, |suffix| &title[..suffix.start()]);
    title.trim().chars().take(120).collect()
}

fn search_item(item: &index::Item) -> Search {
    let mut search = if item.kind == "video" {
        search_path(&item.path, item.series_id.is_some())
    } else {
        search_name(&item.name)
    };
    if item.series_id.is_some() {
        search.kind = "tv";
    }
    search
}

pub(crate) fn indexed_year(kind: &str, path: &str) -> Option<i32> {
    let search = match kind {
        "video" => search_path(path, false),
        "folder" => search_name(path.rsplit('/').next()?),
        _ => return None,
    };
    search.year?.parse().ok()
}

fn search_path(path: &str, series: bool) -> Search {
    let mut search = search_name(path);
    if let Some((ancestors, _)) = path.rsplit_once('/') {
        let mut folders = ancestors.rsplit('/');
        if series
            && let Some(season) = folders
                .clone()
                .next()
                .and_then(super::series::season_folder)
        {
            folders.next();
            if let Some(show) = folders
                .next()
                .map(search_name)
                .filter(|show| !show.title.is_empty())
            {
                search.title = show.title;
                search.year = show.year.or(search.year);
                search.season = Some(season);
                return search;
            }
        }
        for name in folders {
            if generic_component(name) {
                continue;
            }
            let folder = search_name(name);
            if folder.title.is_empty() || generic_component(&folder.title) {
                continue;
            }
            if search.title.is_empty() || generic_component(&search.title) {
                search.title = folder.title;
                search.year = folder.year.or(search.year);
            } else if let Some(local_title) = bilingual_local_title(&folder, &search) {
                search.title = local_title.to_owned();
                search.year = search.year.or(folder.year);
            }
            break;
        }
    }
    search
}

fn bilingual_local_title<'a>(folder: &'a Search, file: &Search) -> Option<&'a str> {
    let split = folder.title.find(|c: char| c.is_ascii_alphabetic())?;
    let (local, original) = folder.title.split_at(split);
    let local = local.trim_end_matches([' ', '.', '-', '_']);
    (local
        .chars()
        .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
        && (file.year.is_none() || folder.year.is_none() || file.year == folder.year)
        && normalize(&file.title) == normalize(original))
    .then_some(local)
}

fn normalize(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn generic_component(name: &str) -> bool {
    static GENERIC: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)^(?:movies?|films?|videos?|feature|main|full|stream|bdmv|video_ts|extras?|影片|电影|正片|视频|合集|原盘|花絮|(?:cd|dis[ck]|part|title|片段|光盘)[\s._-]*\d+|(?:\d{3,4}p|4k|uhd|remux|bluray|web-dl)(?:$|[\s._-].*)|\d{1,3}|0\d{4})$"
    ).expect("static generic media path pattern")
    });
    GENERIC.is_match(name.trim())
}

pub(super) fn display_title(item: &index::Item) -> Option<String> {
    if item.kind != "video" {
        return None;
    }
    let search = search_item(item);
    if search.title.is_empty() {
        return None;
    }
    if let Some(query) = SimpleParser.parse(&item.path)
        && let (Some(season), Some(episode)) = (query.season, query.episode)
    {
        return Some(format!("{} · S{season:02}E{episode:02}", search.title));
    }
    Some(search.title)
}

fn suggestions(raw: &Value) -> Result<Vec<Candidate>, Error> {
    let cards;
    let mobile = raw
        .get("subjects")
        .map_or(&raw["items"], |section| &section["items"]);
    let rows = if let Some(items) = mobile.as_array().filter(|items| items.len() <= 32) {
        cards = Value::Array(items.iter().filter_map(|item| {
            let kind = item["target_type"].as_str()?;
            if item["layout"] != "subject" || !matches!(kind, "movie" | "tv") {
                return None;
            }
            let target = &item["target"];
            Some(json!({"id":target["id"],"title":target["title"],"type":kind,
                "year":target["year"],"sub_title":target["original_title"],"img":target["cover_url"]}))
        }).collect());
        &cards
    } else {
        raw
    };
    mediascrape::providers::douban::suggestions(rows)
        .map_err(|_| Error::upstream("Invalid Douban suggestions"))
}

fn exact<'a>(search: &Search, hits: &'a [Candidate]) -> Option<&'a str> {
    let kind = Some(search.kind);
    let find = |title| exact_candidate(title, search.year.as_deref(), kind, hits);
    let season = search.season.filter(|_| search.kind == "tv");
    let arabic;
    let chinese;
    let season_match = if let Some(season) = season {
        arabic = format!("{} 第{season}季", search.title);
        chinese = ["一", "二", "三", "四", "五", "六", "七", "八", "九", "十"]
            .get(season.wrapping_sub(1) as usize)
            .map(|number| format!("{} 第{number}季", search.title));
        match (find(&arabic), chinese.as_deref().and_then(find)) {
            (Some(a), Some(b)) if a.id != b.id => return None,
            (a, b) => a.or(b),
        }
    } else {
        None
    };
    if let Some(hit) = season_match.or_else(|| {
        matches!(season, None | Some(1))
            .then(|| find(&search.title))
            .flatten()
    }) {
        return Some(hit.id.as_str());
    }
    if season.is_some() {
        return None;
    }
    let [Some(title), Some(without_number)] = numbered_title_variants(&search.title) else {
        return None;
    };
    match (find(&title), find(&without_number)) {
        (Some(a), Some(b)) if a.id != b.id => None,
        (a, b) => a.or(b).map(|hit| hit.id.as_str()),
    }
}

fn numbered_title_variants(title: &str) -> [Option<String>; 2] {
    static NUMBERED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(\p{Han}{2,})([0-9]{1,2})之(\p{Han}{3,})$")
            .expect("numbered title pattern")
    });
    let Some(captures) = NUMBERED.captures(title) else {
        return [None, None];
    };
    [
        Some(format!("{}{} {}", &captures[1], &captures[2], &captures[3])),
        Some(format!("{}之{}", &captures[1], &captures[3])),
    ]
}

fn subject_aliases(raw: &Value, candidate: &Candidate) -> Result<Vec<Candidate>, Error> {
    if raw["id"].as_str() != Some(candidate.id.as_str())
        && raw["id"]
            .as_u64()
            .is_none_or(|id| id.to_string() != candidate.id)
    {
        return Err(Error::upstream("Invalid Douban subject ID"));
    }
    let aliases = raw["aka"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let mut hits = Vec::new();
    for alias in raw["original_title"]
        .as_str()
        .into_iter()
        .chain(aliases)
        .take(25)
    {
        if !alias.is_empty() {
            let mut hit = candidate.clone();
            hit.alias = alias.chars().take(160).collect();
            hits.push(hit);
        }
    }
    Ok(hits)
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
static LAST_GOOD: LazyLock<moka::future::Cache<[u8; 32], Arc<Vec<Candidate>>>> =
    LazyLock::new(|| {
        moka::future::Cache::builder()
            .max_capacity(512)
            .time_to_live(Duration::from_secs(24 * 3600))
            .build()
    });
fn slot(key: [u8; 32]) -> Result<Arc<OnceCell<SearchResult>>, Error> {
    let mut m = SEARCHES.lock().map_err(Error::internal)?;
    m.retain(|_, e| {
        Arc::strong_count(&e.hits) > 1
            || e.hits.get().is_some_and(|r| {
                r.finished.elapsed()
                    < Duration::from_secs(match &r.value {
                        Ok(hits) if !hits.is_empty() => 6 * 3600,
                        Ok(_) => 5 * 60,
                        Err(_) => 10,
                    })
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
    subject: Option<&Candidate>,
) -> Result<Vec<Candidate>, DoubanFailure> {
    let key = lookup_key(user, route, &request);
    let cell = slot(key)?;
    let result = cell
        .get_or_init(|| async {
            let _permit = UPSTREAM.acquire().await;
            {
                let mut next = NEXT_REQUEST.lock().await;
                if let Some(ready) = *next {
                    tokio::time::sleep_until(ready).await;
                }
                *next = Some(tokio::time::Instant::now() + Duration::from_millis(450));
            }
            let value = discovery::read_suggestions(route, request)
                .await
                .and_then(|raw| {
                    match subject {
                        Some(candidate) => subject_aliases(&raw, candidate),
                        None => suggestions(&raw),
                    }
                    .map_err(DoubanFailure::unavailable)
                });
            if let Ok(hits) = &value {
                if hits.is_empty() {
                    LAST_GOOD.invalidate(&key).await;
                } else {
                    LAST_GOOD.insert(key, Arc::new(hits.clone())).await;
                }
            }
            SearchResult {
                finished: Instant::now(),
                value,
            }
        })
        .await;
    if result.value.as_ref().is_err_and(transient)
        && let Some(previous) = LAST_GOOD.get(&key).await
    {
        return Ok(previous.as_ref().clone());
    }
    result.value.clone()
}

fn transient(error: &DoubanFailure) -> bool {
    match error {
        DoubanFailure::Unavailable(_) => true,
        DoubanFailure::UpstreamStatus { status, .. } => {
            *status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
        }
        DoubanFailure::Local(_) => false,
    }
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
            discovery::douban_suggestions(&s, &u.username, &cfg, q.route, &search.title, false)
                .await?;
        if should_search {
            let result = routes
                .load(&cfg, |route, request| {
                    cached(&u.username, route, request, None)
                })
                .await;
            let fallback = if result
                .as_ref()
                .is_ok_and(|hits| exact(&search, hits).is_some())
            {
                None
            } else {
                Some(
                    discovery::douban_suggestions(
                        &s,
                        &u.username,
                        &cfg,
                        q.route,
                        &search.title,
                        true,
                    )
                    .await?,
                )
            };
            let more = match &fallback {
                Some(fallback) => Some(
                    fallback
                        .load(&cfg, |route, request| {
                            cached(&u.username, route, request, None)
                        })
                        .await,
                ),
                None => None,
            };
            hits = match more {
                Some(Ok(more)) => {
                    let mut hits = result.unwrap_or_default();
                    for candidate in more {
                        if !hits.iter().any(|hit| hit.id == candidate.id) {
                            hits.push(candidate);
                        }
                    }
                    hits
                }
                Some(Err(error)) if result.as_ref().is_ok_and(Vec::is_empty) => return Err(error),
                _ => result?,
            };
            if exact(&search, &hits).is_none() {
                verify_subject_aliases(&s, &u.username, &cfg, q.route, &search, &mut hits).await?;
            }
            let live = crate::account::session_user(&s, &crate::account::session_digest(&headers)?)
                .await?;
            if live.username != u.username {
                return Err(Error::unauthorized());
            }
            let (current, config) = authorized_item(&s, &live, &id, &q, false).await?;
            let current_routes = discovery::douban_suggestions(
                &s,
                &live.username,
                &config,
                q.route,
                &search.title,
                false,
            )
            .await?;
            let fallback_changed = if let Some(fallback) = &fallback {
                discovery::douban_suggestions(
                    &s,
                    &live.username,
                    &config,
                    q.route,
                    &search.title,
                    true,
                )
                .await?
                    != *fallback
            } else {
                false
            };
            if current.name != item.name
                || current.path != item.path
                || current.series_id != item.series_id
                || current.douban_id != item.douban_id
                || current.match_overridden != item.match_overridden
                || current_routes != routes
                || fallback_changed
            {
                return Err(Error(
                    StatusCode::CONFLICT,
                    "Metadata lookup changed".into(),
                ));
            }
        }
    }
    Ok(Json(match_result(
        &item,
        &search,
        &hits,
        personal && should_search,
    )))
}

async fn verify_subject_aliases(
    state: &AppState,
    username: &str,
    config: &Value,
    route: Option<DataRoute>,
    search: &Search,
    hits: &mut [Candidate],
) -> Result<(), Error> {
    let eligible = hits.iter_mut().filter(|hit| {
        hit.kind == search.kind && search.year.as_deref().is_none_or(|year| year == hit.year)
    });
    let requests = eligible.take(3).map(|hit| async move {
        let routes = discovery::douban_suggestion_subject(
            state, username, config, route, &hit.kind, &hit.id,
        )
        .await?;
        if let Ok(aliases) = routes
            .load(config, |route, request| {
                cached(username, route, request, Some(hit))
            })
            .await
            && let Some(alias) = aliases
                .into_iter()
                .find(|alias| exact(search, std::slice::from_ref(alias)).is_some())
        {
            hit.alias = alias.alias;
        }
        Ok::<(), Error>(())
    });
    futures_util::future::try_join_all(requests).await?;
    Ok(())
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
    let browser_fallback =
        browser_search.then(|| discovery::douban_title_search(&search.title).to_string());
    json!({"search":search,"boundId":item.douban_id,"matchId":matched,"suppressed":suppressed,"browserSearch":browser_search,"browserTarget":browser_target,"browserFallback":browser_fallback,"candidates":hits})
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
            modified: String::new(),
            local_year: None,
            series_id: None,
            douban_id: None,
            match_overridden: false,
        };
        let search = search_item(&episode);
        assert_eq!((search.title.as_str(), search.kind), ("黑暗荣耀", "tv"));
        let hits = suggestions(&json!([
            {"id":"17", "type":"movie", "title":"黑暗荣耀"},
            {"id":"19", "type":"tv", "title":"黑暗荣耀 第二季"}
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
