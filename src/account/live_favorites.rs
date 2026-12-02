//! Personal live TV bookmarks store channel identities without media URLs.
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::TransactionTrait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{AppState, Error, account::User, storage};

pub(super) const KIND: &str = "live_favorite";

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_backup(key: &str, value: &Value) -> bool {
    valid_key(key) && value == &Value::Bool(true)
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
    let items = storage::items(&state.db, &user.username, KIND).await?;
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
        storage::put(&tx, &user.username, KIND, &change.key, Value::Bool(true)).await?;
    } else {
        storage::remove(&tx, &user.username, KIND, Some(&change.key)).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/live/favorites", get(list).put(change))
}
