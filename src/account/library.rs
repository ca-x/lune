use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Reply, User, now};
use crate::{AppState, Error, catalog::ChildLibrary, storage};

#[derive(Clone, Copy)]
pub(super) enum Collection {
    Favorite,
    Record,
    Reminder,
}
impl Collection {
    fn field(self) -> &'static str {
        match self {
            Self::Favorite => "favorite",
            Self::Record => "record",
            Self::Reminder => "reminder",
        }
    }
}
#[derive(Deserialize, Default)]
struct Key {
    key: Option<String>,
    source: Option<String>,
    id: Option<String>,
    keyword: Option<String>,
    save_time: Option<i64>,
    versioned: Option<bool>,
    history: Option<bool>,
    episode: Option<u64>,
    #[serde(rename = "operationId")]
    operation: Option<String>,
    #[serde(rename = "expectedUser")]
    expected_user: Option<String>,
}

pub(super) fn routes() -> Router<AppState> {
    let mut router = Router::new();
    for (path, kind) in [
        ("/api/favorites", Collection::Favorite),
        ("/api/playrecords", Collection::Record),
        ("/api/reminders", Collection::Reminder),
    ] {
        router = router.route(
            path,
            get(read)
                .post(save)
                .delete(delete_item)
                .layer(Extension(kind)),
        );
    }
    router
        .route(
            "/api/searchhistory",
            get(history).post(add_history).delete(delete_history),
        )
        .route("/api/skipconfigs", post(skip))
        .route(
            "/api/episode-skip-config",
            get(episode_read).post(episode_save).delete(episode_delete),
        )
}

