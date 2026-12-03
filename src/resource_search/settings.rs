//! Account preferences that govern which magnet engines receive a search.

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ResourceSearch, ViewerScope, feeds::Provider, verify_user};
use crate::{
    AppState, Error,
    account::{self, User},
    storage,
};

pub(crate) const KIND: &str = "resource_search_settings";
const KEY: &str = "engines";
const DEFAULT_ENGINES: [Provider; 4] = [
    Provider::Mikan,
    Provider::Nyaa,
    Provider::Acgrip,
    Provider::Dmhy,
];

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Settings {
    adult_confirmed: bool,
    selected_engines: Vec<Provider>,
    pub(super) revision: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            adult_confirmed: false,
            selected_engines: DEFAULT_ENGINES.to_vec(),
            revision: "default".into(),
        }
    }
}

impl Settings {
    fn validate_selection(&self) -> Result<(), Error> {
        if !self.adult_confirmed && self.selected_engines.iter().any(|engine| engine.adult()) {
            return Err(Error(
                StatusCode::FORBIDDEN,
                "Confirm your age to select adult search engines".into(),
            ));
        }
        if self.selected_engines.len() > Provider::ALL.len()
            || self
                .selected_engines
                .iter()
                .enumerate()
                .any(|(index, engine)| self.selected_engines[..index].contains(engine))
        {
            return Err(Error::bad("Invalid search engine selection"));
        }
        Ok(())
    }

    fn valid_stored(&self) -> bool {
        self.revision.len() == 32
            && self.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
            && self.validate_selection().is_ok()
    }

    pub(super) fn permits(&self, engine: Provider) -> bool {
        self.selected_engines.contains(&engine) && (self.adult_confirmed || !engine.adult())
    }

    pub(super) fn engines(
        &self,
        service: &ResourceSearch,
        requested: Option<Provider>,
    ) -> Result<Vec<Provider>, Error> {
        if let Some(engine) = requested {
            if !self.permits(engine) {
                return Err(Error::forbidden());
            }
            if !engine.available(service) {
                return Err(Error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Search engine unavailable".into(),
                ));
            }
            return Ok(vec![engine]);
        }
        let available: Vec<_> = Provider::ALL
            .iter()
            .copied()
            .filter(|&engine| self.permits(engine) && engine.available(service))
            .collect();
        if available.is_empty() {
            return Err(Error(
                StatusCode::CONFLICT,
                "Select an available search engine first".into(),
            ));
        }
        Ok(available)
    }

    fn catalog(self, service: &ResourceSearch) -> Catalog {
        Catalog {
            settings: self,
            engines: Provider::ALL
                .iter()
                .copied()
                .map(|id| Engine {
                    id,
                    name: id.name(),
                    adult: id.adult(),
                    available: id.available(service),
                })
                .collect(),
        }
    }
}

pub(crate) fn valid_backup(key: &str, value: &Value) -> bool {
    key == KEY && Settings::deserialize(value).is_ok_and(|saved| saved.valid_stored())
}

pub(super) async fn load(db: &impl ConnectionTrait, username: &str) -> Result<Settings, Error> {
    let Some(value) = storage::item(db, username, KIND, KEY).await? else {
        return Ok(Settings::default());
    };
    serde_json::from_value::<Settings>(value)
        .ok()
        .filter(Settings::valid_stored)
        .ok_or_else(|| Error::internal("invalid stored resource search settings"))
}

#[derive(Serialize)]
struct Catalog {
    #[serde(flatten)]
    settings: Settings,
    engines: Vec<Engine>,
}

#[derive(Serialize)]
struct Engine {
    id: Provider,
    name: &'static str,
    adult: bool,
    available: bool,
}

async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<ViewerScope>,
) -> Result<Json<Catalog>, Error> {
    verify_user(&scope.expected_user, &user)?;
    let service = state.plugins.service::<ResourceSearch>()?;
    Ok(Json(
        load(&state.db, &user.username).await?.catalog(&service),
    ))
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<ViewerScope>,
    headers: HeaderMap,
    Json(mut change): Json<Settings>,
) -> Result<Json<Catalog>, Error> {
    verify_user(&scope.expected_user, &user)?;
    change.validate_selection()?;
    let service = state.plugins.service::<ResourceSearch>()?;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let current = load(&tx, &user.username).await?;
    if change.revision != current.revision {
        return Err(changed());
    }
    change.selected_engines = Provider::ALL
        .iter()
        .copied()
        .filter(|engine| change.selected_engines.contains(engine))
        .collect();
    if change != current {
        change.revision = format!("{:032x}", rand::random::<u128>());
        storage::put(&tx, &user.username, KIND, KEY, json!(change)).await?;
    }
    tx.commit().await?;
    Ok(Json(change.catalog(&service)))
}

pub(super) fn changed() -> Error {
    Error(
        StatusCode::PRECONDITION_FAILED,
        "Resource search settings changed".into(),
    )
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/resource-search/settings", get(read).put(save))
}
