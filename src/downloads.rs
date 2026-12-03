//! Rutis download providers advertise the targets available to the current viewer.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use crate::{
    AppState, Error,
    account::{self, User},
    plugins, storage,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use futures_util::future::BoxFuture;
use rutis::Ctx;
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize)]
pub(crate) struct Instance {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(
        rename = "browseDirectories",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub(crate) browse_directories: bool,
}

pub(crate) trait DownloadProvider: Send + Sync + 'static {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn instances<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        headers: &'a HeaderMap,
    ) -> BoxFuture<'a, Result<Vec<Instance>, Error>>;
    /// Resolve the current instance ACL and credentials immediately before dispatch.
    fn submit<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        headers: &'a HeaderMap,
        delivery: Delivery<'a>,
    ) -> BoxFuture<'a, Result<Attempt, Error>>;
}

pub(crate) struct Attempt {
    pub(crate) instance: String,
    pub(crate) result: Result<(), Error>,
}

pub(crate) struct Delivery<'a> {
    pub(crate) origin: Origin,
    pub(crate) instance: &'a str,
    pub(crate) magnet: &'a str,
    pub(crate) directory: Option<&'a str>,
}

type Providers = BTreeMap<&'static str, Arc<dyn DownloadProvider>>;

#[derive(Clone, Default)]
pub(crate) struct Downloads(Arc<Mutex<Providers>>);

impl Downloads {
    fn current(&self, provider: &Arc<dyn DownloadProvider>) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(provider.id())
            .is_some_and(|registered| Arc::ptr_eq(registered, provider))
    }

    pub(crate) fn plugins(&self) -> Vec<plugins::Entry> {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .values()
            .map(|provider| plugins::Entry::download_manager(provider.id(), provider.name()))
            .collect()
    }
}

pub(crate) fn install(ctx: &Ctx, provider: Arc<dyn DownloadProvider>) -> rutis::Result {
    let registry = ctx
        .get::<Downloads>()
        .ok_or_else(|| rutis::Error::msg("download registry unavailable"))?;
    let id = provider.id();
    let mut providers = registry.0.lock().unwrap_or_else(|err| err.into_inner());
    if providers.contains_key(id) {
        return Err(rutis::Error::msg("duplicate download provider"));
    }
    let cleanup = registry.clone();
    ctx.effect(|| async move {
        cleanup
            .0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(id);
        Ok(())
    })?;
    providers.insert(id, provider);
    Ok(())
}

#[derive(Clone, Copy, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Origin {
    #[default]
    Direct,
    ResourceSearch,
}