pub(super) fn media_key(key: &str) -> Result<&str, Error> {
    if key.len() > 512
        || !key
            .split_once('+')
            .is_some_and(|(s, id)| !s.is_empty() && !id.is_empty())
    {
        return Err(Error::bad("无效的 source+id"));
    }
    Ok(key)
}
fn joined_key(source: Option<&str>, id: Option<&str>) -> Result<String, Error> {
    let key = format!("{}+{}", source.unwrap_or_default(), id.unwrap_or_default());
    media_key(&key)?;
    Ok(key)
}
fn property<'a>(body: &'a Value, key: &str) -> Result<&'a str, Error> {
    body[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::bad(format!("缺少 {key}")))
}
async fn read(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Extension(kind): Extension<Collection>,
    Query(query): Query<Key>,
    headers: HeaderMap,
) -> Reply {
    let child = if user.role == "child" {
        if query
            .expected_user
            .as_ref()
            .is_some_and(|expected| expected != &user.username)
        {
            return Err(Error(
                axum::http::StatusCode::CONFLICT,
                "Active account changed".into(),
            ));
        }
        Some(ChildLibrary::load(&s, &user.username, &headers).await?)
    } else {
        None
    };
    if matches!(kind, Collection::Record) && query.history == Some(true) {
        let tx = super::read_snapshot(&s.db).await?;
        let mut rows = super::watch_history::read(&tx, &user.username).await?;
        tx.commit().await?;
        if let Some(child) = &child {
            rows = child
                .filter_by_key(&s, rows, |_, row| row["media_key"].as_str())
                .await;
            child.recheck(&s).await?;
        }
        return Ok(Json(Value::Object(rows)));
    }
    if query.versioned == Some(true) {
        let key = media_key(query.key.as_deref().unwrap_or_default())?;
        let tx = super::read_snapshot(&s.db).await?;
        let revision =
            super::library_revision::load(&tx, &user.username, kind.field(), key).await?;
        let mut record = storage::item(&tx, &user.username, kind.field(), key).await?;
        tx.commit().await?;
        if let Some(child) = &child {
            if let Some(row) = &record
                && !child.permits(&s, key, row).await
            {
                record = None;
            }
            child.recheck(&s).await?;
        }
        return Ok(Json(json!({"record":record,"revision":revision.token})));
    }
    let Json(mut records) =
        read_item(&s.db, &user.username, kind.field(), query.key.as_deref()).await?;
    if let Some(child) = child {
        if let Some(key) = &query.key {
            if !records.is_null() && !child.permits(&s, key, &records).await {
                records = Value::Null;
            }
        } else if let Value::Object(rows) = records {
            records = Value::Object(child.filter(&s, rows).await);
        }
        child.recheck(&s).await?;
    }
    Ok(Json(records))
}
async fn read_item(db: &impl ConnectionTrait, user: &str, kind: &str, key: Option<&str>) -> Reply {
    if let Some(key) = key {
        return Ok(Json(
            storage::item(db, user, kind, media_key(key)?)
                .await?
                .unwrap_or(Value::Null),
        ));
    }
    Ok(Json(Value::Object(storage::items(db, user, kind).await?)))
}
async fn save(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Extension(kind): Extension<Collection>,
    headers: HeaderMap,
    Json(mut body): Json<Value>,
) -> Reply {
    if let Some(expected) = body.get("expectedUser")
        && expected.as_str() != Some(&user.username)
    {
        return Err(Error(
            axum::http::StatusCode::CONFLICT,
            "登录用户已切换，请用原账号同步进度".into(),
        ));
    }
    let key = media_key(property(&body, "key")?)?.to_owned();
    let mut value = body[kind.field()].take();
    property(&value, "title")?;
    property(&value, "source_name")?;
    if value.to_string().len() > 128 * 1024 {
        return Err(Error::bad("记录过大"));
    }
    if value["save_time"].is_null() {
        value["save_time"] = json!(now());
    }
    if !value["save_time"].as_i64().is_some_and(|time| time > 0) {
        return Err(Error::bad("无效的 save_time"));
    }
    if matches!(kind, Collection::Record) && value["index"].as_u64().unwrap_or_default() < 1 {
        return Err(Error::bad("集数必须从 1 开始"));
    }
    if matches!(kind, Collection::Reminder) {
        property(&value, "releaseDate")?;
    }
    let child = if user.role == "child" {
        let child = ChildLibrary::load(&s, &user.username, &headers).await?;
        if !child.permits(&s, &key, &value).await {
            return Err(Error::forbidden());
        }
        Some(child)
    } else {
        None
    };
    let revision = body
        .get("revision")
        .map(|v| {
            v.as_str()
                .filter(|s| s.len() == 64)
                .ok_or_else(|| Error::bad("版本无效"))
        })
        .transpose()?;
    if let Some(fields) = value.as_object_mut() {
        fields.remove("revision");
    }
    let child_write = child
        .as_ref()
        .map(|scope| (scope, s.owner.as_str(), &headers));
    if !save_media(
        &s.db,
        &user.username,
        kind,
        &key,
        value,
        revision,
        child_write,
    )
    .await?
    {
        return Err(Error(
            axum::http::StatusCode::PRECONDITION_FAILED,
            "记录已删除或已恢复备份，请重新打开影片".into(),
        ));
    }
    success()
}

