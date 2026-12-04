use super::{
    Flows,
    config::{Provider, providers},
    identity, oidc,
};
use crate::{
    AppState, Error,
    account::{self, User},
    storage::{self, entities::session},
};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) const SETTINGS: &str = "/play-stats?section=account";
#[derive(Clone)]
pub(super) struct Target {
    name: String,
    session: String,
}
#[derive(Deserialize)]
pub(super) struct Start {
    provider: String,
    #[serde(rename = "currentPassword")]
    secret: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Remove {
    id: String,
    #[serde(rename = "currentPassword")]
    secret: Option<String>,
}

async fn local(state: &AppState, headers: &HeaderMap, flows: &Flows) -> Result<User, Error> {
    let user = account::authenticate(state, headers).await?;
    if user.role == "child"
        || (user.role == "owner" && !flows.allow_owner_binding)
        || account::cookie_token(headers).is_none_or(|t| t.starts_with("f."))
        || account::credentials::unconfirmed_provider(&state.db, &user.username).await?
    {
        return Err(Error::forbidden());
    }
    Ok(user)
}
async fn target(
    state: &AppState,
    headers: &HeaderMap,
    flows: &Flows,
    secret: Option<String>,
) -> Result<Target, Error> {
    let user = local(state, headers, flows).await?;
    if headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(flows.site()?)
        || !headers.contains_key("x-lune-account")
    {
        return Err(Error::forbidden());
    }
    account::profile::check_account(headers, &user)?;
    if user.role == "owner" {
        let secret = secret
            .filter(|value| !value.is_empty() && value.len() <= 1024)
            .ok_or_else(|| Error::bad("请输入当前密码"))?;
        let row = storage::entities::viewer::Entity::find_by_id(&user.username)
            .one(&state.db)
            .await?
            .ok_or_else(Error::unauthorized)?;
        if !account::verify(secret, row.hash)
            .await
            .map_err(account::kdf_error)?
        {
            return Err(Error::bad("当前密码不正确"));
        }
    }
    Ok(Target {
        name: user.username,
        session: account::session_digest(headers)?,
    })
}

pub(super) async fn list(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let user = account::authenticate(&state, &headers).await?;
    if user.role == "child" {
        return Err(Error::forbidden());
    }
    account::profile::check_account(&headers, &user)?;
    let mut rows = Vec::new();
    let allowed = user.role != "owner" || flows.allow_owner_binding;
    if allowed {
        for (key, value) in storage::items(&state.db, &user.username, identity::KIND).await? {
            if value[0].as_str().is_some_and(identity::supports_binding)
                && (key == "subject" || key == identity::identifier(&value))
            {
                rows.push(json!({"id":identity::identifier(&value), "issuer":value[1]}));
            }
        }
    }
    let configured: Vec<_> = providers(&state.config().await?)
        .iter()
        .map(|provider| json!({"id":provider.id,"name":provider.label()}))
        .collect();
    let local_session = allowed
        && account::cookie_token(&headers).is_some_and(|s| !s.starts_with("f."))
        && !account::credentials::unconfirmed_provider(&state.db, &user.username).await?;
    Ok(Json(json!({
        "bindings": rows,
        "providers": configured,
        "siteReady": flows.site().is_ok(),
        "localSession": local_session,
        "allowed": allowed,
    })))
}

pub(super) async fn start(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
    Json(body): Json<Start>,
) -> Result<Response, Error> {
    let target = target(&state, &headers, &flows, body.secret).await?;
    let p = providers(&state.config().await?)
        .into_iter()
        .find(|p| p.id == body.provider)
        .ok_or_else(Error::forbidden)?;
    oidc::begin(&flows, &p, &headers, oidc::Purpose::Bind(target)).await
}
pub(super) async fn complete(
    state: &AppState,
    headers: &HeaderMap,
    p: &Provider,
    sub: &str,
    target: Target,
    allow_owner_binding: bool,
) -> Result<(), Error> {
    if target.session != account::session_digest(headers)?
        || (target.name == state.owner && !allow_owner_binding)
    {
        return Err(Error::forbidden());
    }
    let tx = state.db.begin().await?;
    identity::lock_links(&tx).await?;
    storage::lock_viewer(&tx, &target.name).await?;
    account::credentials::lock_live_session(&tx, &target.name, headers).await?;
    if !providers(&storage::locked_config(&tx).await?).contains(p)
        || account::credentials::unconfirmed_provider(&tx, &target.name).await?
    {
        return Err(Error::forbidden());
    }
    identity::bind(&tx, &target.name, json!([p.method(), p.issuer, sub])).await?;
    tx.commit().await?;
    Ok(())
}
pub(super) async fn remove(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
    Json(body): Json<Remove>,
) -> Result<Json<Value>, Error> {
    let target = target(&state, &headers, &flows, body.secret).await?;
    let tx = state.db.begin().await?;
    identity::lock_links(&tx).await?;
    storage::lock_viewer(&tx, &target.name).await?;
    account::credentials::lock_live_session(&tx, &target.name, &headers).await?;
    if account::credentials::unconfirmed_provider(&tx, &target.name).await? {
        return Err(Error::forbidden());
    }
    let rows = storage::items(&tx, &target.name, identity::KIND).await?;
    let key = rows
        .iter()
        .find(|(key, v)| {
            v[0].as_str().is_some_and(identity::supports_binding)
                && (*key == "subject" || **key == body.id)
                && identity::identifier(v) == body.id
        })
        .map(|(k, _)| k)
        .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Binding not found".into()))?;
    storage::remove(&tx, &target.name, identity::KIND, Some(key)).await?;
    // The local session used for removal remains usable, including when the removed IdP is offline.
    session::Entity::delete_many()
        .filter(session::Column::Username.eq(&target.name))
        .filter(session::Column::Digest.ne(target.session))
        .exec(&tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
