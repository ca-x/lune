//! Per-viewer release reminders and episode updates, checked by the server while viewers are offline.
use std::time::Duration;

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
};
use chrono::{NaiveDate, Utc};
use futures_util::{StreamExt, stream};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, SelectExt, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Reply, User, now};
use crate::{
    AppState, Error, catalog,
    plugins::ViewerCheck,
    storage::{
        self,
        entities::{entry, viewer},
    },
};

const REMINDER: &str = "reminder";
const SERIES: &str = "tracked_series";
const NOTICE: &str = "tracking_notice";
const TMDB: &str = "https://api.themoviedb.org/3";
const PERIOD: Duration = Duration::from_secs(30 * 60);
const BATCH_SIZE: usize = 4;
const SWEEP_LIMIT: Duration = Duration::from_secs(30);
type Position = (String, String, String);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tracking", get(index))
        .route(
            "/api/tracking/series",
            put(add_series).delete(remove_series),
        )
        .route(
            "/api/tracking/releases",
            put(add_release).delete(remove_release),
        )
        .route("/api/tracking/read", put(mark_read))
}

/// Start after database initialization. The first sweep also catches releases missed during downtime.
pub(crate) fn start(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut after = None;
        loop {
            let delay = match sweep(&state, TMDB, after.as_ref()).await {
                Ok(next) => {
                    after = next;
                    if after.is_none() {
                        PERIOD
                    } else {
                        Duration::from_millis(100)
                    }
                }
                Err(error) => {
                    tracing::warn!(status = %error.0, "tracking sweep deferred");
                    Duration::from_secs(30)
                }
            };
            tokio::time::sleep(delay).await;
        }
    })
}

async fn index(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    let tx = super::read_snapshot(&state.db).await?;
    let series = storage::items(&tx, &user.username, SERIES).await?;
    let releases = storage::items(&tx, &user.username, REMINDER).await?;
    let mut notifications = storage::items(&tx, &user.username, NOTICE).await?;
    notifications.retain(|key, _| {
        key.strip_prefix("reminder:")
            .is_some_and(|k| releases.contains_key(k))
            || key
                .strip_prefix("tracked_series:")
                .is_some_and(|k| series.contains_key(k))
    });
    tx.commit().await?;
    Ok(Json(
        json!({"series":series,"releases":releases,"notifications":notifications}),
    ))
}

#[derive(Deserialize)]
struct TitleKey {
    key: String,
    #[serde(flatten)]
    viewer: ViewerCheck,
}
fn parts(key: &str) -> Result<(&str, &str), Error> {
    key.split_once('+')
        .filter(|(site, id)| !site.is_empty() && !id.is_empty() && key.len() <= 512)
        .ok_or_else(|| Error::bad("Invalid title key"))
}

async fn add_series(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(q): Query<TitleKey>,
    headers: HeaderMap,
) -> Reply {
    q.viewer.verify(&user)?;
    let (source, id) = parts(&q.key)?;
    let item = catalog::tracked_series(&state, &user.username, source, id).await?;
    let value = json!({"title":item.title,"source_name":item.source_name,"episodes":item.episodes,"save_time":now()});
    subscribe(
        &state,
        &user.username,
        SERIES,
        &q.key,
        value,
        Some(&headers),
    )
    .await
}