pub(super) async fn save_media(
    db: &DatabaseConnection,
    user: &str,
    kind: Collection,
    key: &str,
    mut value: Value,
    expected: Option<&str>,
    child: Option<(&ChildLibrary, &str, &HeaderMap)>,
) -> Result<bool, Error> {
    let tx = db.begin().await?;
    if let Some((_, owner, _)) = child {
        super::parental::lock_site(&tx, owner).await?;
    }
    storage::lock_viewer(&tx, user).await?;
    if let Some((scope, owner, headers)) = child {
        super::lock_live_session(&tx, user, headers).await?;
        scope.recheck_in(&tx, owner).await?;
    }
    let stamp = value["save_time"].as_i64().unwrap_or_else(now);
    let revision = super::library_revision::load(&tx, user, kind.field(), key).await?;
    if let Some(expected) = expected {
        if expected != revision.token {
            return Ok(false);
        }
    } else if stamp <= revision.legacy_time {
        return Ok(true);
    }
    let old = storage::item(&tx, user, kind.field(), key)
        .await?
        .unwrap_or_default();
    let older = old["save_time"]
        .as_i64()
        .is_some_and(|previous| previous >= stamp);
    if older && (!matches!(kind, Collection::Record) || old["index"] == value["index"]) {
        return Ok(true);
    }
    value["save_time"] = json!(stamp);
    if matches!(kind, Collection::Record | Collection::Favorite)
        && old["title"] == value["title"]
        && !value["cover"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && let Some(cover) = ["cover", "poster"]
            .iter()
            .find_map(|key| old[*key].as_str().filter(|s| !s.trim().is_empty()))
    {
        value["cover"] = json!(cover);
        if let Some(source) = old.get("cover_source") {
            value["cover_source"] = source.clone();
        } else if let Some(fields) = value.as_object_mut() {
            fields.remove("cover_source");
        }
    }
    if matches!(kind, Collection::Record) {
        value["original_episodes"] = old
            .get("original_episodes")
            .or_else(|| old.get("total_episodes"))
            .or_else(|| value.get("original_episodes"))
            .cloned()
            .unwrap_or_else(|| value["total_episodes"].clone());
        if !older && old["index"] != value["index"] {
            super::watch_history::note(&tx, user, key, &old).await?;
        }
        super::watch_history::note(&tx, user, key, &value).await?;
        if older {
            tx.commit().await?;
            return Ok(true);
        }
        super::stats::note_record(&tx, user, &old, &value).await?;
    }
    storage::put(&tx, user, kind.field(), key, value).await?;
    tx.commit().await?;
    Ok(true)
}
fn success() -> Reply {
    Ok(Json(json!({"success":true})))
}
async fn delete_item(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Extension(kind): Extension<Collection>,
    Query(query): Query<Key>,
) -> Reply {
    if query
        .expected_user
        .as_ref()
        .is_some_and(|expected| expected != &user.username)
    {
        return Err(Error(
            axum::http::StatusCode::CONFLICT,
            "登录用户已切换".into(),
        ));
    }
    let key = query.key.as_deref().map(media_key).transpose()?;
    let episode = match query.episode {
        Some(index) if matches!(kind, Collection::Record) && key.is_some() => Some(index),
        Some(_) => return Err(Error::bad("指定集数时必须提供观看记录")),
        None => None,
    };
    let stamp = query.save_time.unwrap_or_else(now);
    if stamp <= 0 {
        return Err(Error::bad("无效的 save_time"));
    }
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let deleted = format!("deleted_{}", kind.field());
    let marker = key.map_or_else(|| "*".to_owned(), super::digest);
    let operation_target =
        episode.map_or_else(|| marker.clone(), |index| format!("{marker}:{index}"));
    let operation = if let Some(id) = query.operation {
        if id.is_empty() || id.len() > 128 {
            return Err(Error::bad("无效的删除请求标识"));
        }
        Some(id)
    } else {
        query
            .save_time
            .map(|time| format!("legacy:{operation_target}:{time}"))
    };
    if let Some(id) = operation {
        let operations = format!("delete_ops_{}", kind.field());
        let id = super::digest(&id);
        if let Some(existing) = storage::item(&tx, &user.username, &operations, &id).await? {
            if existing != operation_target {
                return Err(Error(
                    axum::http::StatusCode::CONFLICT,
                    "请求标识已用于其他记录".into(),
                ));
            }
            return success();
        }
        storage::put(
            &tx,
            &user.username,
            &operations,
            &id,
            json!(operation_target),
        )
        .await?;
    }
    let old = storage::item(&tx, &user.username, &deleted, &marker)
        .await?
        .unwrap_or_default();
    let legacy = old
        .as_i64()
        .or_else(|| old["time"].as_i64())
        .unwrap_or(0)
        .max(stamp);
    storage::put(
        &tx,
        &user.username,
        &deleted,
        &marker,
        json!({"time":legacy,"epoch":super::library_revision::random()}),
    )
    .await?;
    if let Some((media, index)) = key.zip(episode) {
        super::watch_history::remove_episode(&tx, &user.username, media, index).await?;
    } else {
        storage::remove(&tx, &user.username, kind.field(), key).await?;
        if matches!(kind, Collection::Record) {
            super::watch_history::remove(&tx, &user.username, key).await?;
        }
    }
    tx.commit().await?;
    success()
}
async fn history_words(
    db: &impl ConnectionTrait,
    user: &str,
) -> Result<Vec<String>, sea_orm::DbErr> {
    let value = storage::item(db, user, "history", "keywords").await?;
    value
        .map(|v| serde_json::from_value(v).map_err(|err| sea_orm::DbErr::Json(err.to_string())))
        .transpose()
        .map(Option::unwrap_or_default)
}
async fn history(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    let mut words = history_words(&s.db, &user.username).await?;
    if user.role == "child" {
        let rules = super::parental::SearchRules::load(&s, &user.username).await?;
        words.retain(|word| !rules.blocks(word));
    }
    Ok(Json(json!(words)))
}
pub(super) async fn remember_search(
    db: &DatabaseConnection,
    user: &str,
    word: &str,
) -> Result<Vec<String>, sea_orm::DbErr> {
    let word = word.trim();
    let tx = db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    let mut words = history_words(&tx, user).await?;
    words.retain(|entry| entry != word);
    words.truncate(19);
    words.insert(0, word.to_string());
    storage::put(&tx, user, "history", "keywords", json!(words)).await?;
    tx.commit().await?;
    Ok(words)
}
async fn add_history(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    let word = property(&body, "keyword")?.trim();
    if word.chars().count() > 512 {
        return Err(Error::bad("搜索词太长"));
    }
    let rules = if user.role == "child" {
        let rules = super::parental::SearchRules::load(&s, &user.username).await?;
        if rules.blocks(word) {
            return Err(Error(
                axum::http::StatusCode::FORBIDDEN,
                super::parental::SEARCH_DENIED.into(),
            ));
        }
        Some(rules)
    } else {
        None
    };
    let mut words = remember_search(&s.db, &user.username, word).await?;
    if let Some(rules) = rules {
        words.retain(|word| !rules.blocks(word));
    }
    Ok(Json(json!(words)))
}
async fn delete_history(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<Key>,
) -> Reply {
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let mut words = history_words(&tx, &user.username).await?;
    match query
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(word) => words.retain(|s| s != word),
        None => words.clear(),
    }
    storage::put(&tx, &user.username, "history", "keywords", json!(words)).await?;
    tx.commit().await?;
    success()
}
fn skip_config(mut value: Value) -> Result<Value, Error> {
    property(&value, "title")?;
    let segments = value["segments"]
        .as_array()
        .ok_or_else(|| Error::bad("缺少 segments"))?;
    if segments.len() > 200
        || segments.iter().any(|s| {
            !matches!(s["type"].as_str(), Some("opening" | "ending"))
                || !s["start"]
                    .as_f64()
                    .zip(s["end"].as_f64())
                    .is_some_and(|(start, end)| start >= 0.0 && start < end)
        })
    {
        return Err(Error::bad("无效的跳过片段"));
    }
    if value["updated_time"].is_null() {
        value["updated_time"] = json!(now());
    }
    Ok(value)
}
async fn skip(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(mut body): Json<Value>,
) -> Reply {
    if body["action"] == "getAll" {
        return Ok(Json(
            json!({"configs":storage::items(&s.db,&user.username,"skip").await?}),
        ));
    }
    let key = media_key(property(&body, "key")?)?.to_owned();
    match body["action"].as_str() {
        Some("get") => Ok(Json(
            json!({"config":storage::item(&s.db,&user.username,"skip",&key).await?}),
        )),
        Some("set") => {
            let value = skip_config(body["config"].take())?;
            storage::put(&s.db, &user.username, "skip", &key, value).await?;
            success()
        }
        Some("delete") => {
            storage::remove(&s.db, &user.username, "skip", Some(&key)).await?;
            success()
        }
        _ => Err(Error::bad("未知操作")),
    }
}
async fn episode_read(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<Key>,
) -> Reply {
    let key = if query.source.is_none() && query.id.is_none() {
        None
    } else {
        Some(joined_key(query.source.as_deref(), query.id.as_deref())?)
    };
    read_item(&s.db, &user.username, "episode_skip", key.as_deref()).await
}
async fn episode_save(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(mut body): Json<Value>,
) -> Reply {
    let key = joined_key(body["source"].as_str(), body["id"].as_str())?;
    let value = skip_config(body["config"].take())?;
    storage::put(&s.db, &user.username, "episode_skip", &key, value).await?;
    success()
}
async fn episode_delete(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<Key>,
) -> Reply {
    let key = joined_key(query.source.as_deref(), query.id.as_deref())?;
    storage::remove(&s.db, &user.username, "episode_skip", Some(&key)).await?;
    success()
}
