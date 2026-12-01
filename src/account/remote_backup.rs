//! Owner-controlled encrypted remote snapshots. Destination secrets live outside the exported tables.
use super::{User, backup, now};
use crate::{AppState, Error, plugins};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
mod store;
mod transport;
use store::{Input, Target};
type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;
const ROOT: &str = "/api/admin/remote-backups";
const REMOTE_BUDGET: Duration = Duration::from_secs(90);
#[derive(Clone)]
pub(crate) struct RemoteBackup {
    slots: Arc<Semaphore>,
}
impl Default for RemoteBackup {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(4)),
        }
    }
}
impl RemoteBackup {
    fn slot(&self) -> Result<OwnedSemaphorePermit> {
        self.slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "Backup service busy".into()))
    }
}
fn conflict() -> Error {
    Error(
        StatusCode::CONFLICT,
        "Backup destination or object changed, or an operation is running".into(),
    )
}
fn timed_out() -> Error {
    Error(StatusCode::GATEWAY_TIMEOUT, "timeout".into())
}
async fn access(s: &AppState) -> Result<Arc<RemoteBackup>> {
    if !plugins::enabled(s, &s.owner, "remote-backup").await? {
        return Err(Error::forbidden());
    }
    s.plugins.service::<RemoteBackup>()
}
async fn owner(s: &AppState, u: &User) -> Result<Arc<RemoteBackup>> {
    if u.username != s.owner || u.role != "owner" {
        return Err(Error::forbidden());
    }
    access(s).await
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(ROOT, get(index).post(create))
        .route("/api/admin/remote-backups/test", post(test))
        .route("/api/admin/remote-backups/restore", post(restore))
        .route(
            "/api/admin/remote-backups/{id}",
            axum::routing::put(edit).delete(remove),
        )
        .route("/api/admin/remote-backups/{id}/run", post(run))
        .route("/api/admin/remote-backups/{id}/objects", get(objects))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: String,
}
async fn index(State(s): State<AppState>, Extension(u): Extension<User>) -> Reply {
    owner(&s, &u).await?;
    Ok(Json(
        json!({"backends":store::read(&s).await?.iter().map(Target::public).collect::<Vec<_>>()}),
    ))
}
async fn create(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Json(input): Json<Input>,
) -> Reply {
    owner(&s, &u).await?;
    Ok(Json(store::save(&s, None, input).await?))
}
async fn edit(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Json(input): Json<Input>,
) -> Reply {
    owner(&s, &u).await?;
    Ok(Json(store::save(&s, Some(id), input).await?))
}
async fn remove(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Revision>,
) -> Reply {
    owner(&s, &u).await?;
    store::remove(&s, id, q.revision).await?;
    Ok(Json(json!({"ok":true})))
}
async fn target(s: &AppState, id: &str, revision: &str) -> Result<Target> {
    let targets = store::read(s).await?;
    let t = store::find(&targets, id)?;
    t.current(revision)?;
    Ok(t.clone())
}
async fn objects(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Revision>,
) -> Reply {
    let _permit = owner(&s, &u).await?.slot()?;
    let t = target(&s, &id, &q.revision).await?;
    let list = tokio::time::timeout(REMOTE_BUDGET, transport::list(&s, &t.config, false))
        .await
        .map_err(|_| timed_out())??;
    Ok(Json(json!({"objects":list,"revision":t.revision})))
}
async fn test(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Json(input): Json<Input>,
) -> Reply {
    let _permit = owner(&s, &u).await?.slot()?;
    let t = match input.id {
        Some(id) => Some(target(&s, &id, input.revision.as_deref().unwrap_or_default()).await?),
        None => None,
    };
    let cfg = input.config.prepare(t.as_ref().map(|t| &t.config), true)?;
    let outcome = tokio::time::timeout(Duration::from_secs(12), transport::list(&s, &cfg, true))
        .await
        .unwrap_or_else(|_| Err(timed_out()));
    match outcome {
        Ok(_) => Ok(Json(json!({"ok":true,"reason":"ok"}))),
        Err(Error(StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT, reason)) => {
            Ok(Json(json!({"ok":false,"reason":reason})))
        }
        Err(e) => Err(e),
    }
}
async fn execute(s: &AppState, id: &str, revision: &str, scheduled: bool) -> Result<Value> {
    let _permit = access(s).await?.slot()?;
    let job = store::claim(s, id, revision, scheduled).await?;
    let work = async {
        let (created, data) =
            backup::export_encrypted(s, job.config.backup_password.clone()).await?;
        let size = data.len();
        let name = format!(
            "lune-{created}-{}-{:x}.dat",
            job.claim.as_deref().ok_or_else(conflict)?,
            Sha256::digest(&data)
        );
        transport::upload(s, &job, &name, data).await?;
        Ok(json!({"name":name,"size":size}))
    };
    let outcome = tokio::time::timeout(REMOTE_BUDGET, work)
        .await
        .unwrap_or_else(|_| Err(timed_out()));
    store::finish(s, &job, outcome.is_ok()).await?;
    outcome
}
async fn run(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Json(q): Json<Revision>,
) -> Reply {
    owner(&s, &u).await?;
    Ok(Json(execute(&s, &id, &q.revision, false).await?))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Restore {
    backend_id: String,
    revision: String,
    object: transport::Object,
    #[serde(default)]
    backup_password: String,
}
async fn restore(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    headers: axum::http::HeaderMap,
    Json(q): Json<Restore>,
) -> Reply {
    let _permit = owner(&s, &u).await?.slot()?;
    let t = target(&s, &q.backend_id, &q.revision).await?;
    let secret = if q.backup_password.is_empty() {
        t.config.backup_password.clone()
    } else {
        q.backup_password
    };
    if secret.len() > 1024 {
        return Err(Error::bad("Invalid backup passphrase"));
    }
    let data = tokio::time::timeout(REMOTE_BUDGET, transport::download(&s, &t.config, &q.object))
        .await
        .map_err(|_| timed_out())??;
    access(&s).await?;
    backup::import_encrypted(&s, secret, data, &headers, (&t.id, &t.revision)).await
}
pub(crate) fn start(s: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut clock = tokio::time::interval(Duration::from_secs(15));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            clock.tick().await;
            if let Err(e) = tick(&s).await
                && e.0 != StatusCode::FORBIDDEN
            {
                tracing::warn!(status = e.0.as_u16(), "remote backup scheduler unavailable");
            }
        }
    })
}
async fn tick(s: &AppState) -> Result<()> {
    access(s).await?;
    for t in store::read(s).await? {
        if t.busy() {
            continue;
        }
        if t.claim.is_some() {
            let _gate = super::background_write().await;
            access(s).await?;
            store::finish(s, &t, false).await?;
        }
        if t.config.enabled && t.next_run_at.is_some_and(|n| n <= now()) {
            let _gate = super::background_write().await;
            if let Err(e) = execute(s, &t.id, &t.revision, true).await
                && e.0 != StatusCode::CONFLICT
            {
                tracing::warn!(status = e.0.as_u16(), "remote backup job did not finish");
            }
        }
    }
    Ok(())
}

pub(super) async fn authorize_restore(
    tx: &sea_orm::DatabaseTransaction,
    owner: &str,
    id: &str,
    revision: &str,
) -> Result<()> {
    store::authorized(tx, owner, id, revision).await.map(|_| ())
}
async fn authorize_upload(s: &AppState, job: &Target) -> Result<()> {
    let current = store::authorized(&s.db, &s.owner, &job.id, &job.revision).await?;
    if !current.busy() || current.claim != job.claim {
        return Err(conflict());
    }
    Ok(())
}
