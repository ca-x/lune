//! Session-authenticated, private-by-default watch rooms hosted by this process.
mod admission;
mod protocol;
mod socket;
#[cfg(test)]
mod tests;

use crate::request_origin::websocket as same_origin;
use crate::{AppState, Error, account::User, storage::entities::viewer};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use protocol::Room;
use rand::{RngCore, rngs::OsRng};
use sea_orm::{DatabaseConnection, EntityTrait};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::{RwLock, RwLockWriteGuard};
use url::Url;

type Reply = Result<Json<Value>, Error>;
pub(crate) const PLUGIN_ID: &str = "watch-together";
const EMPTY_TTL: Duration = Duration::from_secs(30 * 60);

/// Shared room registry. The synchronous lock only protects bounded in-memory operations.
#[derive(Clone, Default)]
pub(crate) struct Rooms {
    registry: Arc<Mutex<HashMap<String, Room>>>,
    login_names: Arc<RwLock<()>>,
}

/// Take before opening a rename transaction and publish after it commits. A room creation
/// or join holds the read side through publishing its initial name from the database.
pub(crate) struct LoginNameUpdate<'a> {
    rooms: &'a Rooms,
    _guard: RwLockWriteGuard<'a, ()>,
}

impl LoginNameUpdate<'_> {
    pub(crate) fn publish(self, account: &str, name: &str) {
        for room in self.rooms.lock().values_mut() {
            room.rename(account, name);
        }
    }
}

impl Rooms {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Room>> {
        self.registry.lock().expect("watch room registry poisoned")
    }
    pub(crate) fn disconnect(&self, account: &str) {
        for room in self.lock().values() {
            room.disconnect(account);
        }
    }
    pub(crate) async fn prepare_name_update(&self) -> LoginNameUpdate<'_> {
        LoginNameUpdate {
            rooms: self,
            _guard: self.login_names.write().await,
        }
    }
    async fn with_login_name<T>(
        &self,
        db: &DatabaseConnection,
        account: &str,
        use_name: impl FnOnce(&str) -> T,
    ) -> Result<T, Error> {
        let _guard = self.login_names.read().await;
        let viewer = viewer::Entity::find_by_id(account)
            .one(db)
            .await?
            .filter(|viewer| !viewer.banned)
            .ok_or_else(Error::unauthorized)?;
        Ok(use_name(viewer.login_name()))
    }
    fn prune(&self) -> MutexGuard<'_, HashMap<String, Room>> {
        let mut rooms = self.lock();
        rooms.retain(|_, room| !room.peers.is_empty() || room.last_empty.elapsed() < EMPTY_TTL);
        rooms
    }
}

fn identifier() -> String {
    format!("{:016x}{:016x}", OsRng.next_u64(), OsRng.next_u64())
}

fn failure(status: StatusCode, code: &str) -> Error {
    Error(status, code.into())
}
fn missing() -> Error {
    failure(StatusCode::NOT_FOUND, "room_missing")
}

