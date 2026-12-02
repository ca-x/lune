//! Delegated maintenance of site playback flags in the authoritative configuration.
use super::{
    AppState, Error, Extension, Json, Reply, Router, State, User, Value, get, storage, version,
};
use crate::{account::lock_live_session, catalog::playback_options, storage::entities::viewer};
use axum::{
    extract::Query,
    http::{HeaderMap, StatusCode, header},
};
use sea_orm::{EntityTrait, TransactionTrait};
use serde::Deserialize;
use std::collections::HashSet;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/admin/playback-sources/maintenance",
        get(list).patch(save),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    expected_user: String,
}

fn authorize(user: &User, scope: &Scope) -> Result<(), Error> {
    if user.username != scope.expected_user {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    if !user.admin {
        return Err(Error::forbidden());
    }
    Ok(())
}

fn snapshot(state: &AppState, config: &Value) -> Result<Value, Error> {
    let mut rows = playback_options(state, config)?;
    rows["revision"] = version(config).into();
    Ok(rows)
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
) -> Reply {
    authorize(&user, &scope)?;
    Ok(Json(snapshot(&state, &state.config().await?)?))
}

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Cms,
    Emby,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    kind: Kind,
    key: String,
    adult: Option<bool>,
    disabled: Option<bool>,
}

fn apply(config: &mut Value, options: &Value, changes: &[Change]) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for change in changes {
        let key = change.key.as_str();
        if !seen.insert((change.kind, key)) || (change.adult.is_none() && change.disabled.is_none())
        {
            return Err(Error::bad("Expected distinct playback source changes"));
        }
        let (kind, id_field) = match change.kind {
            Kind::Cms => ("cms", "key"),
            Kind::Emby => ("emby", "id"),
        };
        if !options[kind]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row["key"] == key)
        {
            return Err(Error::bad("Unknown playback source"));
        }
        let Some(rows) = (match change.kind {
            Kind::Cms if config.get("SourceConfig").is_some() => config.get_mut("SourceConfig"),
            Kind::Cms => config.get_mut("api_site"),
            Kind::Emby => config.pointer_mut("/emby/sources"),
        }) else {
            return Err(Error::bad("Unknown playback source"));
        };
        let update = |row: &mut Value| {
            if let Some(adult) = change.adult {
                row["is_adult"] = adult.into();
            }
            if let Some(disabled) = change.disabled {
                row["disabled"] = disabled.into();
            }
        };
        if let Some(row) = rows.get_mut(key) {
            update(row);
        } else if let Some(rows) = rows.as_array_mut() {
            for row in rows.iter_mut().filter(|row| row[id_field] == key) {
                update(row);
            }
        }
    }
    Ok(())
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(changes): Json<Vec<Change>>,
) -> Reply {
    authorize(&user, &scope)?;
    if changes.is_empty() {
        return Err(Error::bad("Expected playback source changes"));
    }
    let expected = headers.get(header::IF_MATCH).ok_or(Error(
        StatusCode::PRECONDITION_REQUIRED,
        "Playback source revision required".into(),
    ))?;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let active = viewer::Entity::find_by_id(&user.username).one(&tx).await?;
    if !active
        .is_some_and(|account| !account.banned && (account.admin || user.username == state.owner))
    {
        return Err(Error::forbidden());
    }
    lock_live_session(&tx, &user.username, &headers).await?;
    let mut config = storage::locked_config(&tx).await?;
    if expected.as_bytes() != version(&config).as_bytes() {
        return Err(Error(
            StatusCode::PRECONDITION_FAILED,
            "Playback sources changed".into(),
        ));
    }
    let options = playback_options(&state, &config)?;
    apply(&mut config, &options, &changes)?;
    let updated = snapshot(&state, &config)?;
    storage::save_config(&tx, &config).await?;
    tx.commit().await?;
    Ok(Json(updated))
}
