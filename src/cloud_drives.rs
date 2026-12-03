//! Account-owned file libraries routed through the existing CloudLibrary API.
mod providers;
#[cfg(test)]
mod tests;

use crate::{
    AppState, Error,
    account::{self, User},
    nas::transport,
    openlist::{Scope, require_access, video_type},
    plugins, storage,
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{StreamExt, stream};
use hmac::{Hmac, Mac};
use moka::future::Cache;
use sea_orm::TransactionTrait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::LazyLock, time::Duration};

pub(crate) const DROPBOX: &str = "dropbox";
pub(crate) const PAN123: &str = "pan123";
pub(crate) const ENTRY_KIND: &str = "cloud_drive";
const MAX_CONNECTIONS: usize = 24;
const MAX_REFERENCE: usize = 6400;
const AVAILABILITY_BUDGET: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Dropbox,
    Pan123,
}

impl Provider {
    pub(crate) fn parse(slug: &str) -> Result<Self, Error> {
        match slug {
            DROPBOX => Ok(Self::Dropbox),
            PAN123 => Ok(Self::Pan123),
            _ => Err(unavailable()),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Dropbox => DROPBOX,
            Self::Pan123 => PAN123,
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::Dropbox => "",
            Self::Pan123 => "0",
        }
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "provider",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Credentials {
    Dropbox {
        app_key: String,
        refresh_token: String,
    },
    Pan123 {
        client_id: String,
        client_secret: String,
    },
}

impl Credentials {
    fn provider(&self) -> Provider {
        match self {
            Self::Dropbox { .. } => Provider::Dropbox,
            Self::Pan123 { .. } => Provider::Pan123,
        }
    }

    fn validate(&self) -> Result<(), Error> {
        let (id, secret) = match self {
            Self::Dropbox {
                app_key,
                refresh_token,
            } => (app_key, refresh_token),
            Self::Pan123 {
                client_id,
                client_secret,
            } => (client_id, client_secret),
        };
        check_identifier(id)?;
        if !valid_secret(secret) {
            return Err(Error::bad("Invalid cloud drive credentials"));
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Connection {
    name: String,
    credentials: Credentials,
    revision: String,
}

impl Connection {
    fn new(name: String, credentials: Credentials) -> Self {
        Self {
            name,
            credentials,
            revision: random_id(),
        }
    }

    fn read(id: &str, value: Value) -> Result<Self, Error> {
        if !valid_key(id) {
            return Err(unavailable());
        }
        let row: Self = serde_json::from_value(value).map_err(|_| unavailable())?;
        if !valid_key(&row.revision) {
            return Err(unavailable());
        }
        check_name(&row.name)?;
        row.credentials.validate()?;
        Ok(row)
    }

    fn key(&self, user: &str, id: &str) -> Result<ConnectionKey, Error> {
        let data = serde_json::to_vec(self).map_err(|_| upstream())?;
        Ok(ConnectionKey {
            user: user.into(),
            id: id.into(),
            revision: Sha256::digest(data).into(),
        })
    }
}

/// Validate a personal cloud drive record before restoring the encrypted snapshot.
pub(crate) fn valid_backup_entry(key: &str, value: &Value) -> bool {
    Connection::read(key, value.clone()).is_ok()
}

fn valid_key(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn random_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn check_name(name: &str) -> Result<(), Error> {
    if name.trim().is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err(Error::bad("Enter a valid connection name"));
    }
    Ok(())
}

fn check_identifier(value: &str) -> Result<(), Error> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Error::bad("Enter a valid application key or Client ID"));
    }
    Ok(())
}

fn valid_secret(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())
}

fn unavailable() -> Error {
    Error(
        StatusCode::NOT_FOUND,
        "Cloud drive connection or item unavailable".into(),
    )
}

fn upstream() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Cloud drive did not return a usable response".into(),
    )
}

fn rejected() -> Error {
    Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Cloud drive rejected access. Update or reconnect this account.".into(),
    )
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ConnectionKey {
    user: String,
    id: String,
    revision: [u8; 32],
}

static TOKENS: LazyLock<Cache<ConnectionKey, providers::Access>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(512)
        .time_to_live(Duration::from_secs(300))
        .build()
});
static AVAILABLE: LazyLock<Cache<ConnectionKey, bool>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(1024)
        .time_to_live(Duration::from_secs(20))
        .build()
});

async fn access(key: &ConnectionKey, connection: &Connection) -> Result<providers::Access, Error> {
    if let Some(token) = TOKENS.get(key).await {
        if token.current() {
            return Ok(token);
        }
        TOKENS.invalidate(key).await;
    }
    TOKENS
        .try_get_with_by_ref(key, providers::token(&connection.credentials))
        .await
        .map_err(|err| Error(err.0, err.1.clone()))
}

