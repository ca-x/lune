//! Account credentials, revocable browser sessions and authenticated personal data.

mod admin;
pub(crate) mod appearance;
mod backup;
mod credentials;
mod deployment;
pub(crate) use deployment::Deployment;
pub(crate) use deployment::pending as setup_pending;
pub(crate) mod remote_backup;
pub(crate) use credentials::{lock_live_session, require_live_session};
mod federation;
pub(crate) use federation::preserve_owner_sign_in;
mod home_douban;
mod home_layout;
mod library;
mod library_revision;
pub(crate) mod licensing;
mod live;
mod login_name;
pub(crate) mod parental;
mod permissions;
pub(crate) use permissions::validate_oidc_defaults;
mod profile;
mod stats;
#[cfg(test)]
mod tests;
pub(crate) mod tracking;
pub(crate) mod watch_history;

use std::time::{SystemTime, UNIX_EPOCH};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{
        HeaderMap, HeaderValue,
        header::{COOKIE, SET_COOKIE},
    },
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rand::{RngCore, rngs::OsRng};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::{
    AppState, Error,
    storage::entities::{session, viewer},
};

type Reply = Result<Json<Value>, Error>;
const SESSION_SECONDS: i64 = 7 * 24 * 60 * 60;
// Four Argon2 jobs use about 76 MiB. Queue short bursts without accumulating waiting requests.
static HASH_WORKERS: Semaphore = Semaphore::const_new(4);
static HASH_QUEUE: Semaphore = Semaphore::const_new(16);

#[derive(Clone, Debug, Serialize)]
pub(crate) struct User {
    /// Stable viewer key retained in the session API for existing callers.
    pub username: String,
    pub admin: bool,
    pub role: &'static str,
}

pub(crate) async fn allows_personal_subscriptions(
    db: &impl sea_orm::ConnectionTrait,
    username: &str,
) -> Result<bool, Error> {
    Ok(viewer::Entity::find_by_id(username)
        .one(db)
        .await?
        .is_some_and(|viewer| !viewer.banned && viewer.hash != parental::CHILD_VIEWER))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credentials {
    username: String,
    #[serde(rename = "password")]
    secret: String,
    confirm_password: Option<String>,
    invite_code: Option<String>,
}

pub(crate) fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/register", post(register))
        .route("/api/invites/validate", post(admin::validate_invite))
        .route("/api/session", get(current_session))
        .merge(parental::public_routes())
        .merge(federation::routes())
}
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/change-password", post(credentials::change))
        .merge(profile::routes())
        .merge(home_douban::routes())
        .merge(home_layout::routes())
        .merge(appearance::routes())
        .merge(live::routes())
        .merge(parental::routes())
        .merge(library::routes())
        .merge(licensing::routes())
        .merge(admin::routes())
        .merge(federation::admin_routes())
        .merge(backup::routes())
        .merge(remote_backup::routes())
        .merge(stats::routes())
        .merge(tracking::routes())
}