async fn subscribe(
    state: &AppState,
    user: &str,
    kind: &str,
    key: &str,
    value: Value,
    headers: Option<&HeaderMap>,
) -> Reply {
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    if let Some(headers) = headers {
        super::lock_live_session(&tx, user, headers).await?;
    }
    if storage::item(&tx, user, kind, key).await?.is_none() {
        // The legacy reminder API can have removed the subscription while leaving an old notice.
        storage::remove(&tx, user, NOTICE, Some(&notice_key(kind, key))).await?;
        storage::put(&tx, user, kind, key, value).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}
async fn remove_series(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Query(q): Query<TitleKey>,
    headers: HeaderMap,
) -> Reply {
    q.viewer.verify(&u)?;
    unsubscribe(&s, &u.username, SERIES, &q.key, Some(&headers)).await
}
async fn remove_release(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Query(q): Query<TitleKey>,
) -> Reply {
    unsubscribe(&s, &u.username, REMINDER, &q.key, None).await
}
async fn unsubscribe(
    s: &AppState,
    user: &str,
    kind: &str,
    key: &str,
    headers: Option<&HeaderMap>,
) -> Reply {
    parts(key)?;
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    if let Some(headers) = headers {
        super::lock_live_session(&tx, user, headers).await?;
    }
    if kind == REMINDER && storage::item(&tx, user, kind, key).await?.is_some() {
        // Invalidate legacy drafts and versioned writes from before this deletion.
        let revision = super::library_revision::load(&tx, user, kind, key).await?;
        let marker = json!({"time":revision.legacy_time.max(now()),"epoch":super::library_revision::random()});
        storage::put(&tx, user, "deleted_reminder", &super::digest(key), marker).await?;
    }
    storage::remove(&tx, user, kind, Some(key)).await?;
    storage::remove(&tx, user, NOTICE, Some(&notice_key(kind, key))).await?;
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}

#[derive(Deserialize)]
struct ReadNotice {
    key: String,
    revision: String,
}
async fn mark_read(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Json(input): Json<ReadNotice>,
) -> Reply {
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &u.username).await?;
    if let Some(mut item) = storage::item(&tx, &u.username, NOTICE, &input.key).await?
        && item["revision"] == input.revision
    {
        item["read"] = json!(true);
        storage::put(&tx, &u.username, NOTICE, &input.key, item).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}

fn notice_key(kind: &str, key: &str) -> String {
    format!("{kind}:{key}")
}
fn date(value: &Value) -> Option<NaiveDate> {
    let text = value.as_str()?;
    let parsed = text.parse::<NaiveDate>().ok()?;
    (text.len() == 10 && !text.starts_with("0000") && parsed.to_string() == text).then_some(parsed)
}
fn unavailable() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Release provider is unavailable".into(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Media {
    Movie,
    Tv,
}
impl Media {
    fn path(&self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }
    fn from_source(s: &str) -> Option<Self> {
        match s {
            "tmdb-movie" => Some(Self::Movie),
            "tmdb-tv" => Some(Self::Tv),
            _ => None,
        }
    }
}
#[derive(Deserialize)]
struct ReleaseQuery {
    kind: Media,
    id: u64,
}
struct Release {
    title: String,
    date: Option<NaiveDate>,
    aired: bool,
}
async fn tmdb(config: &Value, base: &str, media: &Media, id: u64) -> Result<Release, Error> {
    let site = &config["SiteConfig"];
    let key = site["TMDBApiKey"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(Error::forbidden)?;
    if site.get("EnableTMDBReleases").is_some_and(|v| v != true) {
        return Err(Error::forbidden());
    }
    let lang = site["TMDBLanguage"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("zh-CN");
    let mut response = crate::integrations::client()?
        .get(format!("{base}/{}/{id}", media.path()))
        .query(&[("api_key", key), ("language", lang)])
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|_| unavailable())?;
    if !response.status().is_success() {
        return Err(unavailable());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if body.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(unavailable());
        }
        body.extend_from_slice(&chunk);
    }
    let data: Value = serde_json::from_slice(&body).map_err(|_| unavailable())?;
    if data["id"].as_u64() != Some(id) {
        return Err(unavailable());
    }
    let (name, day, aired) = match media {
        Media::Movie => ("title", "release_date", data["status"] == "Released"),
        Media::Tv => (
            "name",
            "first_air_date",
            date(&data["last_episode_to_air"]["air_date"])
                .is_some_and(|d| d <= Utc::now().date_naive()),
        ),
    };
    let title = data[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(unavailable)?
        .into();
    Ok(Release {
        title,
        date: date(&data[day]),
        aired,
    })
}
async fn add_release(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Query(q): Query<ReleaseQuery>,
) -> Reply {
    let release = tmdb(&s.config().await?, TMDB, &q.kind, q.id).await?;
    let key = format!("tmdb-{}+{}", q.kind.path(), q.id);
    let value = json!({"title":release.title,"source_name":"TMDB","releaseDate":release.date.map(|d|d.to_string()),"save_time":now()});
    subscribe(&s, &u.username, REMINDER, &key, value, None).await
}

enum Observation {
    Episodes(catalog::TrackedSeries),
    Release(Release),
    Scheduled(NaiveDate),
}

// Produce a notification only on a new milestone. A smaller upstream playlist or a failed poll never resets it.
fn reconcile(item: &mut Value, observation: Observation, today: NaiveDate) -> Option<Value> {
    match observation {
        Observation::Episodes(series) => {
            let last = item["episodes"].as_u64()?;
            let latest = series.episodes;
            if latest as u64 <= last {
                return None;
            }
            item["episodes"] = json!(latest);
            let mut event = json!({"type":"episodes","previous":last,"latest":latest,"revision":format!("episodes:{latest}")});
            if let Some(episode) = series.latest_episode {
                event["episode"] = json!(episode);
            }
            Some(event)
        }
        Observation::Release(r) => {
            item["title"] = json!(r.title);
            item["releaseDate"] = json!(r.date.map(|d| d.to_string()));
            let day = r.date?;
            if !r.aired || day > today {
                return None;
            }
            Some(json!({"type":"release","date":day.to_string(),"revision":"released"}))
        }
        Observation::Scheduled(day) => (day <= today).then(
            || json!({"type":"scheduled","date":day.to_string(),"revision":format!("date:{day}")}),
        ),
    }
}

async fn apply(
    state: &AppState,
    row: &entry::Model,
    observation: Observation,
    today: NaiveDate,
) -> Result<(), Error> {
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &row.username).await?;
    // Legacy reminder endpoints can also change the row. Take its own lock and discard stale in-flight work.
    use sea_orm::{
        ActiveModelTrait, ConnectionTrait, DbBackend, IntoActiveModel, QuerySelect, Set,
    };
    let query =
        entry::Entity::find_by_id((row.username.clone(), row.kind.clone(), row.key.clone()));
    let query = if tx.get_database_backend() == DbBackend::Postgres {
        query.lock_exclusive()
    } else {
        query
    };
    if let Some(current) = query.one(&tx).await?
        && current.value == row.value
    {
        let mut value = current.value.clone();
        if let Some(mut event) = reconcile(&mut value, observation, today) {
            let key = notice_key(&row.kind, &row.key);
            let old = storage::item(&tx, &row.username, NOTICE, &key).await?;
            if old
                .as_ref()
                .is_none_or(|old| old["revision"] != event["revision"])
            {
                event["title"] = value["title"].clone();
                event["source_name"] = value["source_name"].clone();
                event["titleKey"] = json!(row.key);
                event["time"] = json!(now());
                event["read"] = json!(false);
                storage::put(&tx, &row.username, NOTICE, &key, event).await?;
            }
        }
        if current.value != value {
            let mut record = current.into_active_model();
            record.value = Set(value);
            record.update(&tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn inspect(
    state: &AppState,
    config: &Value,
    base: &str,
    row: entry::Model,
) -> Result<(), Error> {
    if !viewer::Entity::find_by_id(&row.username)
        .filter(viewer::Column::Banned.eq(false))
        .exists(&state.db)
        .await?
    {
        return Ok(());
    }
    if !row.value.is_object() {
        return Ok(());
    }
    let (source, id) = parts(&row.key)?;
    let observation = if row.kind == SERIES {
        Observation::Episodes(catalog::tracked_series(state, &row.username, source, id).await?)
    } else if let Some(media) = Media::from_source(source) {
        let id = id.parse().map_err(|_| Error::bad("Invalid TMDB ID"))?;
        Observation::Release(tmdb(config, base, &media, id).await?)
    } else if let Some(day) = date(&row.value["releaseDate"]) {
        // Imported calendar reminders can lack a resolvable provider ID. Keep their date reminders distinct.
        Observation::Scheduled(day)
    } else {
        return Ok(());
    };
    apply(state, &row, observation, Utc::now().date_naive()).await
}
/// Only the ordering key survives between sweeps. Re-read config and rows under the restore gate.
async fn sweep(
    state: &AppState,
    base: &str,
    after: Option<&Position>,
) -> Result<Option<Position>, Error> {
    let _guard = crate::account::background_write().await;
    tokio::time::timeout(SWEEP_LIMIT, async {
        let config = state.config().await?;
        let mut cursor = entry::Entity::find()
            .filter(entry::Column::Kind.is_in([REMINDER, SERIES]))
            .cursor_by((
                entry::Column::Username,
                entry::Column::Kind,
                entry::Column::Key,
            ));
        if let Some(position) = after {
            cursor.after(position.clone());
        }
        let rows = cursor.first(BATCH_SIZE as u64).all(&state.db).await?;
        let next = rows
            .last()
            .filter(|_| rows.len() == BATCH_SIZE)
            .map(|row| (row.username.clone(), row.kind.clone(), row.key.clone()));
        stream::iter(rows)
            .for_each_concurrent(BATCH_SIZE, |row| {
                let check = inspect(state, &config, base, row);
                async move {
                    // A slow title must not prevent the cursor reaching other subscriptions.
                    match tokio::time::timeout(Duration::from_secs(24), check).await {
                        Ok(Ok(())) => (),
                        Ok(Err(error)) => {
                            tracing::debug!(status = %error.0, "tracking check deferred")
                        }
                        Err(_) => tracing::debug!("tracking check timed out"),
                    }
                }
            })
            .await;
        Ok(next)
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::GATEWAY_TIMEOUT,
            "Tracking sweep timed out".into(),
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse};
    use sea_orm::{ActiveModelTrait, Set};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::{mpsc, oneshot};
    use tower::ServiceExt;

    async fn full_pass(state: &AppState, base: &str) -> Result<(), Error> {
        let mut next = None;
        loop {
            next = sweep(state, base, next.as_ref()).await?;
            if next.is_none() {
                return Ok(());
            }
        }
    }

    async fn open(url: &str) -> AppState {
        AppState {
            db: storage::connect(url).await.unwrap(),
            http: reqwest::Client::new(),
            owner: "owner".into(),
            catalog: Default::default(),
            rooms: Default::default(),
            licenses: Default::default(),
            plugins: crate::plugins::Runtime::start().await.unwrap(),
        }
    }
    async fn seed(s: &AppState) {
        for name in ["alice", "bob"] {
            viewer::ActiveModel {
                username: Set(name.into()),
                hash: Set(String::new()),
                admin: Set(false),
                banned: Set(false),
                created: Set(0),
                ..Default::default()
            }
            .insert(&s.db)
            .await
            .unwrap();
        }
    }
    async fn state() -> AppState {
        let s = open("sqlite::memory:").await;
        seed(&s).await;
        s
    }
    fn alice() -> Extension<User> {
        Extension(User {
            username: "alice".into(),
            admin: false,
            role: "user",
        })
    }
    async fn serve(app: Router) -> String {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        url
    }

    #[tokio::test]
    async fn upstream_confirmation_reschedule_failure_read_and_removal() {
        let s = state().await;
        let phase = Arc::new(AtomicUsize::new(0));
        let mock = phase.clone();
        let base = serve(Router::new().route(
            "/movie/17",
            get(
                move |Query(query): Query<std::collections::HashMap<String, String>>| {
                    let mock = mock.clone();
                    async move {
                        assert_eq!(query["api_key"], "fixture-key");
                        let (day, status) = match mock.load(Ordering::Relaxed) {
                            0 => ("2099-08-01", "Planned"),
                            1 => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                            2 => ("2001-01-01", "In Production"),
                            _ => ("2001-01-01", "Released"),
                        };
                        Json(json!({"id":17,"title":"Orbit","release_date":day,"status":status}))
                            .into_response()
                    }
                },
            ),
        ))
        .await;
        let cfg = json!({"SiteConfig":{"TMDBApiKey":"fixture-key"}});
        storage::save_config(&s.db, &cfg).await.unwrap();
        let key = "tmdb-movie+17";
        storage::put(
            &s.db,
            "alice",
            REMINDER,
            key,
            json!({"title":"Orbit","releaseDate":"2000-01-01","source_name":"TMDB"}),
        )
        .await
        .unwrap();
        let notice = notice_key(REMINDER, key);
        full_pass(&s, &base).await.unwrap();
        assert_eq!(
            storage::item(&s.db, "alice", REMINDER, key)
                .await
                .unwrap()
                .unwrap()["releaseDate"],
            "2099-08-01"
        );
        for stage in [1, 2] {
            phase.store(stage, Ordering::Relaxed);
            full_pass(&s, &base).await.unwrap();
            assert!(
                storage::item(&s.db, "alice", NOTICE, &notice)
                    .await
                    .unwrap()
                    .is_none()
            )
        }
        phase.store(3, Ordering::Relaxed);
        full_pass(&s, &base).await.unwrap();
        let event = storage::item(&s.db, "alice", NOTICE, &notice)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event["type"], "release");
        assert_eq!(event["read"], false);
        assert_eq!(event["date"], "2001-01-01");
        assert!(
            storage::items(&s.db, "bob", NOTICE)
                .await
                .unwrap()
                .is_empty()
        );
        let _ = mark_read(
            State(s.clone()),
            alice(),
            Json(ReadNotice {
                key: notice.clone(),
                revision: "released".into(),
            }),
        )
        .await
        .unwrap();
        full_pass(&s, &base).await.unwrap();
        let read = storage::item(&s.db, "alice", NOTICE, &notice)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read["read"], true);
        assert_eq!(read["time"], event["time"]);
        let stale = entry::Entity::find_by_id(("alice".into(), REMINDER.into(), key.into()))
            .one(&s.db)
            .await
            .unwrap()
            .unwrap();
        let cookie = format!(
            "user_auth={}",
            crate::account::issue(&s.db, "alice").await.unwrap()
        );
        let versioned = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("key", key)
            .append_pair("versioned", "true")
            .finish();
        let (status, prior) = mounted(
            &s,
            "GET",
            &format!("/api/reminders?{versioned}"),
            &cookie,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(prior["record"]["title"], "Orbit");
        let _ = unsubscribe(&s, "alice", REMINDER, key, None).await.unwrap();
        let mut draft = json!({"key":key,"reminder":{"save_time":1,"title":"Orbit","source_name":"TMDB","releaseDate":"2001-01-01"}});
        assert_eq!(
            mounted(&s, "POST", "/api/reminders", &cookie, draft.clone())
                .await
                .0,
            200
        );
        draft["revision"] = prior["revision"].clone();
        draft["reminder"]["save_time"] = json!(now() + 30_000);
        assert_eq!(
            mounted(&s, "POST", "/api/reminders", &cookie, draft)
                .await
                .0,
            412
        );
        apply(
            &s,
            &stale,
            Observation::Scheduled(Utc::now().date_naive()),
            Utc::now().date_naive(),
        )
        .await
        .unwrap();
        assert!(
            storage::items(&s.db, "alice", NOTICE)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            storage::items(&s.db, "alice", REMINDER)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn tv_premiere_requires_an_aired_episode_and_enabled_provider() {
        let phase = Arc::new(AtomicUsize::new(0));
        let mock = phase.clone();
        let base = serve(Router::new().route("/tv/18", get(move || {
            let last = match mock.load(Ordering::Relaxed) {
                0 => Value::Null,
                1 => json!({"air_date":"2099-11-02"}),
                _ => json!({"air_date":"2002-11-02"}),
            };
            async move { Json(json!({"id":18,"name":"Orbit","first_air_date":"2002-11-01","last_episode_to_air":last})) }
        }))).await;
        let cfg = json!({"SiteConfig":{"TMDBApiKey":"fixture-key"}});
        let day = Utc::now().date_naive();
        for i in 0..3 {
            phase.store(i, Ordering::Relaxed);
            let result = tmdb(&cfg, &base, &Media::Tv, 18).await.unwrap();
            let event = reconcile(&mut json!({}), Observation::Release(result), day);
            assert_eq!(event.is_some(), i == 2);
        }
        let disabled =
            json!({"SiteConfig":{"TMDBApiKey":"fixture-key","EnableTMDBReleases":false}});
        assert!(matches!(
            tmdb(&disabled, &base, &Media::Tv, 18).await,
            Err(Error(StatusCode::FORBIDDEN, _))
        ));
    }

    async fn mounted(
        s: &AppState,
        method: &str,
        path: &str,
        cookie: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = crate::app(s.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    // The test controls both timing and episode counts at the real catalog's HTTP boundary.
    async fn cms_fixture() -> (String, mpsc::Receiver<oneshot::Sender<usize>>) {
        let (requests, rx) = mpsc::channel(4);
        let detail = move |Query(q): Query<std::collections::HashMap<String, String>>| {
            let requests = requests.clone();
            async move {
                if q["ids"] == "42" {
                    return Json(json!({"list":[{
                        "vod_id":42,"vod_name":"Hidden title","is_adult":true,
                        "vod_play_url":"1$https://media.example/hidden.mp4"
                    }]}));
                }
                assert_eq!(q["ids"], "41");
                let (reply, count) = oneshot::channel();
                requests.send(reply).await.unwrap();
                let links = (1..=count.await.unwrap())
                    .map(|i| format!("{i}$https://media.example/{i}.mp4"))
                    .collect::<Vec<_>>()
                    .join("#");
                Json(json!({"list":[{"vod_id":41,"vod_name":"Seasons","vod_play_url":links}]}))
            }
        };
        let url = serve(Router::new().route("/cms", get(detail))).await;
        (url, rx)
    }
    async fn next_request(
        rx: &mut mpsc::Receiver<oneshot::Sender<usize>>,
    ) -> oneshot::Sender<usize> {
        tokio::time::timeout(Duration::from_secs(8), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }

    async fn worker_observation(
        s: &AppState,
        requests: &mut mpsc::Receiver<oneshot::Sender<usize>>,
        count: usize,
    ) {
        let worker = start(s.clone());
        let pending = next_request(requests).await;
        // Restore must wait for the HTTP result and commit, then be able to enter while the worker sleeps.
        let exclusive = crate::account::RESTORE_GATE.write();
        tokio::pin!(exclusive);
        assert!(futures_util::poll!(&mut exclusive).is_pending());
        pending.send(count).unwrap();
        let _restoring = tokio::time::timeout(Duration::from_secs(8), exclusive)
            .await
            .unwrap();
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn mounted_worker_replays_durable_history_and_reports_new_episodes_after_restart() {
        let directory =
            std::env::temp_dir().join(format!("lune-tracking-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&directory).unwrap();
        let url = format!("sqlite://{}/test.db?mode=rwc", directory.display());
        let s = open(&url).await;
        seed(&s).await;
        let (cms, mut requests) = cms_fixture().await;
        let mut config = json!({"api_site":{"fixture":{"api":format!("{cms}/cms"),"name":"Test"}},"cache_time":0,"SiteConfig":{"DisableYellowFilter":false}});
        storage::save_config(&s.db, &config).await.unwrap();
        let cookie = format!(
            "user_auth={}",
            crate::account::issue(&s.db, "alice").await.unwrap()
        );
        let bob = format!(
            "user_auth={}",
            crate::account::issue(&s.db, "bob").await.unwrap()
        );
        let key = "fixture+41";
        let notice = notice_key(SERIES, key);
        let series_path = "/api/tracking/series?key=fixture%2B41";
        let blank = Value::Null;
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", "", blank.clone())
                .await
                .0,
            401
        );
        let scoped_series_path = format!("{series_path}&expectedUser=alice");
        assert_eq!(
            mounted(&s, "PUT", &scoped_series_path, &bob, blank.clone())
                .await
                .0,
            StatusCode::CONFLICT,
        );
        assert_eq!(
            mounted(
                &s,
                "PUT",
                "/api/tracking/series?key=fixture%2B42",
                &cookie,
                blank.clone()
            )
            .await
            .0,
            StatusCode::NOT_FOUND,
        );
        let follow = mounted(&s, "PUT", &scoped_series_path, &cookie, blank.clone());
        let (result, ()) = tokio::join!(follow, async {
            next_request(&mut requests).await.send(1).unwrap();
        });
        assert_eq!(result.0, 200);
        assert_eq!(
            mounted(&s, "GET", "/api/playrecords", &cookie, blank.clone())
                .await
                .1,
            json!({}),
        );
        let initial = mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
            .await
            .1;
        assert_eq!(initial["series"][key]["title"], "Seasons");
        assert_eq!(initial["series"][key]["source_name"], "Test");
        assert_eq!(initial["series"][key]["episodes"], 1);
        assert_eq!(initial["series"].as_object().unwrap().len(), 1);
        assert_eq!(initial["notifications"], json!({}));

        // Requests from older clients may omit expectedUser. A retry must not consume unseen updates.
        let retry = mounted(&s, "PUT", series_path, &cookie, blank.clone());
        let (result, ()) = tokio::join!(retry, async {
            next_request(&mut requests).await.send(4).unwrap();
        });
        assert_eq!(result.0, 200);
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
                .await
                .1,
            initial
        );

        worker_observation(&s, &mut requests, 4).await;
        let read_request = json!({"key":notice,"revision":"episodes:4"});
        assert_eq!(
            mounted(
                &s,
                "PUT",
                "/api/tracking/read",
                &cookie,
                read_request.clone()
            )
            .await
            .0,
            200
        );
        let first = mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
            .await
            .1;
        let read = &first["notifications"][&notice];
        assert_eq!(read["previous"], 1);
        assert_eq!(read["latest"], 4);
        assert_eq!(read["episode"], 4);
        assert_eq!(read["read"], true);
        s.db.close().await.unwrap();

        // Reopen the same SQLite file with a fresh client, catalog, router and worker.
        let s = open(&url).await;
        worker_observation(&s, &mut requests, 4).await;
        worker_observation(&s, &mut requests, 1).await;
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
                .await
                .1,
            first
        );
        s.db.close().await.unwrap();

        let s = open(&url).await;
        worker_observation(&s, &mut requests, 6).await;
        assert_eq!(
            mounted(&s, "PUT", "/api/tracking/read", &cookie, read_request)
                .await
                .0,
            200
        );
        let dashboard = mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
            .await
            .1;
        assert_eq!(dashboard["notifications"].as_object().unwrap().len(), 1);
        let event = &dashboard["notifications"][&notice];
        assert_eq!(event["revision"], "episodes:6");
        assert_eq!(event["read"], false);
        assert_eq!(event["previous"], 4);
        assert_eq!(event["latest"], 6);
        assert_eq!(event["episode"], 6);
        assert_eq!(event["titleKey"], key);
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", &bob, blank.clone())
                .await
                .1["notifications"],
            json!({})
        );
        config["api_site"]["fixture"]["disabled"] = json!(true);
        storage::save_config(&s.db, &config).await.unwrap();
        assert_eq!(
            mounted(&s, "PUT", series_path, &cookie, blank.clone())
                .await
                .0,
            StatusCode::FORBIDDEN,
        );
        full_pass(&s, TMDB).await.unwrap();
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", &cookie, blank.clone())
                .await
                .1,
            dashboard
        );
        assert_eq!(
            mounted(&s, "DELETE", &scoped_series_path, &bob, blank.clone())
                .await
                .0,
            StatusCode::CONFLICT,
        );
        assert_eq!(
            mounted(&s, "DELETE", &scoped_series_path, &cookie, blank.clone())
                .await
                .0,
            200
        );
        assert_eq!(
            mounted(&s, "GET", "/api/tracking", &cookie, blank).await.1["notifications"],
            json!({})
        );
        s.db.close().await.unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn sweep_pages_legacy_reminders_and_keeps_them_distinct_from_confirmed_releases() {
        let s = state().await;
        for i in 0..69 {
            storage::put(
                &s.db,
                "bob",
                REMINDER,
                &format!("calendar+{i}"),
                json!({"title":"Legacy","source_name":"Calendar","releaseDate":"2000-01-01"}),
            )
            .await
            .unwrap();
        }
        full_pass(&s, TMDB).await.unwrap();
        let notices = storage::items(&s.db, "bob", NOTICE).await.unwrap();
        assert_eq!(notices.len(), 69);
        assert!(notices.values().all(|v| v["type"] == "scheduled"));
        assert!(
            storage::items(&s.db, "alice", NOTICE)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