async fn report_failure(key: &ConnectionKey, error: &Error) {
    if error.0 == StatusCode::UNPROCESSABLE_ENTITY {
        TOKENS.invalidate(key).await;
        AVAILABLE.insert(key.clone(), false).await;
    }
}

async fn lookup(
    state: &AppState,
    user: &str,
    provider: Provider,
    id: &str,
) -> Result<Connection, Error> {
    if !valid_key(id) {
        return Err(unavailable());
    }
    let row = storage::item(&state.db, user, ENTRY_KIND, id)
        .await?
        .ok_or_else(unavailable)?;
    let connection = Connection::read(id, row)?;
    if connection.credentials.provider() != provider {
        return Err(unavailable());
    }
    Ok(connection)
}

async fn unchanged(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    provider: Provider,
    key: &ConnectionKey,
    connection: &Connection,
) -> Result<(), Error> {
    require_access(state, user, headers, scope, provider.id()).await?;
    if lookup(state, &user.username, provider, &key.id).await? != *connection {
        return Err(unavailable());
    }
    Ok(())
}

pub(crate) async fn instances(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    provider: Provider,
) -> Result<Json<Value>, Error> {
    require_access(state, user, headers, scope, provider.id()).await?;
    let rows = storage::items(&state.db, &user.username, ENTRY_KIND).await?;
    let mut connections = rows
        .into_iter()
        .filter_map(|(id, raw)| {
            let connection = Connection::read(&id, raw).ok()?;
            (connection.credentials.provider() == provider).then_some((id, connection))
        })
        .collect::<Vec<_>>();
    if scope.available_only {
        let deadline = tokio::time::Instant::now() + AVAILABILITY_BUDGET;
        let mut checked = Vec::new();
        let mut pending = Vec::new();
        for (id, connection) in connections {
            let key = connection.key(&user.username, &id)?;
            match AVAILABLE.get(&key).await {
                Some(true) => checked.push((id, connection)),
                Some(false) => continue,
                None => pending.push((key, id, connection)),
            }
        }
        let probes = stream::iter(pending)
            .map(|(key, id, connection)| async move {
                let available = AVAILABLE
                    .optionally_get_with_by_ref(&key, async {
                        let result = async {
                            let token = access(&key, &connection).await?;
                            providers::list(provider, &token, provider.root(), None).await
                        }
                        .await;
                        match result {
                            Ok(_) => Some(true),
                            Err(err) if err.0 == StatusCode::UNPROCESSABLE_ENTITY => {
                                TOKENS.invalidate(&key).await;
                                Some(false)
                            }
                            Err(_) => None,
                        }
                    })
                    .await;
                (available == Some(true)).then_some((id, connection))
            })
            .buffer_unordered(4);
        futures_util::pin_mut!(probes);
        while let Ok(Some(result)) = tokio::time::timeout_at(deadline, probes.next()).await {
            checked.extend(result);
        }
        // Reload after upstream I/O. A concurrent disconnect or replacement revokes the old probe.
        require_access(state, user, headers, scope, provider.id()).await?;
        let current = storage::items(&state.db, &user.username, ENTRY_KIND).await?;
        connections = checked
            .into_iter()
            .filter(|(id, connection)| {
                current
                    .get(id)
                    .and_then(|v| Connection::read(id, v.clone()).ok())
                    .as_ref()
                    == Some(connection)
            })
            .collect();
    }
    connections.sort_unstable_by(|(id_a, a), (id_b, b)| a.name.cmp(&b.name).then(id_a.cmp(id_b)));
    Ok(Json(
        json!({"instances":connections.into_iter().map(|(id, c)| json!({"id":id,"name":c.name})).collect::<Vec<_>>() }),
    ))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Reference {
    Folder { id: String },
    Video { id: String, mime: String },
    Cursor { parent: String, cursor: String },
}

fn signer(key: &ConnectionKey, payload: &str) -> Result<Hmac<Sha256>, Error> {
    static SIGNING_KEY: LazyLock<[u8; 32]> = LazyLock::new(rand::random);
    let mut mac = Hmac::<Sha256>::new_from_slice(&*SIGNING_KEY).map_err(|_| upstream())?;
    mac.update(key.user.as_bytes());
    mac.update(b"\0");
    mac.update(key.id.as_bytes());
    mac.update(&key.revision);
    mac.update(payload.as_bytes());
    Ok(mac)
}

fn seal(key: &ConnectionKey, value: Reference) -> Result<String, Error> {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).map_err(|_| upstream())?);
    let tag = URL_SAFE_NO_PAD.encode(signer(key, &payload)?.finalize().into_bytes());
    Ok(format!("{payload}.{tag}"))
}