pub(crate) async fn read_snapshot(
    db: &sea_orm::DatabaseConnection,
) -> Result<sea_orm::DatabaseTransaction, sea_orm::DbErr> {
    use sea_orm::{AccessMode, DbBackend, IsolationLevel};
    if db.get_database_backend() == DbBackend::Postgres {
        db.begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await
    } else {
        db.begin().await
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn valid_login_fields(username: &str, secret: &str) -> bool {
    !username.is_empty() && username.len() <= 256 && !secret.is_empty() && secret.len() <= 1024
}

pub(crate) fn validate_owner_credentials(owner: &str, secret: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !owner.trim().is_empty() && !secret.trim().is_empty() && valid_login_fields(owner, secret),
        "USERNAME and PASSWORD must be nonblank (maximum 256 and 1024 bytes respectively)"
    );
    Ok(())
}

#[cfg(test)]
pub(crate) use deployment::initialize;

async fn kdf<T: Send + 'static>(
    operation: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let place = HASH_QUEUE.try_acquire()?;
    let permit = HASH_WORKERS.acquire().await?;
    drop(place);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await?
}
fn kdf_error(err: anyhow::Error) -> Error {
    if err.is::<tokio::sync::TryAcquireError>() {
        Error(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "登录请求繁忙，请稍后重试".into(),
        )
    } else {
        Error::internal(err)
    }
}
async fn hash_secret(secret: String) -> anyhow::Result<String> {
    kdf(move || {
        let salt = SaltString::generate(&mut OsRng);
        Ok(Argon2::default()
            .hash_password(secret.as_bytes(), &salt)?
            .to_string())
    })
    .await
}
async fn verify(secret: String, stored: String) -> anyhow::Result<bool> {
    kdf(move || {
        if stored.starts_with("lunatv-scrypt:") {
            return backup::verify_legacy(&secret, &stored);
        }
        let hash = PasswordHash::new(&stored)?;
        Ok(Argon2::default()
            .verify_password(secret.as_bytes(), &hash)
            .is_ok())
    })
    .await
}
fn validate_name(name: &str) -> Result<(), Error> {
    if !(3..=20).contains(&name.len())
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::bad("用户名只能包含字母、数字和下划线，长度3-20位"));
    }
    Ok(())
}
fn validate_secret(secret: &str) -> Result<(), Error> {
    if secret.chars().count() < 6 || secret.len() > 1024 {
        return Err(Error::bad("密码至少 6 个字符，最多 1024 字节"));
    }
    Ok(())
}
async fn create(
    tx: &sea_orm::DatabaseTransaction,
    name: &str,
    hash: String,
) -> Result<(), sea_orm::DbErr> {
    login_name::lock_namespace(tx).await?;
    insert_viewer(tx, name, hash).await
}

async fn insert_viewer(
    tx: &sea_orm::DatabaseTransaction,
    name: &str,
    hash: String,
) -> Result<(), sea_orm::DbErr> {
    if login_name::unavailable(tx, name, None).await? {
        return Err(sea_orm::DbErr::RecordNotInserted);
    }
    viewer::ActiveModel {
        username: Set(name.to_owned()),
        hash: Set(hash),
        admin: Set(false),
        banned: Set(false),
        created: Set(now()),
        ..Default::default()
    }
    .insert(tx)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) async fn create_fixture(
    db: &sea_orm::DatabaseConnection,
    name: &str,
    hash: String,
) -> Result<(), sea_orm::DbErr> {
    let tx = db.begin().await?;
    create(&tx, name, hash).await?;
    tx.commit().await
}
async fn revoke(db: &impl ConnectionTrait, name: &str) -> Result<(), sea_orm::DbErr> {
    session::Entity::delete_many()
        .filter(session::Column::Username.eq(name))
        .exec(db)
        .await?;
    Ok(())
}
fn cookie_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .find_map(|(name, token)| {
            let random = token
                .strip_prefix("f.")
                .or_else(|| token.strip_prefix(parental::COOKIE_PREFIX))
                .unwrap_or(token);
            (name == "user_auth"
                && random.len() == 64
                && random.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(token)
        })
}
fn digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn with_cookie(value: Value, token: &str, seconds: i64) -> Result<Response, Error> {
    let secure = if std::env::var("SITE_BASE").is_ok_and(|url| url.starts_with("https://")) {
        "; Secure"
    } else {
        ""
    };
    let cookie =
        format!("user_auth={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}");
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(Error::internal)?,
    );
    Ok(response)
}
async fn issue(db: &impl ConnectionTrait, name: &str) -> Result<String, Error> {
    issue_session(db, name, "").await
}

