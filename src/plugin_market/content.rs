//! Viewer-owned source subscriptions and dispatch to the installed signed module.
use super::{CONTENT, Module, module};
use crate::{
    AppState, Error, account, account::User, catalog, plugins, plugins::ViewerCheck, storage,
};
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Redirect,
    routing::{get, post},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc, time::Duration};

const KIND: &str = "content_source_config";
const SCRIPTS: &str = "content_source_module";
const STORE: &str = "content_source_storage";
const MAX_SOURCES: usize = 64;
const MAX_SCRIPTS: usize = 8 * 1024 * 1024;
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(12);

#[derive(Clone, Default, Deserialize, Serialize)]
struct Config {
    #[serde(default)]
    auto_update: bool,
    #[serde(default)]
    last_attempt: i64,
    #[serde(default)]
    last_success_at: Option<i64>,
    #[serde(default)]
    generation: String,
    url: String,
    providers: Vec<Provider>,
}
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Provider {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) mature: bool,
    pub(crate) revision: String,
}
impl Provider {
    pub(crate) fn key(&self) -> String {
        format!("content-source:{}", self.id)
    }
}

fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}
fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "Content source unavailable".into())
}
async fn subscriptions(
    db: &impl sea_orm::ConnectionTrait,
    user: &str,
) -> Result<Vec<(String, Config)>, Error> {
    storage::items(db, user, KIND)
        .await?
        .into_iter()
        .map(|(id, value)| Ok((id, serde_json::from_value(value).map_err(Error::internal)?)))
        .collect()
}
fn script_key(p: &Provider) -> String {
    format!("{}:{}", p.id, p.revision)
}
fn distinct(snapshots: &[(String, Config)]) -> Vec<Provider> {
    let mut seen = HashSet::new();
    snapshots
        .iter()
        .flat_map(|(_, s)| &s.providers)
        .filter(|p| seen.insert(&p.id))
        .cloned()
        .collect()
}
async fn authorized(state: &AppState, user: &str) -> Result<Arc<Module>, Error> {
    let module = module(state, CONTENT).ok_or_else(Error::forbidden)?;
    if !plugins::enabled(state, user, CONTENT).await? {
        return Err(Error::forbidden());
    }
    Ok(module)
}
pub(crate) async fn providers(state: &AppState, user: &str) -> Result<Vec<Provider>, Error> {
    if module(state, CONTENT).is_none() || !plugins::enabled(state, user, CONTENT).await? {
        return Ok(vec![]);
    }
    let conf = state.config().await?;
    let access = catalog::SourceAccess::new(&conf, user);
    Ok(distinct(&subscriptions(&state.db, user).await?)
        .into_iter()
        .filter(|p| access.permits(&p.key(), p.mature))
        .collect())
}
async fn provider(state: &AppState, user: &str, id: &str) -> Result<Provider, Error> {
    let p = providers(state, user)
        .await?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(missing)?;
    if !plugins::enabled(state, user, &format!("cms:{}", p.key())).await? {
        return Err(Error::forbidden());
    }
    Ok(p)
}
pub(crate) async fn permits_grant(
    state: &AppState,
    user: &str,
    id: &str,
    revision: &str,
    item_mature: bool,
) -> Result<bool, Error> {
    let p = provider(state, user, id).await?;
    Ok(p.revision == revision && (!item_mature || allows_mixed(state, user, p.mature).await?))
}
async fn call(module: Arc<Module>, request: Value) -> Result<(Value, Option<Value>), Error> {
    let permit = WORKERS
        .try_acquire()
        .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "Content source busy".into()))?;
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        module.content(request)
    })
    .await
    .map_err(Error::internal)?
    .ok_or_else(|| Error::upstream("Invalid content source result"))?;
    if result["ok"] != true {
        return Err(Error::upstream(
            "Content source could not complete the request",
        ));
    }
    Ok((result["data"].clone(), result.get("storage").cloned()))
}
#[derive(Deserialize)]
struct ManifestEntry {
    id: String,
    version: String,
    url: String,
    #[serde(rename = "fallbackUrl")]
    fallback_url: Option<String>,
}
async fn download_module(
    module: Arc<Module>,
    state: &AppState,
    entry: ManifestEntry,
) -> Result<(Provider, String), Error> {
    let script = match catalog::public_document(state, &entry.url).await {
        Err(Error(StatusCode::NOT_FOUND, _)) if entry.fallback_url.is_some() => {
            catalog::public_document(state, entry.fallback_url.as_deref().unwrap_or_default())
                .await?
                .1
        }
        result => result?.1,
    };
    let (meta, _) = call(module, json!({"op":"inspect","script":script})).await?;
    if meta["id"] != entry.id
        || meta["version"] != entry.version
        || meta["protocol"] != 1
        || meta["kind"].as_str().is_some_and(|kind| kind != "source")
    {
        return Err(Error::bad("Incompatible content source metadata"));
    }
    let name = meta["name"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .ok_or_else(|| Error::bad("Invalid source name"))?
        .into();
    let revision = format!("{:x}", Sha256::digest(script.as_bytes()));
    Ok((
        Provider {
            id: entry.id,
            name,
            revision,
            mature: meta["mature"] == true,
        },
        script,
    ))
}
async fn snapshot(
    module: Arc<Module>,
    state: &AppState,
    address: &str,
) -> Result<(Config, Vec<String>), Error> {
    let (url, doc) = catalog::public_document(state, address).await?;
    let manifest: Value =
        serde_json::from_str(&doc).map_err(|_| Error::bad("Invalid subscription list"))?;
    let (meta, _) = call(
        module.clone(),
        json!({"op":"manifest","manifest":manifest,"url":url.as_str()}),
    )
    .await?;
    let entries: Vec<ManifestEntry> = serde_json::from_value(meta["plugins"].clone())
        .map_err(|_| Error::bad("Invalid subscription entries"))?;
    let mut ids = HashSet::new();
    if entries.is_empty()
        || entries.len() > MAX_SOURCES
        || entries
            .iter()
            .any(|e| !valid_provider_id(&e.id) || !ids.insert(e.id.as_str()))
    {
        return Err(Error::bad("Invalid source identifiers or source count"));
    }
    let mut downloads = stream::iter(entries)
        .map(|entry| download_module(module.clone(), state, entry))
        .buffered(3);
    let mut cfg = Config {
        generation: format!("{:032x}", rand::random::<u128>()),
        last_attempt: chrono::Utc::now().timestamp(),
        last_success_at: Some(chrono::Utc::now().timestamp()),
        auto_update: false,
        url: address.into(),
        providers: vec![],
    };
    let mut scripts = Vec::new();
    let mut bytes = 0;
    while let Some((p, s)) = downloads.try_next().await? {
        bytes += s.len();
        if bytes > MAX_SCRIPTS {
            return Err(Error::bad("Subscription too large"));
        }
        cfg.providers.push(p);
        scripts.push(s);
    }
    Ok((cfg, scripts))
}
fn viewer(user: &User, check: &ViewerCheck) -> Result<(), Error> {
    check.verify(user)?;
    if user.role == "child" {
        return Err(Error::forbidden());
    }
    Ok(())
}
async fn summary(state: &AppState, user: &str) -> Result<Json<Value>, Error> {
    let engine = authorized(state, user).await?;
    let snapshots = subscriptions(&state.db, user).await?;
    let conf = state.config().await?;
    let scope = catalog::SourceAccess::new(&conf, user);
    let describe = |items: &[Provider]| {
        items
            .iter()
            .filter(|p| scope.permits(&p.key(), p.mature))
            .map(|p| json!({"key":p.key(),"sourceKey":p.key(),"id":p.id,"name":p.name,"mature":p.mature}))
            .collect::<Vec<_>>()
    };
    let (raw_presets, _) = call(engine, json!({"op":"presets"})).await?;
    let presets: Vec<_> = raw_presets
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["mature"] != true || scope.permits_adult())
        .map(|v| json!({"id":v["id"],"name":v["name"],"url":v["url"],"mature":v["mature"]}))
        .collect();
    let subscriptions:Vec<_>=snapshots.iter().map(|(id,cfg)|json!({"id":id,"url":cfg.url,"autoUpdate":cfg.auto_update,"lastSuccessAt":cfg.last_success_at,"hiddenAdultSources":!scope.permits_adult() && cfg.providers.iter().any(|p|p.mature),"providers":describe(&cfg.providers)})).collect();
    Ok(Json(
        json!({"providers":describe(&distinct(&snapshots)),"subscriptions":subscriptions,"presets":presets}),
    ))
}
async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    summary(&state, &user.username).await
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Address {
    url: String,
    auto_update: Option<bool>,
}
async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<Address>,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    let module = authorized(&state, &user.username).await?;
    let address = input.url.trim();
    if address.is_empty() || address.len() > 4096 {
        return Err(Error::bad("Invalid subscription address"));
    }
    let id = format!("{:x}", Sha256::digest(address.as_bytes()));
    let old = storage::item(&state.db, &user.username, KIND, &id).await?;
    let (mut cfg, scripts) = fetch_snapshot(module, &state, address).await?;
    cfg.auto_update = input
        .auto_update
        .unwrap_or_else(|| old.as_ref().is_some_and(|v| v["auto_update"] == true));
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    lock_write(&state, &tx, &user.username, &headers).await?;
    commit_snapshot(&tx, &user.username, &id, old, &cfg, scripts).await?;
    tx.commit().await?;
    summary(&state, &user.username).await
}
async fn fetch_snapshot(
    engine: Arc<Module>,
    state: &AppState,
    url: &str,
) -> Result<(Config, Vec<String>), Error> {
    tokio::time::timeout(Duration::from_secs(120), snapshot(engine, state, url))
        .await
        .map_err(|_| Error::upstream("Subscription refresh timed out"))?
}
async fn commit_snapshot(
    tx: &sea_orm::DatabaseTransaction,
    user: &str,
    id: &str,
    old: Option<Value>,
    cfg: &Config,
    scripts: Vec<String>,
) -> Result<(), Error> {
    if storage::item(tx, user, KIND, id).await? != old {
        return Err(Error(
            StatusCode::CONFLICT,
            "Subscription changed; refresh and retry".into(),
        ));
    }
    if old.is_none() && subscriptions(tx, user).await?.len() >= 8 {
        return Err(Error::bad("Subscription limit reached"));
    }
    for (p, s) in cfg.providers.iter().zip(scripts) {
        storage::put(tx, user, SCRIPTS, &script_key(p), json!(s)).await?;
    }
    storage::put(tx, user, KIND, id, json!(cfg)).await?;
    prune(tx, user, old).await?;
    Ok(())
}
async fn lock_write(
    state: &AppState,
    tx: &sea_orm::DatabaseTransaction,
    user: &str,
    headers: &HeaderMap,
) -> Result<(), Error> {
    storage::lock_viewer(tx, user).await?;
    account::lock_live_session(tx, user, headers).await?;
    if module_missing_or_disabled(state, tx, user).await? {
        return Err(Error::forbidden());
    }
    Ok(())
}
async fn prune(
    tx: &sea_orm::DatabaseTransaction,
    user: &str,
    old: Option<Value>,
) -> Result<(), Error> {
    let Some(old) = old else { return Ok(()) };
    let old: Config = serde_json::from_value(old).map_err(Error::internal)?;
    let live: HashSet<String> = subscriptions(tx, user)
        .await?
        .iter()
        .flat_map(|(_, s)| s.providers.iter().map(script_key))
        .collect();
    for p in old.providers {
        let key = script_key(&p);
        if !live.contains(&key) {
            for kind in [SCRIPTS, STORE] {
                storage::remove(tx, user, kind, Some(&key)).await?;
            }
        }
    }
    Ok(())
}
#[derive(Deserialize)]
struct Remove {
    id: String,
}
async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Query(input): Query<Remove>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    authorized(&state, &user.username).await?;
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    lock_write(&state, &tx, &user.username, &headers).await?;
    let old = storage::item(&tx, &user.username, KIND, &input.id).await?;
    storage::remove(&tx, &user.username, KIND, Some(&input.id)).await?;
    prune(&tx, &user.username, old).await?;
    tx.commit().await?;
    summary(&state, &user.username).await
}
async fn module_missing_or_disabled(
    state: &AppState,
    tx: &sea_orm::DatabaseTransaction,
    user: &str,
) -> Result<bool, Error> {
    Ok(module(state, CONTENT).is_none()
        || !plugins::preferences::enabled(tx, user, CONTENT).await?
        || !account::allows_personal_subscriptions(tx, user).await?)
}