impl Origin {
    pub(crate) async fn check(self, db: &impl ConnectionTrait, user: &str) -> Result<(), Error> {
        if matches!(self, Self::ResourceSearch)
            && !plugins::preferences::enabled(db, user, crate::resource_search::PLUGIN_ID).await?
        {
            return Err(Error::forbidden());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    expected_user: String,
    #[serde(default)]
    origin: Origin,
}

async fn authorize(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    expected: &str,
    origin: Origin,
) -> Result<(), Error> {
    if expected != user.username {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    account::require_live_session(&state.db, &user.username, headers).await?;
    origin.check(&state.db, &user.username).await
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    authorize(&state, &user, &headers, &scope.expected_user, scope.origin).await?;
    let registry = state.plugins.service::<Downloads>()?;
    let providers = registry
        .0
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    let mut available = Vec::new();
    for provider in providers.values() {
        if plugins::enabled(&state, &user.username, provider.id()).await? {
            let instances = provider.instances(&state, &user, &headers).await?;
            if !instances.is_empty() {
                available.push((provider, instances));
            }
        }
    }
    authorize(&state, &user, &headers, &scope.expected_user, scope.origin).await?;
    let mut visible = Vec::new();
    for (provider, instances) in available {
        if registry.current(provider)
            && plugins::enabled(&state, &user.username, provider.id()).await?
        {
            visible.push(json!({"id":provider.id(), "name":provider.name(), "accepts":["magnet"], "instances":instances}));
        }
    }
    Ok(Json(json!({"providers":visible})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    provider: String,
    instance: String,
    magnet: String,
    origin: Origin,
    directory: Option<String>,
}

fn topics(input: &str) -> Option<(Option<String>, Option<String>)> {
    if input.len() > 8192 || input.chars().any(|ch| ch.is_control()) {
        return None;
    }
    let url = url::Url::parse(input).ok()?;
    if url.scheme() != "magnet" || !url.path().is_empty() || url.has_authority() {
        return None;
    }
    let (mut btih, mut btmh) = (None, None);
    for (_, value) in url.query_pairs().filter(|(key, _)| key == "xt") {
        let value = value.to_ascii_lowercase();
        if let Some(hash) = value.strip_prefix("urn:btih:") {
            if (hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
                || (hash.len() == 32
                    && hash
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c)))
            {
                btih.get_or_insert(value);
            }
        } else if value
            .strip_prefix("urn:btmh:1220")
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            btmh.get_or_insert(value);
        }
    }
    (btih.is_some() || btmh.is_some()).then_some((btih, btmh))
}

/// Shared download clients may use their own trackers and DHT. Only a site owner
/// using their direct form can supply network destinations to a configured client.
pub(crate) fn delivery_magnet(input: &str) -> Option<String> {
    let (btih, btmh) = topics(input)?;
    let mut values = btih.iter().chain(btmh.iter());
    let mut result = format!("magnet:?xt={}", values.next()?);
    if let Some(hash) = values.next() {
        result.push_str("&xt=");
        result.push_str(hash);
    }
    Some(result)
}

async fn submit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(task): Json<Task>,
) -> Result<Json<Value>, Error> {
    authorize(&state, &user, &headers, &scope.expected_user, task.origin).await?;
    let invalid = || Error::bad("Invalid download target or magnet");
    let canonical = delivery_magnet(&task.magnet).ok_or_else(invalid)?;
    if task.instance.is_empty()
        || task.instance.len() > 256
        || task
            .directory
            .as_ref()
            .is_some_and(|path| path.len() > 2048 || matches!(task.origin, Origin::ResourceSearch))
    {
        return Err(invalid());
    }
    let magnet = if matches!(task.origin, Origin::Direct) && user.username == state.owner {
        &task.magnet
    } else {
        &canonical
    };
    let registry = state.plugins.service::<Downloads>()?;
    let provider = registry
        .0
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(task.provider.as_str())
        .cloned()
        .ok_or_else(|| {
            Error(
                StatusCode::NOT_FOUND,
                "Download provider unavailable".into(),
            )
        })?;
    if !plugins::enabled(&state, &user.username, provider.id()).await? {
        return Err(Error::forbidden());
    }
    if !registry.current(&provider) {
        return Err(Error(
            StatusCode::NOT_FOUND,
            "Download provider unavailable".into(),
        ));
    }
    let attempt = provider
        .submit(
            &state,
            &user,
            &headers,
            Delivery {
                origin: task.origin,
                instance: &task.instance,
                magnet,
                directory: task.directory.as_deref(),
            },
        )
        .await?;
    let status = if attempt.result.is_ok() {
        Some("submitted")
    } else if attempt.result.as_ref().is_err_and(|error| {
        matches!(
            error.1.as_str(),
            "qbt_submission_unconfirmed" | "openlist_submission_unconfirmed"
        )
    }) {
        Some("unknown")
    } else {
        None
    };
    if let Some(status) = status {
        let name = url::Url::parse(&task.magnet).ok().and_then(|url| {
            url.query_pairs()
                .find(|(name, _)| name == "dn")
                .map(|(_, value)| {
                    value
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(160)
                        .collect::<String>()
                })
                .filter(|value| !value.trim().is_empty())
        });
        let receipt = Receipt {
            id: format!("{:032x}", rand::random::<u128>()),
            provider: provider.id().to_owned(),
            tool: provider.name().to_owned(),
            instance: attempt.instance,
            title: name,
            status: status.into(),
            at: chrono::Utc::now().timestamp_millis(),
        };
        if save_receipt(&state, &user, &headers, receipt)
            .await
            .is_err()
        {
            tracing::warn!(
                provider = provider.id(),
                "could not record remote download receipt"
            );
        }
    }
    attempt.result?;
    Ok(Json(json!({"status":"submitted"})))
}

const RECEIPTS: &str = "download_receipts";
const LATEST: &str = "latest";

#[derive(Deserialize, Serialize)]
struct Receipt {
    id: String,
    provider: String,
    tool: String,
    instance: String,
    title: Option<String>,
    status: String,
    at: i64,
}

async fn receipts(db: &impl ConnectionTrait, user: &str) -> Result<Vec<Receipt>, Error> {
    storage::item(db, user, RECEIPTS, LATEST)
        .await?
        .map_or_else(
            || Ok(vec![]),
            |data| {
                serde_json::from_value(data)
                    .map_err(|_| Error::internal("invalid download receipts"))
            },
        )
}

async fn save_receipt(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    receipt: Receipt,
) -> Result<(), Error> {
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, headers).await?;
    let mut current = receipts(&tx, &user.username).await?;
    current.truncate(49);
    current.insert(0, receipt);
    storage::put(&tx, &user.username, RECEIPTS, LATEST, json!(current)).await?;
    tx.commit().await?;
    Ok(())
}

async fn history(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    authorize(&state, &user, &headers, &scope.expected_user, scope.origin).await?;
    let tasks = receipts(&state.db, &user.username).await?;
    account::require_live_session(&state.db, &user.username, &headers).await?;
    Ok(Json(json!({"tasks":tasks})))
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/downloads/providers", get(list))
        .route("/api/downloads/tasks", get(history).post(submit))
        .layer(DefaultBodyLimit::max(16 * 1024))
}

#[cfg(test)]
#[path = "downloads/tests.rs"]
mod registry_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_both_torrent_generations_and_base32() {
        for xt in [
            format!("urn:btih:{}", "aE".repeat(20)),
            format!("urn:btih:{}", "X7".repeat(16)),
            format!("urn:btmh:1220{}", "42".repeat(32)),
        ] {
            assert_eq!(
                delivery_magnet(&format!("magnet:?dn=film&xt={xt}")),
                Some(format!("magnet:?xt={}", xt.to_ascii_lowercase()))
            );
        }
        for bad in [
            "https://example.org/a.torrent",
            "magnet:?xt=urn:btih:none",
            "magnet:?dn=film",
            "magnet://host?xt=urn:btih:a",
            "magnet:?xt=urn:btih:00000000000000000000000000000000",
        ] {
            assert!(delivery_magnet(bad).is_none());
        }
    }
}