async fn issue_session(
    db: &impl ConnectionTrait,
    name: &str,
    prefix: &str,
) -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    // The database authenticates the entire opaque cookie, including its sign-in method.
    let token = format!("{prefix}{token}");
    let timestamp = now();
    session::Entity::delete_many()
        .filter(session::Column::Expires.lte(timestamp))
        .exec(db)
        .await?;
    session::ActiveModel {
        digest: Set(digest(&token)),
        username: Set(name.to_owned()),
        expires: Set(timestamp + SESSION_SECONDS * 1000),
    }
    .insert(db)
    .await?;
    Ok(token)
}
pub(crate) fn session_digest(headers: &HeaderMap) -> Result<String, Error> {
    let token = cookie_token(headers).ok_or_else(Error::unauthorized)?;
    Ok(digest(token))
}
async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<User, Error> {
    let token = cookie_token(headers).ok_or_else(Error::unauthorized)?;
    let user = session_user(state, &digest(token)).await?;
    if token.starts_with(parental::COOKIE_PREFIX) != (user.role == "child") {
        return Err(Error::unauthorized());
    }
    Ok(user)
}
pub(crate) async fn session_user(state: &AppState, digest: &str) -> Result<User, Error> {
    let viewer = session_viewer(&state.db, &state.owner, digest).await?;
    if viewer.role == "child" {
        if parental::module(state).is_none() {
            return Err(Error::unauthorized());
        }
        parental::check_session(state, &viewer.username, digest).await?;
    }
    Ok(viewer)
}

