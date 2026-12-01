use super::{
    Flows,
    config::{Provider, providers},
    oidc::{self, Purpose},
};
use crate::{AppState, Error, account};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

async fn owner(state: &AppState, headers: &HeaderMap) -> Result<String, Error> {
    if account::authenticate(state, headers).await?.role != "owner" {
        return Err(Error::forbidden());
    }
    account::session_digest(headers)
}
pub(super) async fn deployment(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    owner(&state, &headers).await?;
    Ok(Json(
        json!({"deployment":providers(&json!({})).iter().map(|p| &p.id).collect::<Vec<_>>()}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Probe {
    draft: Option<Value>,
    deployment: Option<String>,
    #[serde(default)]
    legacy: bool,
    #[serde(default)]
    authorize: bool,
}
pub(super) async fn probe(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
    Json(body): Json<Probe>,
) -> Result<Response, Error> {
    let session = owner(&state, &headers).await?;
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(flows.site()?) {
        return Err(Error::forbidden());
    }
    // Environment secrets can only be used with their own immutable deployment endpoints.
    let p = match (body.draft, body.deployment) {
        (Some(mut draft), None) if draft.is_object() => {
            draft["enabled"] = true.into();
            Provider::parse(&draft, body.legacy)
        }
        (None, Some(id)) => providers(&json!({})).into_iter().find(|p| p.id == id),
        _ => None,
    }
    .ok_or_else(|| Error::bad("Invalid OIDC provider configuration"))?;
    if body.authorize {
        let purpose = Purpose::Probe(Box::new(p.clone()), session);
        return oidc::begin(&flows, &p, &headers, purpose).await;
    }
    oidc::probe_discovery(&flows, &p).await?;
    Ok(Json(json!({"ok":true})).into_response())
}
pub(super) async fn check(
    state: &AppState,
    headers: &HeaderMap,
    session: &str,
) -> Result<(), Error> {
    if owner(state, headers).await? != session {
        return Err(Error::forbidden());
    }
    Ok(())
}
pub(super) fn result(success: bool) -> Response {
    let (status, text) = if success {
        (
            StatusCode::OK,
            "身份令牌验证通过。可关闭此标签页。<p lang=en>ID token verified. You can close this tab.</p>",
        )
    } else {
        (
            StatusCode::BAD_REQUEST,
            "授权验证未完成。可关闭此标签页并检查配置。<p lang=en>Authorization failed. Close this tab and check the configuration.</p>",
        )
    };
    (status,[(header::CACHE_CONTROL,"no-store"),(header::REFERRER_POLICY,"no-referrer")],Html(format!("<!doctype html><html lang=zh-CN><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>LUNE · OIDC</title><main><h1>LUNE · OIDC</h1>{text}</main></html>"))).into_response()
}
