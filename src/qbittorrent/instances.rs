//! The deployment owner manages remote daemons. Only authorized submissions receive credentials.
use crate::{
    AppState, Error,
    account::{User, lock_live_session},
    downloads::Instance,
    plugins::preferences,
    storage::{
        self,
        entities::{entry, viewer},
    },
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, DatabaseTransaction, EntityTrait, QuerySelect,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

pub(crate) const KIND: &str = "qbittorrent_instance";
const PLUGIN: &str = "qbittorrent";

type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    revision: String,
    name: String,
    endpoint: String,
    username: String,
    password: String,
    shared: bool,
    enabled: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Connection {
    pub(super) endpoint: String,
    pub(super) username: String,
    pub(super) password: String,
}

impl From<Stored> for Connection {
    fn from(record: Stored) -> Self {
        Self {
            endpoint: record.endpoint,
            username: record.username,
            password: record.password,
        }
    }
}
impl Connection {
    fn edited(
        self,
        endpoint: Option<String>,
        username: Option<String>,
        secret: Option<String>,
    ) -> Result<Self> {
        let target = match endpoint {
            Some(value) => normalize_endpoint(&value)?,
            None => self.endpoint.clone(),
        };
        let name = username.unwrap_or_else(|| self.username.clone());
        if secret.is_none() && (target != self.endpoint || name != self.username) {
            return Err(Error::bad("更换下载地址或用户名时请重新输入或明确清空密码"));
        }
        Self::validated(target, name, secret.unwrap_or(self.password))
    }
    fn validated(endpoint: String, username: String, password: String) -> Result<Self> {
        if !valid_text(&username, 256) || !valid_text(&password, 4096) {
            return Err(Error::bad("无效的下载实例凭据"));
        }
        Ok(Self {
            endpoint,
            username,
            password,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnerView {
    id: String,
    revision: String,
    name: String,
    endpoint: String,
    username: String,
    has_password: bool,
    shared: bool,
    enabled: bool,
}

impl Stored {
    fn owner_view(self, id: String) -> OwnerView {
        OwnerView {
            id,
            revision: self.revision,
            name: self.name,
            endpoint: self.endpoint,
            username: self.username,
            has_password: !self.password.is_empty(),
            shared: self.shared,
            enabled: self.enabled,
        }
    }

    fn visible(&self, owner: bool) -> bool {
        self.enabled && (owner || self.shared)
    }

    fn validate(&self) -> Result<()> {
        if !valid_token(&self.revision)
            || self.name.is_empty()
            || self.name.trim() != self.name
            || !valid_text(&self.name, 256)
            || !valid_text(&self.username, 256)
            || !valid_text(&self.password, 4096)
            || normalize_endpoint(&self.endpoint)? != self.endpoint
        {
            return Err(Error::bad("无效的下载实例设置"));
        }
        Ok(())
    }
}

fn token() -> String {
    format!("{:032x}", rand::random::<u128>())
}
fn valid_token(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_text(s: &str, max: usize) -> bool {
    s.len() <= max && !s.chars().any(char::is_control)
}

fn normalize_endpoint(s: &str) -> Result<String> {
    let invalid = || Error::bad("下载实例地址必须是 HTTP(S) 基础地址，不能包含凭据、查询或片段");
    let authority = s
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .ok_or_else(invalid)?;
    if s.len() > 2048
        || authority.is_empty()
        || authority.contains('@')
        || s.contains('\\')
        || s.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid());
    }
    let mut url = Url::parse(s).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut().map_err(|_| invalid())?.push("");
    }
    if url.as_str().len() > 2048 {
        return Err(invalid());
    }
    Ok(url.into())
}

pub(crate) fn valid_backup_entry(id: &str, value: &Value) -> bool {
    valid_token(id)
        && serde_json::from_value::<Stored>(value.clone()).is_ok_and(|s| s.validate().is_ok())
}

fn decode(value: Value) -> Result<Stored> {
    let instance: Stored = serde_json::from_value(value)
        .map_err(|_| Error::internal("invalid saved qBittorrent instance"))?;
    instance
        .validate()
        .map_err(|_| Error::internal("invalid saved qBittorrent instance"))?;
    Ok(instance)
}

async fn live(state: &AppState, user: &User, headers: &HeaderMap) -> Result<DatabaseTransaction> {
    let tx = state.db.begin().await?;
    // The same account row serializes preference changes, bans, deletion and credential rotation.
    let banned: Option<bool> = viewer::Entity::find_by_id(&user.username)
        .select_only()
        .column(viewer::Column::Banned)
        .lock_exclusive()
        .into_tuple()
        .one(&tx)
        .await?;
    if banned != Some(false) {
        return Err(Error::unauthorized());
    }
    lock_live_session(&tx, &user.username, headers).await?;
    Ok(tx)
}

async fn enabled(tx: &DatabaseTransaction, user: &User) -> Result<bool> {
    Ok(preferences::enabled(tx, &user.username, PLUGIN).await?)
}

fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "下载实例不可用".into())
}

async fn read(tx: &DatabaseTransaction, owner: &str, id: &str) -> Result<Stored> {
    if !valid_token(id) {
        return Err(missing());
    }
    decode(
        storage::item(tx, owner, KIND, id)
            .await?
            .ok_or_else(missing)?,
    )
}

pub(super) async fn available(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
) -> Result<Vec<Instance>> {
    let tx = live(state, user, headers).await?;
    let mut targets = Vec::new();
    if enabled(&tx, user).await? {
        for (id, value) in storage::items(&tx, &state.owner, KIND).await? {
            let record = decode(value)?;
            if record.visible(user.username == state.owner) {
                targets.push(Instance {
                    id,
                    name: record.name,
                    browse_directories: user.username == state.owner,
                });
            }
        }
    }
    tx.commit().await?;
    targets.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(targets)
}

pub(super) async fn resolve(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    origin: crate::downloads::Origin,
    id: &str,
) -> Result<(String, Connection)> {
    let tx = live(state, user, headers).await?;
    origin.check(&tx, &user.username).await?;
    if !enabled(&tx, user).await? {
        return Err(Error::forbidden());
    }
    let record = read(&tx, &state.owner, id).await?;
    if !record.visible(user.username == state.owner) {
        return Err(missing());
    }
    tx.commit().await?;
    Ok((record.name.clone(), record.into()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    expected_user: String,
    revision: Option<String>,
}

async fn owner(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    expected: &Expected,
) -> Result<DatabaseTransaction> {
    let tx = live(state, user, headers).await?;
    if expected.expected_user != user.username {
        return Err(Error(StatusCode::CONFLICT, "当前登录账号已变更".into()));
    }
    if user.username != state.owner || !enabled(&tx, user).await? {
        return Err(Error::forbidden());
    }
    Ok(tx)
}

#[derive(Serialize)]
struct List {
    instances: Vec<OwnerView>,
}
async fn list(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
) -> Result<Json<List>> {
    let tx = owner(&s, &user, &headers, &q).await?;
    let mut instances: Vec<_> = storage::items(&tx, &s.owner, KIND)
        .await?
        .into_iter()
        .map(|(id, v)| Ok(decode(v)?.owner_view(id)))
        .collect::<Result<_>>()?;
    tx.commit().await?;
    instances.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(Json(List { instances }))
}

fn default_enabled() -> bool {
    true
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    endpoint: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    shared: bool,
    #[serde(default = "default_enabled")]
    enabled: bool,
}

async fn create(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
    Json(input): Json<Create>,
) -> Result<(StatusCode, Json<OwnerView>)> {
    let tx = owner(&s, &user, &headers, &q).await?;
    let id = token();
    let record = Stored {
        revision: token(),
        name: input.name.trim().into(),
        endpoint: normalize_endpoint(&input.endpoint)?,
        username: input.username,
        password: input.password,
        shared: input.shared,
        enabled: input.enabled,
    };
    record.validate()?;
    entry::ActiveModel {
        username: Set(s.owner.clone()),
        kind: Set(KIND.into()),
        key: Set(id.clone()),
        value: Set(serde_json::to_value(&record).map_err(Error::internal)?),
    }
    .insert(&tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(record.owner_view(id))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    revision: String,
    name: String,
    endpoint: String,
    username: String,
    shared: bool,
    enabled: bool,
    password: Option<String>,
}
fn check_revision(expected: &str, current: &str) -> Result<()> {
    if expected != current {
        return Err(Error(
            StatusCode::CONFLICT,
            "下载实例已更新，请刷新后重试".into(),
        ));
    }
    Ok(())
}
impl Update {
    fn apply(self, old: Stored) -> Result<Stored> {
        check_revision(&self.revision, &old.revision)?;
        let connection = Connection::from(old).edited(
            Some(self.endpoint),
            Some(self.username),
            self.password,
        )?;
        let record = Stored {
            revision: token(),
            name: self.name.trim().into(),
            endpoint: connection.endpoint,
            username: connection.username,
            password: connection.password,
            shared: self.shared,
            enabled: self.enabled,
        };
        record.validate()?;
        Ok(record)
    }
}
async fn update(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
    Json(input): Json<Update>,
) -> Result<Json<OwnerView>> {
    let tx = owner(&s, &user, &headers, &q).await?;
    let record = input.apply(read(&tx, &s.owner, &id).await?)?;
    storage::put(
        &tx,
        &s.owner,
        KIND,
        &id,
        serde_json::to_value(&record).map_err(Error::internal)?,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(record.owner_view(id)))
}
async fn delete(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let tx = owner(&s, &user, &headers, &q).await?;
    let revision = q
        .revision
        .as_deref()
        .ok_or_else(|| Error::bad("缺少实例修订号"))?;
    check_revision(revision, &read(&tx, &s.owner, &id).await?.revision)?;
    storage::remove(&tx, &s.owner, KIND, Some(&id)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftTest {
    endpoint: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTest {
    revision: String,
    endpoint: Option<String>,
    username: Option<String>,
    password: Option<String>,
}

async fn finish_test(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    q: &Expected,
    connection: Connection,
    saved: Option<(&str, &str)>,
) -> Result<Json<Value>> {
    let result = super::test_connection(connection).await;
    // A different account, a disabled plugin, or a changed target must not receive stale feedback.
    let tx = owner(state, user, headers, q).await?;
    if let Some((id, revision)) = saved {
        check_revision(revision, &read(&tx, &state.owner, id).await?.revision)?;
    }
    tx.commit().await?;
    result?;
    Ok(Json(serde_json::json!({"ok":true})))
}
async fn test_draft(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
    Json(input): Json<DraftTest>,
) -> Result<Json<Value>> {
    owner(&s, &user, &headers, &q).await?.commit().await?;
    let connection = Connection::validated(
        normalize_endpoint(&input.endpoint)?,
        input.username,
        input.password,
    )?;
    finish_test(&s, &user, &headers, &q, connection, None).await
}
async fn test_saved(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<Expected>,
    headers: HeaderMap,
    Json(input): Json<SavedTest>,
) -> Result<Json<Value>> {
    let tx = owner(&s, &user, &headers, &q).await?;
    let old = read(&tx, &s.owner, &id).await?;
    check_revision(&input.revision, &old.revision)?;
    let connection =
        Connection::from(old).edited(input.endpoint, input.username, input.password)?;
    tx.commit().await?;
    finish_test(
        &s,
        &user,
        &headers,
        &q,
        connection,
        Some((&id, &input.revision)),
    )
    .await
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/qbittorrent/instances", get(list).post(create))
        .route("/api/qbittorrent/instances/test", post(test_draft))
        .route("/api/qbittorrent/instances/{id}/test", post(test_saved))
        .route(
            "/api/qbittorrent/instances/{id}",
            put(update).delete(delete),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
}

#[cfg(test)]
mod tests;
