//! Rutis download providers advertise the targets available to the current viewer.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use crate::{
    AppState, Error,
    account::{self, User},
    plugins,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use futures_util::future::BoxFuture;
use rutis::Ctx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize)]
pub(crate) struct Instance {
    pub(crate) id: String,
    pub(crate) name: String,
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
        instance: &'a str,
        magnet: &'a str,
    ) -> BoxFuture<'a, Result<(), Error>>;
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
            .map(|provider| plugins::Entry::tool(provider.id(), provider.name()))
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
enum Origin {
    #[default]
    Direct,
    ResourceSearch,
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
    if matches!(origin, Origin::ResourceSearch)
        && !plugins::enabled(state, &user.username, "resource-search").await?
    {
        return Err(Error::forbidden());
    }
    Ok(())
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
    let disabled = plugins::disabled(&state, &user.username).await?;
    let available: Vec<_> = available.into_iter().filter(|(p,_)| registry.current(p) && !disabled.contains(p.id()))
        .map(|(p,instances)| json!({"id":p.id(), "name":p.name(), "accepts":["magnet"], "instances":instances})).collect();
    Ok(Json(json!({"providers":available})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    provider: String,
    instance: String,
    magnet: String,
    origin: Origin,
}

fn valid_magnet(input: &str) -> bool {
    if input.len() > 8192 || input.chars().any(|ch| ch.is_control()) {
        return false;
    }
    let Ok(url) = url::Url::parse(input) else {
        return false;
    };
    url.scheme() == "magnet"
        && url.path().is_empty()
        && !url.has_host()
        && url.query_pairs().any(|(key, value)| {
            if key != "xt" {
                return false;
            }
            let value = value.to_ascii_lowercase();
            if let Some(hash) = value.strip_prefix("urn:btih:") {
                return (hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
                    || (hash.len() == 32
                        && hash
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c)));
            }
            value
                .strip_prefix("urn:btmh:1220")
                .is_some_and(|sha| sha.len() == 64 && sha.bytes().all(|c| c.is_ascii_hexdigit()))
        })
}

async fn submit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(task): Json<Task>,
) -> Result<Json<Value>, Error> {
    authorize(&state, &user, &headers, &scope.expected_user, task.origin).await?;
    if task.instance.is_empty() || task.instance.len() > 256 || !valid_magnet(&task.magnet) {
        return Err(Error::bad("Invalid download target or magnet"));
    }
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
    provider
        .submit(&state, &user, &headers, &task.instance, &task.magnet)
        .await?;
    Ok(Json(json!({"status":"submitted"})))
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/downloads/providers", get(list))
        .route("/api/downloads/tasks", post(submit))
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
            assert!(valid_magnet(&format!("magnet:?dn=film&xt={xt}")));
        }
        for bad in [
            "https://example.org/a.torrent",
            "magnet:?xt=urn:btih:none",
            "magnet:?dn=film",
            "magnet://host?xt=urn:btih:a",
            "magnet:?xt=urn:btih:00000000000000000000000000000000",
        ] {
            assert!(!valid_magnet(bad));
        }
    }
}