fn unseal(key: &ConnectionKey, reference: &str) -> Result<Reference, Error> {
    if reference.len() > MAX_REFERENCE {
        return Err(unavailable());
    }
    let (payload, tag) = reference.split_once('.').ok_or_else(unavailable)?;
    let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| unavailable())?;
    signer(key, payload)?
        .verify_slice(&tag)
        .map_err(|_| unavailable())?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| unavailable())?;
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

pub(crate) async fn list(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    provider: Provider,
) -> Result<Json<Value>, Error> {
    require_access(state, user, headers, scope, provider.id()).await?;
    let id = scope.instance.as_deref().ok_or_else(unavailable)?;
    let connection = lookup(state, &user.username, provider, id).await?;
    let key = connection.key(&user.username, id)?;
    let parent = if scope.path.is_empty() {
        provider.root().to_owned()
    } else {
        match unseal(&key, &scope.path)? {
            Reference::Folder { id } => id,
            _ => return Err(unavailable()),
        }
    };
    let cursor = match scope
        .cursor
        .as_deref()
        .map(|cursor| unseal(&key, cursor))
        .transpose()?
    {
        Some(Reference::Cursor {
            parent: bound,
            cursor,
        }) if bound == parent => Some(cursor),
        None => None,
        _ => return Err(unavailable()),
    };
    let token = access(&key, &connection).await?;
    let result = providers::list(provider, &token, &parent, cursor.as_deref()).await;
    unchanged(state, user, headers, scope, provider, &key, &connection).await?;
    let page = match result {
        Ok(page) => page,
        Err(err) => {
            report_failure(&key, &err).await;
            return Err(err);
        }
    };
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for item in page.items {
        if !seen.insert(item.id.clone())
            || item.name.is_empty()
            || item.name.len() > 1024
            || item.name.chars().any(char::is_control)
        {
            continue;
        }
        let entry = if item.folder {
            Reference::Folder { id: item.id }
        } else if let Some(mime) = video_type(&item.name) {
            Reference::Video {
                id: item.id,
                mime: mime.to_owned(),
            }
        } else {
            continue;
        };
        items.push(
            json!({"id":seal(&key, entry)?,"name":item.name,"folder":item.folder,"size":item.size}),
        );
    }
    let next = page
        .next
        .map(|cursor| seal(&key, Reference::Cursor { parent, cursor }))
        .transpose()?;
    Ok(Json(
        json!({"items":items,"next":next.is_some(),"nextCursor":next}),
    ))
}

pub(crate) async fn play(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    provider: Provider,
    method: Method,
) -> Result<Response, Error> {
    require_access(state, user, headers, scope, provider.id()).await?;
    let id = scope.instance.as_deref().ok_or_else(unavailable)?;
    let connection = lookup(state, &user.username, provider, id).await?;
    let key = connection.key(&user.username, id)?;
    let Reference::Video { id: file, mime } = unseal(&key, &scope.path)? else {
        return Err(unavailable());
    };
    let Ok(range) = transport::range_header(headers) else {
        return transport::unsatisfiable(None);
    };
    let token = access(&key, &connection).await?;
    let result = providers::open(provider, &token, &file, headers).await;
    unchanged(state, user, headers, scope, provider, &key, &connection).await?;
    let response = match result {
        Ok(response) => response,
        Err(err) => {
            report_failure(&key, &err).await;
            return Err(err);
        }
    };
    transport::remote_media_response(response, method, headers, range, &mime, upstream)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BeginDropbox {
    name: String,
    app_key: String,
    instance: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DropboxCode {
    attempt: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PanKeys {
    name: String,
    client_id: String,
    client_secret: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Connect {
    Dropbox(DropboxCode),
    Pan123(PanKeys),
}

struct Attempt {
    input: BeginDropbox,
    revision: Option<String>,
    verifier: String,
}

static ATTEMPTS: LazyLock<Cache<(String, String), std::sync::Arc<Attempt>>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(256)
        .time_to_live(Duration::from_secs(600))
        .build()
});

pub(crate) async fn begin_dropbox(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(mut input): Json<BeginDropbox>,
) -> Result<Json<Value>, Error> {
    require_access(&state, &user, &headers, &scope, DROPBOX).await?;
    input.name = input.name.trim().to_owned();
    check_name(&input.name)?;
    check_identifier(&input.app_key)?;
    let revision = match input.instance.as_deref() {
        Some(id) => Some(
            lookup(&state, &user.username, Provider::Dropbox, id)
                .await?
                .revision,
        ),
        None => None,
    };
    let attempt = random_id();
    let verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let url = providers::dropbox_authorize(&input.app_key, &verifier)?;
    ATTEMPTS
        .insert(
            (account::session_digest(&headers)?, attempt.clone()),
            Attempt {
                input,
                revision,
                verifier,
            }
            .into(),
        )
        .await;
    Ok(Json(json!({"attempt":attempt,"url":url.as_str()})))
}

pub(crate) async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<String>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(input): Json<Connect>,
) -> Result<(StatusCode, Json<Value>), Error> {
    let provider = Provider::parse(&library)?;
    let row = save(&state, &user, &headers, &scope, provider, None, input).await?;
    Ok((StatusCode::CREATED, row))
}

pub(crate) async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((library, id)): Path<(String, String)>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(input): Json<Connect>,
) -> Result<Json<Value>, Error> {
    save(
        &state,
        &user,
        &headers,
        &scope,
        Provider::parse(&library)?,
        Some(id),
        input,
    )
    .await
}

