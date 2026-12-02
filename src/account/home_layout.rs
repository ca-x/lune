//! Display order and visibility of the signed-in library home sections.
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

pub(super) const KIND: &str = "home_layout";
const KEY: &str = "sections";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Section {
    Douban,
    Spotlight,
    Continue,
    Collections,
    Catalog,
}

const DEFAULTS: [Section; 5] = [
    Section::Spotlight,
    Section::Douban,
    Section::Continue,
    Section::Collections,
    Section::Catalog,
];

fn unique(sections: &[Section]) -> bool {
    sections.len() <= DEFAULTS.len()
        && sections
            .iter()
            .enumerate()
            .all(|(i, section)| !sections[..i].contains(section))
}

pub(super) fn valid_backup(key: &str, value: &Value) -> bool {
    key == KEY && serde_json::from_value::<Vec<Section>>(value.clone()).is_ok_and(|s| unique(&s))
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

async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
) -> super::Reply {
    viewer.check(&user)?;
    let saved = storage::item(&state.db, &user.username, KIND, KEY).await?;
    Ok(Json(json!({
        "sections": saved.unwrap_or_else(|| json!(DEFAULTS)),
        "defaults": DEFAULTS,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum Edit {
    Choose { sections: Vec<Section> },
    Restore { reset: bool },
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
    Json(edit): Json<Edit>,
) -> super::Reply {
    viewer.check(&user)?;
    let sections = match edit {
        Edit::Choose { sections } if unique(&sections) => sections,
        Edit::Restore { reset: true } => DEFAULTS.to_vec(),
        _ => return Err(Error::bad("Invalid home sections")),
    };
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    super::lock_live_session(&tx, &user.username, &headers).await?;
    if sections == DEFAULTS {
        storage::remove(&tx, &user.username, KIND, Some(KEY)).await?;
    } else {
        storage::put(&tx, &user.username, KIND, KEY, json!(sections)).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "sections": sections, "defaults": DEFAULTS })))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/home/layout", get(read).put(save))
}