async fn session_viewer(
    db: &impl ConnectionTrait,
    owner: &str,
    digest: &str,
) -> Result<User, Error> {
    let (_, account) = session::Entity::find_by_id(digest)
        .filter(session::Column::Expires.gt(now()))
        .find_also_related(viewer::Entity)
        .one(db)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let user = account
        .filter(|u| !u.banned)
        .ok_or_else(Error::unauthorized)?;
    let role = if user.hash == parental::CHILD_VIEWER {
        if !parental::enabled(db, owner).await? {
            return Err(Error::unauthorized());
        }
        "child"
    } else if user.username == owner {
        "owner"
    } else if user.admin {
        "admin"
    } else {
        "user"
    };
    Ok(User {
        admin: matches!(role, "owner" | "admin"),
        username: user.username,
        role,
    })
}
pub(crate) async fn require_user(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, Error> {
    let user = authenticate(&state, request.headers()).await?;
    if request.uri().path().starts_with("/api/parental-control/")
        && parental::module(&state).is_none()
    {
        return Err(Error::forbidden());
    }
    if user.role == "child" && !parental::allows(request.uri().path()) {
        return Err(Error::forbidden());
    }
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

static RESTORE_GATE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// Background jobs hold this from their initial read through their final write.
pub(crate) async fn background_write() -> tokio::sync::RwLockReadGuard<'static, ()> {
    RESTORE_GATE.read().await
}

// Acquire before session middleware. An in-flight writer finishes before import, or waits
// and authenticates against the restored database after the import has revoked sessions.
pub(crate) async fn guard_restore(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, Error> {
    let path = request.uri().path();
    if request.method() == axum::http::Method::POST
        && matches!(
            path,
            "/api/admin/data_migration/import" | "/api/admin/remote-backups/restore"
        )
    {
        if authenticate(&state, request.headers()).await?.username != state.owner {
            return Err(Error::forbidden());
        }
        let _exclusive = RESTORE_GATE.write().await;
        return Ok(next.run(request).await);
    }
    if !request.method().is_safe() || path.starts_with("/api/auth/oidc/callback") {
        // License changes take the shared guard in their detached commit task.
        if matches!(
            *request.method(),
            axum::http::Method::PUT | axum::http::Method::DELETE
        ) && path == "/api/license"
        {
            return Ok(next.run(request).await);
        }
        let _writer = background_write().await;
        return Ok(next.run(request).await);
    }
    Ok(next.run(request).await)
}
async fn current_session(State(state): State<AppState>, headers: HeaderMap) -> Reply {
    let user = authenticate(&state, &headers).await?;
    let mut value = json!(user);
    if user.role == "owner" && deployment::needs_local_credential(&state.db).await? {
        value["needsLocalPassword"] = true.into();
    }
    Ok(Json(value))
}
async fn login(
    State(state): State<AppState>,
    Json(c): Json<Credentials>,
) -> Result<Response, Error> {
    if !valid_login_fields(&c.username, &c.secret) {
        return Err(Error::bad("用户名或密码无效"));
    }
    let user = login_name::lookup(&state.db, &c.username)
        .await?
        .filter(|u| !u.banned && u.hash != parental::CHILD_VIEWER)
        .ok_or_else(Error::unauthorized)?;
    let upgrade = user
        .hash
        .starts_with("lunatv-scrypt:")
        .then(|| c.secret.clone());
    if !verify(c.secret, user.hash.clone())
        .await
        .map_err(kdf_error)?
    {
        return Err(Error::unauthorized());
    }
    let replacement = match upgrade {
        Some(secret) => Some(hash_secret(secret).await.map_err(kdf_error)?),
        None => None,
    };
    let tx = state.db.begin().await?;
    crate::storage::lock_viewer(&tx, &user.username).await?;
    // Recheck the current credentials after Argon2, including a concurrent rename.
    let current = viewer::Entity::find_by_id(&user.username)
        .filter(viewer::Column::Hash.eq(user.hash))
        .filter(viewer::Column::Banned.eq(false))
        .one(&tx)
        .await?
        .filter(|v| v.accepts_login_name(&c.username))
        .ok_or_else(Error::unauthorized)?;
    if let Some(hash) = replacement {
        viewer::Entity::update_many()
            .col_expr(viewer::Column::Hash, sea_orm::sea_query::Expr::value(hash))
            .filter(viewer::Column::Username.eq(&current.username))
            .exec(&tx)
            .await?;
    }
    credentials::mark_local(&tx, &current.username).await?;
    let token = issue(&tx, &current.username).await?;
    stats::note_login(&tx, &current.username, now()).await?;
    tx.commit().await?;
    with_cookie(json!({"ok":true}), &token, SESSION_SECONDS)
}
fn registration(cfg: &Value, invitation: Option<&str>) -> Result<bool, Error> {
    if cfg.pointer("/UserConfig/AllowRegister") == Some(&Value::Bool(false)) {
        return Err(Error::forbidden());
    }
    let required = cfg.pointer("/UserConfig/RequireInviteCode") == Some(&Value::Bool(true));
    if required && invitation.is_none_or(str::is_empty) {
        return Err(Error::bad("请输入邀请码"));
    }
    Ok(required)
}
async fn register(
    State(state): State<AppState>,
    site: licensing::RequestSite,
    Json(c): Json<Credentials>,
) -> Result<Response, Error> {
    let cfg = state.config().await?;
    registration(&cfg, c.invite_code.as_deref())?;
    validate_name(&c.username)?;
    validate_secret(&c.secret)?;
    if c.confirm_password.as_ref() != Some(&c.secret) {
        return Err(Error::bad("两次输入的密码不一致"));
    }
    if c.username == state.owner {
        return Err(Error::bad("用户名已被使用"));
    }
    let hash = hash_secret(c.secret).await.map_err(kdf_error)?;
    let tx = state.db.begin().await?;
    // Registration settings may have changed while Argon2 ran outside the transaction.
    let cfg = crate::storage::locked_config(&tx).await?;
    if deployment::pending(&tx).await? {
        return Err(Error::forbidden());
    }
    if registration(&cfg, c.invite_code.as_deref())? {
        admin::redeem(
            &tx,
            c.invite_code.as_deref().unwrap_or_default(),
            &c.username,
        )
        .await?;
    }
    state
        .licenses
        .reserve_account(&tx, &state.owner, &site)
        .await?;
    if let Err(e) = insert_viewer(&tx, &c.username, hash).await {
        if login_name::is_conflict(&e) {
            return Err(Error::bad("用户名已被注册"));
        }
        return Err(e.into());
    }
    permissions::new_viewer(&tx, &c.username, None, false).await?;
    let token = issue(&tx, &c.username).await?;
    stats::note_login(&tx, &c.username, now()).await?;
    tx.commit().await?;
    with_cookie(
        json!({"ok":true,"needDelay":false,"message":"注册成功，已自动登录"}),
        &token,
        SESSION_SECONDS,
    )
}
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, Error> {
    if let Some(token) = cookie_token(&headers) {
        let digest = digest(token);
        if token.starts_with(parental::COOKIE_PREFIX) {
            parental::logout(&state, digest).await?;
        } else {
            session::Entity::delete_by_id(digest)
                .exec(&state.db)
                .await?;
        }
    }
    with_cookie(json!({"ok":true}), "", 0)
}
