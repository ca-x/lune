//! Deployment recovery and self-service credentials share the viewer row and revocation transaction.
use super::{Reply, User, cookie_token, hash_secret, kdf_error, revoke, validate_secret, verify};
use crate::{
    AppState, Error,
    storage::{
        self,
        entities::{session, viewer},
    },
};
use axum::{Extension, Json, extract::State, http::HeaderMap};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
    TransactionTrait,
};
use serde::Deserialize;
use serde_json::json;

const FEDERATION: &str = "federation_identity";
pub(super) const LOCAL: &str = "local_password_set";

pub(super) async fn mark_local(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<(), sea_orm::DbErr> {
    if name.starts_with("ext-") {
        storage::put(db, name, FEDERATION, LOCAL, json!(true)).await?;
    }
    Ok(())
}

pub(super) async fn unconfirmed_provider(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<bool, sea_orm::DbErr> {
    Ok(storage::item(db, name, FEDERATION, LOCAL).await?.is_none()
        && storage::item(db, name, FEDERATION, "subject")
            .await?
            .is_some())
}

pub(super) async fn can_initialize(
    db: &impl ConnectionTrait,
    user: &User,
    headers: &HeaderMap,
) -> Result<bool, Error> {
    // Pre-upgrade identity rows have a random Argon2 hash indistinguishable from a user-set one.
    // Only a verified provider sign-in can claim first setup until a local credential is confirmed.
    if !cookie_token(headers).is_some_and(|t| t.starts_with("f.")) {
        return Ok(false);
    }
    if user.role == "owner" {
        return Ok(super::deployment::needs_local_credential(db).await?);
    }
    Ok(unconfirmed_provider(db, &user.username).await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Change {
    current_password: Option<String>,
    new_password: String,
}

pub(super) async fn change(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Reply {
    super::profile::check_account(&headers, &user)?;
    validate_secret(&change.new_password)?;
    let name = &user.username;
    let row = viewer::Entity::find_by_id(name)
        .one(&s.db)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let setup = can_initialize(&s.db, &user, &headers).await?;
    if setup && user.role == "owner" {
        super::deployment::validate_recovery_secret(&change.new_password)?;
    }
    if !setup {
        let old = change
            .current_password
            .filter(|v| !v.is_empty() && v.len() <= 1024)
            .ok_or_else(|| Error::bad("请输入当前密码"))?;
        if change.new_password == old {
            return Err(Error::bad("新密码须与当前密码不同"));
        }
        if !verify(old, row.hash.clone()).await.map_err(kdf_error)? {
            return Err(Error::bad("当前密码不正确"));
        }
    }
    let hash = hash_secret(change.new_password).await.map_err(kdf_error)?;
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, name).await?;
    lock_live_session(&tx, name, &headers).await?;
    if setup && !can_initialize(&tx, &user, &headers).await? {
        return Err(Error::bad("请输入当前密码"));
    }
    let updated = viewer::Entity::update_many()
        .col_expr(viewer::Column::Hash, sea_orm::sea_query::Expr::value(hash))
        .filter(viewer::Column::Username.eq(name))
        .filter(viewer::Column::Hash.eq(row.hash))
        .filter(viewer::Column::Banned.eq(false))
        .exec(&tx)
        .await?;
    if updated.rows_affected != 1 {
        return Err(Error::unauthorized());
    }
    mark_local(&tx, name).await?;
    if setup && user.role == "owner" {
        super::deployment::set_owner(&tx, name).await?;
    }
    revoke(&tx, name).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true,"success":true})))
}

pub(crate) async fn require_live_session(
    db: &impl ConnectionTrait,
    name: &str,
    headers: &HeaderMap,
) -> Result<(), Error> {
    check_live_session(db, name, headers, false).await
}

/// Call after locking the viewer row. Logout's DELETE waits for this transaction
/// and never acquires the viewer lock. Read-only snapshots use `require_live_session`.
pub(crate) async fn lock_live_session(
    db: &DatabaseTransaction,
    name: &str,
    headers: &HeaderMap,
) -> Result<(), Error> {
    check_live_session(db, name, headers, true).await
}

async fn check_live_session(
    db: &impl ConnectionTrait,
    name: &str,
    headers: &HeaderMap,
    lock: bool,
) -> Result<(), Error> {
    let query = session::Entity::find_by_id(super::session_digest(headers)?)
        .filter(session::Column::Username.eq(name))
        .filter(session::Column::Expires.gt(super::now()));
    let query = if lock { query.lock_shared() } else { query };
    if query.one(db).await?.is_none() {
        return Err(Error::unauthorized());
    }
    Ok(())
}
