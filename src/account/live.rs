//! Personal live TV bookmarks and the last channel that started playing.
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::TransactionTrait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{AppState, Error, account::User, storage};

pub(super) const FAVORITES_KIND: &str = "live_favorite";
pub(super) const RESUME_KIND: &str = "live_resume";
const RESUME_KEY: &str = "channel";

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_favorite_backup(key: &str, value: &Value) -> bool {
    valid_key(key) && value == &Value::Bool(true)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resume {
    source: String,
    channel: String,
}

impl Resume {
    fn valid(&self) -> bool {
        !self.source.trim().is_empty()
            && self.source.len() <= 1024
            && !self.source.chars().any(char::is_control)
            && valid_key(&self.channel)
    }

    fn read(value: &Value) -> Option<Self> {
        Self::deserialize(value).ok().filter(Self::valid)
    }
}

pub(super) fn valid_resume_backup(key: &str, value: &Value) -> bool {
    key == RESUME_KEY && Resume::read(value).is_some()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    expected_user: String,
}

impl Viewer {
    fn check(&self, user: &User) -> Result<(), Error> {
        if self.expected_user != user.username {
            return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
        }
        Ok(())
    }
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
) -> super::Reply {
    viewer.check(&user)?;
    let items = storage::items(&state.db, &user.username, FAVORITES_KIND).await?;
    Ok(Json(
        json!({ "favorites": items.keys().collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    key: String,
    saved: bool,
}

async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Result<StatusCode, Error> {
    viewer.check(&user)?;
    if !valid_key(&change.key) {
        return Err(Error::bad("Invalid live channel identity"));
    }
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    super::lock_live_session(&tx, &user.username, &headers).await?;
    if change.saved {
        storage::put(
            &tx,
            &user.username,
            FAVORITES_KIND,
            &change.key,
            Value::Bool(true),
        )
        .await?;
    } else {
        storage::remove(&tx, &user.username, FAVORITES_KIND, Some(&change.key)).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
) -> super::Reply {
    viewer.check(&user)?;
    let saved = storage::item(&state.db, &user.username, RESUME_KIND, RESUME_KEY).await?;
    Ok(Json(
        json!({ "resume": saved.as_ref().and_then(Resume::read) }),
    ))
}

async fn save_resume(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
    Json(resume): Json<Resume>,
) -> Result<StatusCode, Error> {
    viewer.check(&user)?;
    if !resume.valid() {
        return Err(Error::bad("Invalid live channel identity"));
    }
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    super::lock_live_session(&tx, &user.username, &headers).await?;
    storage::put(&tx, &user.username, RESUME_KIND, RESUME_KEY, json!(resume)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/live/favorites", get(list).put(change))
        .route("/api/live/resume", get(resume).put(save_resume))
}