async fn save(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    provider: Provider,
    existing: Option<String>,
    input: Connect,
) -> Result<Json<Value>, Error> {
    require_access(state, user, headers, scope, provider.id()).await?;
    let previous = match existing.as_deref() {
        Some(id) => Some(lookup(state, &user.username, provider, id).await?),
        None => None,
    };
    let (connection, token) = match (provider, input) {
        (Provider::Dropbox, Connect::Dropbox(input)) => {
            if !valid_key(&input.attempt) || !valid_secret(&input.code) {
                return Err(Error::bad("Invalid Dropbox authorization code"));
            }
            let attempt = ATTEMPTS
                .remove(&(account::session_digest(headers)?, input.attempt))
                .await
                .filter(|attempt| attempt.input.instance == existing)
                .filter(|attempt| {
                    attempt.revision.as_deref()
                        == previous
                            .as_ref()
                            .map(|connection| connection.revision.as_str())
                })
                .ok_or_else(|| Error::bad("Start Dropbox authorization again"))?;
            let (token, refresh_token) =
                providers::dropbox_exchange(&attempt.input.app_key, &attempt.verifier, &input.code)
                    .await?;
            (
                Connection::new(
                    attempt.input.name.clone(),
                    Credentials::Dropbox {
                        app_key: attempt.input.app_key.clone(),
                        refresh_token,
                    },
                ),
                token,
            )
        }
        (Provider::Pan123, Connect::Pan123(input)) => {
            let name = input.name.trim().to_owned();
            check_name(&name)?;
            let credentials = Credentials::Pan123 {
                client_id: input.client_id,
                client_secret: input.client_secret,
            };
            credentials.validate()?;
            let token = providers::token(&credentials).await?;
            (Connection::new(name, credentials), token)
        }
        _ => {
            return Err(Error::bad(
                "Cloud drive settings do not match this provider",
            ));
        }
    };
    providers::list(provider, &token, provider.root(), None).await?;

    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, headers).await?;
    if !plugins::preferences::enabled(&tx, &user.username, provider.id()).await? {
        return Err(Error::forbidden());
    }
    let id = if let Some(id) = existing {
        let current = storage::item(&tx, &user.username, ENTRY_KIND, &id)
            .await?
            .and_then(|value| Connection::read(&id, value).ok());
        if current != previous {
            return Err(unavailable());
        }
        id
    } else {
        if storage::items(&tx, &user.username, ENTRY_KIND).await?.len() >= MAX_CONNECTIONS {
            return Err(Error::bad("Cloud drive connection limit reached"));
        }
        random_id()
    };
    let serialized = serde_json::to_value(&connection).map_err(|_| upstream())?;
    storage::put(&tx, &user.username, ENTRY_KIND, &id, serialized).await?;
    tx.commit().await?;
    if let Some(previous) = previous {
        let old_key = previous.key(&user.username, &id)?;
        TOKENS.invalidate(&old_key).await;
        AVAILABLE.invalidate(&old_key).await;
    }
    let key = connection.key(&user.username, &id)?;
    TOKENS.insert(key.clone(), token).await;
    AVAILABLE.insert(key, true).await;
    Ok(Json(json!({"id":id,"name":connection.name})))
}

pub(crate) async fn disconnect(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((library, id)): Path<(String, String)>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    let provider = Provider::parse(&library)?;
    require_access(&state, &user, &headers, &scope, provider.id()).await?;
    if !valid_key(&id) {
        return Err(unavailable());
    }
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    if !plugins::preferences::enabled(&tx, &user.username, provider.id()).await? {
        return Err(Error::forbidden());
    }
    let raw = storage::item(&tx, &user.username, ENTRY_KIND, &id)
        .await?
        .ok_or_else(unavailable)?;
    let connection = Connection::read(&id, raw)?;
    if connection.credentials.provider() != provider {
        return Err(unavailable());
    }
    storage::remove(&tx, &user.username, ENTRY_KIND, Some(&id)).await?;
    tx.commit().await?;
    let key = connection.key(&user.username, &id)?;
    TOKENS.invalidate(&key).await;
    AVAILABLE.invalidate(&key).await;
    Ok(StatusCode::NO_CONTENT)
}
