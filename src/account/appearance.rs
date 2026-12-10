//! Library and player layout overrides for a single signed-in account.
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{AppState, Error, storage};

use super::{Reply, User, lock_live_session};

pub(super) const KIND: &str = "view_preferences";
const CATALOG: &str = "catalogView";
const PLAYER: &str = "playerView";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum CatalogView {
    #[default]
    Standard,
    Posters,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum PlayerView {
    #[default]
    Standard,
    Compact,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub(crate) struct SiteViews {
    catalog_view: CatalogView,
    player_view: PlayerView,
}

impl SiteViews {
    pub(crate) fn from_config(config: &Value) -> Result<Self, Error> {
        config.get("SiteConfig").map_or_else(
            || Ok(Self::default()),
            |site| Self::deserialize(site).map_err(|_| Error::bad("Invalid site view defaults")),
        )
    }

    pub(crate) fn public(&self) -> Value {
        json!({ CATALOG: self.catalog_view, PLAYER: self.player_view })
    }
}

pub(super) fn valid_backup(key: &str, value: &Value) -> bool {
    match key {
        CATALOG => serde_json::from_value::<CatalogView>(value.clone()).is_ok(),
        PLAYER => serde_json::from_value::<PlayerView>(value.clone()).is_ok(),
        _ => false,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    expected_user: String,
}

impl Scope {
    fn check(&self, user: &User) -> Result<(), Error> {
        if user.username != self.expected_user {
            return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
        }
        if user.role == "child" {
            return Err(Error::forbidden());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "setting", rename_all = "camelCase", deny_unknown_fields)]
enum Change {
    CatalogView {
        #[serde(deserialize_with = "Option::deserialize")]
        mode: Option<CatalogView>,
    },
    PlayerView {
        #[serde(deserialize_with = "Option::deserialize")]
        mode: Option<PlayerView>,
    },
}

async fn snapshot(db: &impl ConnectionTrait, username: &str) -> Reply {
    let saved = storage::items(db, username, KIND).await?;
    Ok(Json(
        json!({ CATALOG: saved.get(CATALOG), PLAYER: saved.get(PLAYER) }),
    ))
}

async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
) -> Reply {
    scope.check(&user)?;
    snapshot(&state.db, &user.username).await
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Reply {
    scope.check(&user)?;
    let (key, value) = match change {
        Change::CatalogView { mode } => (CATALOG, mode.map(|mode| json!(mode))),
        Change::PlayerView { mode } => (PLAYER, mode.map(|mode| json!(mode))),
    };
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    lock_live_session(&tx, &user.username, &headers).await?;
    if let Some(value) = value {
        storage::put(&tx, &user.username, KIND, key, value).await?;
    } else {
        storage::remove(&tx, &user.username, KIND, Some(key)).await?;
    }
    let updated = snapshot(&tx, &user.username).await?;
    tx.commit().await?;
    Ok(updated)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/user/view-preferences", get(read).patch(save))
}