/// Each invocation resolves the user's current subscription and installation before using its script.
pub(crate) async fn invoke(
    state: &AppState,
    user: &str,
    id: &str,
    op: &str,
    params: Value,
) -> Result<(Value, Provider), Error> {
    let module = authorized(state, user).await?;
    let source = provider(state, user, id).await?;
    let key = script_key(&source);
    let script = storage::item(&state.db, user, SCRIPTS, &key)
        .await?
        .ok_or_else(missing)?;
    let text = script.as_str().ok_or_else(missing)?;
    if format!("{:x}", Sha256::digest(text.as_bytes())) != source.revision {
        return Err(missing());
    }
    let previous = storage::item(&state.db, user, STORE, &key).await?;
    if op == "browse"
        && !allows_mixed(state, user, source.mature).await?
        && let Some(category) = params["categoryId"].as_str().filter(|s| !s.is_empty())
    {
        let (list, _) = call(module.clone(), json!({"op":"categories","script":script,"params":{},"storage":previous.as_ref().cloned().unwrap_or_else(|| json!({}))})).await?;
        if !list
            .as_array()
            .or_else(|| list["items"].as_array())
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["id"] == category && allowed_category(row))
            })
        {
            return Err(missing());
        }
    }
    let request = json!({
        "op":op,"script":script,"params":params,
        "storage":previous.as_ref().cloned().unwrap_or_else(||json!({})),
    });
    let (mut data, next) = call(module, request).await?;
    if !permits_grant(state, user, id, &source.revision, false).await? {
        return Err(Error::forbidden());
    }
    if let Some(next) = next.filter(|v| {
        v.as_object()
            .is_some_and(|m| !m.is_empty() || previous.is_some())
            && previous.as_ref() != Some(v)
    }) {
        if next.to_string().len() > 64 * 1024 {
            return Err(Error::bad("Source storage too large"));
        }
        let _restore = account::background_write().await;
        let tx = state.db.begin().await?;
        storage::lock_viewer(&tx, user).await?;
        if distinct(&subscriptions(&tx, user).await?)
            .iter()
            .any(|p| p.id == id && p.revision == source.revision)
            && storage::item(&tx, user, STORE, &key).await? == previous
        {
            storage::put(&tx, user, STORE, &key, next).await?;
        }
        tx.commit().await?;
    }
    if !allows_mixed(state, user, source.mature).await? {
        match op {
            "detail" if mature_item(&data) => return Err(missing()),
            "search" | "browse" => {
                if let Some(items) = data["items"].as_array_mut() {
                    items.retain(|v| !mature_item(v));
                }
            }
            "categories" => {
                let rows = if data.is_array() {
                    data.as_array_mut()
                } else {
                    data["items"].as_array_mut()
                };
                if let Some(rows) = rows {
                    rows.retain(allowed_category);
                }
            }
            _ => {}
        }
    }
    Ok((data, source))
}
fn allowed_category(row: &Value) -> bool {
    !mature_item(row) && !row["label"].as_str().is_some_and(catalog::adult_category)
}
fn mature_item(item: &Value) -> bool {
    catalog::adult_item(item)
        || item["mature"] == true
        || ["type", "rating", "category", "ageRating"]
            .iter()
            .any(|k| item[k].as_str().is_some_and(catalog::adult_category))
        || ["genres", "tags", "categories"].iter().any(|k| {
            item[k].as_array().is_some_and(|rows| {
                rows.iter().any(|v| {
                    v.as_str()
                        .or(v["label"].as_str())
                        .is_some_and(catalog::adult_category)
                })
            })
        })
}
async fn allows_mixed(state: &AppState, user: &str, source_mature: bool) -> Result<bool, Error> {
    let cfg = state.config().await?;
    Ok(catalog::SourceAccess::new(&cfg, user).permits_adult()
        && (source_mature || catalog::mixed_adult_categories(&cfg)))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    provider: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    playlist_id: String,
    #[serde(default)]
    episode_id: String,
}
async fn action(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    axum::extract::Path(op): axum::extract::Path<String>,
    headers: HeaderMap,
    Json(input): Json<Request>,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    if [
        &input.query,
        &input.id,
        &input.playlist_id,
        &input.episode_id,
    ]
    .iter()
    .any(|s| s.len() > 2048)
    {
        return Err(Error::bad("Content source input too long"));
    }
    let data = match op.as_str() {
        "search" => {
            invoke(
                &state,
                &user.username,
                &input.provider,
                "search",
                json!({"query":input.query}),
            )
            .await?
            .0
        }
        "detail" => {
            invoke(
                &state,
                &user.username,
                &input.provider,
                "detail",
                json!({"id":input.id}),
            )
            .await?
            .0
        }
        "play" => resolve_playback(&state, &user.username, &headers, &input).await?,
        _ => return Err(missing()),
    };
    Ok(Json(data))
}
async fn resolve_playback(
    state: &AppState,
    user: &str,
    headers: &HeaderMap,
    input: &Request,
) -> Result<Value, Error> {
    if input.id.is_empty()
        || input.id.len() > 2048
        || input.playlist_id.len() > 2048
        || input.episode_id.len() > 4096
    {
        return Err(Error::bad("Invalid source item"));
    }
    let (detail, reference) = invoke(
        state,
        user,
        &input.provider,
        "detail",
        json!({"id":input.id}),
    )
    .await?;
    let episode_matches = detail["id"] == input.id
        && detail["playlists"].as_array().is_some_and(|lists| {
            lists.iter().any(|pl| {
                pl["id"] == input.playlist_id
                    && pl["episodes"].as_array().is_some_and(|episodes| {
                        episodes.iter().any(|ep| ep["id"] == input.episode_id)
                    })
            })
        });
    if !episode_matches {
        return Err(missing());
    }
    let (data,p)=invoke(state,user,&input.provider,"play",json!({"id":input.id,"mediaId":input.id,"playlistId":input.playlist_id,"episodeId":input.episode_id})).await?;
    if p.revision != reference.revision {
        return Err(missing());
    }
    let stream = data["streams"]
        .as_array()
        .and_then(|ss| ss.iter().find(|s| s["url"].as_str().is_some()))
        .ok_or_else(missing)?;
    let url = catalog::content_grant(
        state,
        user,
        account::session_digest(headers)?,
        &p.id,
        &p.revision,
        (stream, mature_item(&detail)),
    )?;
    Ok(json!({"url":url,"format":stream["format"]}))
}
async fn play_link(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Query(input): Query<Request>,
    headers: HeaderMap,
) -> Result<Redirect, Error> {
    viewer(&user, &check)?;
    let data = resolve_playback(&state, &user.username, &headers, &input).await?;
    Ok(Redirect::temporary(
        data["url"].as_str().ok_or_else(missing)?,
    ))
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/plugins/content-source",
            get(read).put(update).delete(remove).patch(schedule),
        )
        .route("/api/plugins/content-source/{op}", post(action))
        .route(
            "/api/plugins/content-source/play",
            get(play_link).post(post_play),
        )
}