fn web_url(value: &str) -> Option<Url> {
    if value.len() > 4096 {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

async fn config(state: &AppState) -> Result<Value, Error> {
    Ok(state.config().await?["WatchRoomConfig"].take())
}
async fn enabled(state: &AppState, username: &str) -> Result<Value, Error> {
    if !crate::plugins::preferences::enabled(&state.db, username, PLUGIN_ID).await? {
        return Err(failure(StatusCode::SERVICE_UNAVAILABLE, "rooms_disabled"));
    }
    config(state).await
}

/// Mount inside the session middleware so HTTP and WebSocket upgrades share the same identity.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/watch-room/config", get(settings))
        .route("/api/watch-room/external-status", get(external_status))
        .route("/api/watch-room/rooms", get(owned).post(create))
        .route("/api/watch-room/rooms/public", get(public_rooms))
        .route("/api/watch-room/rooms/{id}/admit", post(admit))
        .route("/api/watch-room/rooms/{id}", get(info).delete(close))
        .route("/api/watch-room/rooms/{id}/ws", get(socket::upgrade))
        .layer(DefaultBodyLimit::max(4096))
}

async fn settings(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    let cfg = enabled(&state, &user.username).await?;
    let external = cfg["externalPageUrl"].as_str().and_then(web_url);
    Ok(Json(
        json!({"enabled":true,"externalPageUrl":external.map(|u| u.to_string()),"externalConfigured":cfg["serverUrl"].as_str().and_then(web_url).is_some(), "admin":user.admin}),
    ))
}

async fn external_status(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    if !user.admin {
        return Err(Error::forbidden());
    }
    let cfg = enabled(&state, &user.username).await?;
    let base = cfg["serverUrl"]
        .as_str()
        .and_then(web_url)
        .filter(|u| u.query().is_none() && u.fragment().is_none())
        .ok_or_else(|| Error::bad("external_unconfigured"))?;
    let endpoint = |name: &str| format!("{}/{name}", base.as_str().trim_end_matches('/'));

    let mut stats = state.http.get(endpoint("stats"));
    if let Some(key) = cfg["authKey"].as_str().filter(|k| !k.is_empty()) {
        stats = stats.bearer_auth(key);
    }
    let (health, stats) = tokio::join!(probe(state.http.get(endpoint("health"))), probe(stats));
    Ok(Json(
        json!({"healthy":health.is_some_and(|body| body["status"] == "ok"),"stats":stats.is_some_and(|body| body.is_object())}),
    ))
}

// A catch-all proxy may serve an HTML error page with HTTP 200. Check the JSON contract.
async fn probe(request: reqwest::RequestBuilder) -> Option<Value> {
    let mut res = request
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > 64 * 1024 {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

async fn owned(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    enabled(&state, &user.username).await?;
    let rooms = state.rooms.prune();
    let mut owned: Vec<_> = rooms
        .iter()
        .filter(|(_, room)| room.host_account == user.username)
        .collect();
    owned.sort_unstable_by(|(a_id, a), (b_id, b)| a.name.cmp(&b.name).then(a_id.cmp(b_id)));
    Ok(Json(Value::Array(
        owned
            .into_iter()
            .map(|(id, room)| json!({"id":id, "name":room.name, "members":room.peers.len()}))
            .collect(),
    )))
}

async fn public_rooms(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    enabled(&state, &user.username).await?;
    let rooms = state.rooms.prune();
    let mut listed: Vec<_> = rooms.iter().filter(|(_, room)| room.listed).collect();
    listed.sort_unstable_by(|(a_id, a), (b_id, b)| a.name.cmp(&b.name).then(a_id.cmp(b_id)));
    Ok(Json(Value::Array(listed.into_iter().map(|(id, room)| {
        json!({"id":id, "name":room.name, "host":room.host_name, "members":room.peers.len(), "locked":room.gate.is_some()})
    }).collect())))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    name: String,
    #[serde(default)]
    is_public: bool,
    #[serde(default)]
    password: String,
}
async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Create>,
) -> Reply {
    enabled(&state, &user.username).await?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::bad("invalid_name"));
    }
    state
        .rooms
        .with_login_name(&state.db, &user.username, |host_name| {
            let mut rooms = state.rooms.prune();
            if rooms.len() >= 64
                || rooms
                    .values()
                    .filter(|r| r.host_account == user.username)
                    .count()
                    >= 4
            {
                return Err(failure(StatusCode::TOO_MANY_REQUESTS, "room_limit"));
            }
            let id = identifier();
            let mut room = Room::new(name.into(), &user.username, host_name);
            room.listed = body.is_public;
            room.gate = admission::Gate::new(&id, &body.password)?;
            rooms.insert(id.clone(), room);
            Ok(Json(json!({"id":id})))
        })
        .await?
}
#[derive(Deserialize)]
struct Admission {
    password: String,
}
async fn admit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Admission>,
) -> Reply {
    enabled(&state, &user.username).await?;
    let session = crate::account::session_digest(&headers)?;
    let mut rooms = state.rooms.prune();
    let room = rooms.get_mut(&id).ok_or_else(missing)?;
    if !room.allows(&user.username, &session)
        && let Some(gate) = &mut room.gate
    {
        gate.admit(&id, session, &body.password)?;
    }
    Ok(Json(json!({"admitted": true})))
}

fn require_admission(room: &Room, account: &str, session: &str) -> Result<(), Error> {
    if room.allows(account, session) {
        Ok(())
    } else {
        Err(failure(StatusCode::LOCKED, "admission_required"))
    }
}

async fn info(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Reply {
    enabled(&state, &user.username).await?;
    let rooms = state.rooms.prune();
    let room = rooms.get(&id).ok_or_else(missing)?;
    require_admission(
        room,
        &user.username,
        &crate::account::session_digest(&headers)?,
    )?;
    Ok(Json(
        json!({"id":id,"name":room.name,"host":room.host_name}),
    ))
}
async fn close(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
) -> Reply {
    enabled(&state, &user.username).await?;
    let mut rooms = state.rooms.prune();
    let room = rooms.get(&id).ok_or_else(missing)?;
    if room.host_account != user.username {
        return Err(Error::forbidden());
    }
    room.end("room_closed");
    rooms.remove(&id);
    Ok(Json(json!({"closed":true})))
}