async fn post_play(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<Request>,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    Ok(Json(
        resolve_playback(&state, &user.username, &headers, &input).await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    id: String,
    auto_update: bool,
}
async fn schedule(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<Schedule>,
) -> Result<Json<Value>, Error> {
    viewer(&user, &check)?;
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    lock_write(&state, &tx, &user.username, &headers).await?;
    let mut cfg: Config = serde_json::from_value(
        storage::item(&tx, &user.username, KIND, &input.id)
            .await?
            .ok_or_else(missing)?,
    )
    .map_err(Error::internal)?;
    cfg.auto_update = input.auto_update;
    cfg.generation = format!("{:032x}", rand::random::<u128>());
    storage::put(&tx, &user.username, KIND, &input.id, json!(cfg)).await?;
    tx.commit().await?;
    summary(&state, &user.username).await
}
async fn refresh_due(state: &AppState, row: storage::entities::entry::Model) -> Result<(), Error> {
    let now = chrono::Utc::now().timestamp();
    let mut cfg: Config = serde_json::from_value(row.value.clone()).map_err(Error::internal)?;
    if !cfg.auto_update || now.saturating_sub(cfg.last_attempt) < 86400 {
        return Ok(());
    }
    let user = &row.username;
    let id = &row.key;
    let engine = authorized(state, user).await?;
    // Claim the daily attempt durably before I/O. Another instance, or a restarted worker, sees the claim.
    let claimed = {
        let _restore = account::background_write().await;
        let tx = state.db.begin().await?;
        storage::lock_viewer(&tx, user).await?;
        if storage::item(&tx, user, KIND, id).await?.as_ref() != Some(&row.value)
            || module_missing_or_disabled(state, &tx, user).await?
        {
            return Ok(());
        }
        cfg.last_attempt = now;
        let claimed = json!(&cfg);
        storage::put(&tx, user, KIND, id, claimed.clone()).await?;
        tx.commit().await?;
        claimed
    };
    let (mut next, scripts) = fetch_snapshot(engine, state, &cfg.url).await?;
    next.auto_update = true;
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    if module_missing_or_disabled(state, &tx, user).await? {
        return Ok(());
    }
    commit_snapshot(&tx, user, id, Some(claimed), &next, scripts).await?;
    tx.commit().await?;
    Ok(())
}
pub(crate) async fn refresh_subscriptions(state: AppState) {
    let mut clock = tokio::time::interval(Duration::from_secs(5 * 60));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        clock.tick().await;
        if module(&state, CONTENT).is_none() {
            continue;
        }
        use storage::entities::entry;
        match entry::Entity::find()
            .filter(entry::Column::Kind.eq(KIND))
            .all(&state.db)
            .await
        {
            Ok(rows) => {
                for row in rows {
                    if let Err(err) = refresh_due(&state, row).await {
                        tracing::debug!(status=%err.0,"content source refresh skipped");
                    }
                }
            }
            Err(_) => tracing::warn!("could not read scheduled source subscriptions"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::entities::viewer;
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};

    #[tokio::test]
    async fn concurrent_refresh_and_removal_preserve_shared_references() {
        let db = storage::connect("sqlite::memory:").await.unwrap();
        let user = "viewer";
        viewer::ActiveModel {
            username: Set(user.into()),
            hash: Set("fixture".into()),
            admin: Set(false),
            banned: Set(false),
            created: Set(1),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        let mut cfg = Config {
            providers: vec![Provider {
                id: "provider".into(),
                name: "Source".into(),
                mature: false,
                revision: "one".into(),
            }],
            ..Default::default()
        };
        let first_key = script_key(&cfg.providers[0]);
        for id in ["a", "b"] {
            commit_snapshot(&tx, user, id, None, &cfg, vec!["old".into()])
                .await
                .unwrap();
        }
        let old = json!(&cfg);
        cfg.providers[0].revision = "two".into();
        commit_snapshot(&tx, user, "a", Some(old.clone()), &cfg, vec!["new".into()])
            .await
            .unwrap();
        assert_eq!(
            commit_snapshot(
                &tx,
                user,
                "a",
                Some(old.clone()),
                &cfg,
                vec!["stale".into()]
            )
            .await
            .unwrap_err()
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            storage::item(&tx, user, SCRIPTS, &first_key).await.unwrap(),
            Some(json!("old"))
        );
        storage::remove(&tx, user, KIND, Some("b")).await.unwrap();
        prune(&tx, user, Some(old)).await.unwrap();
        assert!(
            storage::item(&tx, user, SCRIPTS, &first_key)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            storage::item(&tx, user, SCRIPTS, &script_key(&cfg.providers[0]))
                .await
                .unwrap(),
            Some(json!("new"))
        );
        tx.commit().await.unwrap();
    }
}
