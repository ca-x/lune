//! Only an OIDC subject or an authenticated Telegram private-chat sender can establish a binding.
mod bindings;
pub(super) mod bootstrap;
mod config;
mod identity;
pub(super) use identity::{KIND as IDENTITY_KIND, owner_links, validate_backup};
pub(crate) use management::preserve_owner_sign_in;
mod diagnostics;
mod github;
mod management;
mod oidc;
mod telegram;
#[cfg(test)]
mod tests;

use crate::{AppState, Error};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use config::{Telegram, providers, site_base};
use futures_util::{StreamExt, stream};
use rand::{RngCore, rngs::OsRng};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

const TTL: Duration = Duration::from_secs(300);
const COOKIE: &str = "__Host-lune-federation";

pub(super) fn admin_routes() -> Router<AppState> {
    management::routes()
}

pub(super) fn routes() -> Router<AppState> {
    router(
        std::env::var("SITE_BASE")
            .ok()
            .as_deref()
            .and_then(site_base),
        oidc::transport(),
    )
}
fn router(site: Option<String>, http: oidc::Transport) -> Router<AppState> {
    router_with_policy(
        site,
        http,
        bootstrap::Authority::from_env(),
        std::env::var("LUNE_OIDC_ALLOW_OWNER_BINDING").as_deref() == Ok("true"),
    )
}
fn router_with_policy(
    site: Option<String>,
    http: oidc::Transport,
    setup: Option<bootstrap::Authority>,
    allow_owner_binding: bool,
) -> Router<AppState> {
    let flows = Flows {
        site,
        discovery: Default::default(),
        oidc: Pending::default(),
        telegram: Pending::default(),
        magic: Pending::default(),
        owner_setup: Pending::default(),
        setup,
        allow_owner_binding,
        network: Semaphore::new(16),
        http,
    };
    Router::new()
        .route("/api/auth/providers", get(list))
        .route(
            "/api/auth/oidc/diagnostics",
            get(diagnostics::deployment).post(diagnostics::probe),
        )
        .route("/api/auth/oidc/bindings", get(bindings::list))
        .route("/api/auth/oidc/bind", post(bindings::start))
        .route("/api/auth/oidc/unbind", post(bindings::remove))
        .route("/api/auth/oidc/login", get(oidc::login))
        .route("/api/auth/oidc/setup", post(bootstrap::finish))
        .route("/api/auth/oidc/callback", get(oidc::callback))
        .route("/api/auth/oidc/callback/{provider}", get(oidc::callback))
        .route("/api/telegram/login", get(telegram::login))
        .route("/api/telegram/send-magic-link", post(telegram::start_json))
        .route("/api/telegram/webhook", post(telegram::webhook))
        .route("/api/telegram/verify", post(telegram::verify))
        .layer(Extension(Arc::new(flows)))
}
struct Flows {
    site: Option<String>,
    discovery: oidc::Discovery,
    http: oidc::Transport,
    network: Semaphore,
    oidc: Pending<oidc::Grant>,
    telegram: Pending<telegram::Challenge>,
    magic: Pending<telegram::Magic>,
    owner_setup: Pending<bootstrap::Candidate>,
    setup: Option<bootstrap::Authority>,
    allow_owner_binding: bool,
}
impl Flows {
    fn site(&self) -> Result<&str, Error> {
        self.site.as_deref().ok_or_else(Error::forbidden)
    }
}
async fn list(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let setup_required = super::deployment::pending(&state.db).await?;
    if flows.site.is_none() {
        return Ok(Json(json!({"oidc":[], "telegram":false})));
    }
    let cfg = state.config().await?;
    let available = stream::iter(providers(&cfg))
        .filter(|p| {
            std::future::ready(
                !setup_required
                    || flows.setup.as_ref().is_some_and(|setup| {
                        p.id == setup.provider && p.protocol == config::Protocol::Oidc
                    }),
            )
        })
        .map(|p| {
            let flows = Arc::clone(&flows);
            async move {
                if p.protocol == config::Protocol::Github
                    || oidc::discover(&flows, &p).await.is_ok()
                {
                    Some(p)
                } else {
                    None
                }
            }
        })
        .buffered(4)
        .filter_map(std::future::ready)
        .collect::<Vec<_>>()
        .await;
    let oidc: Vec<_> = available
        .iter()
        .map(|p| json!({"id":p.id,"name":p.label()}))
        .collect();
    let mut result =
        json!({"oidc":oidc, "telegram":!setup_required && Telegram::parse(&cfg).is_some()});
    if setup_required && bootstrap::verified(&flows, &headers) {
        result["setupUsername"] = json!(state.owner);
    }
    if let Some(provider) = available.iter().find(|p| {
        (setup_required && result["setupUsername"].is_null()) || p.auto_login && !setup_required
    }) {
        result["autoLogin"] = json!(provider.id);
    }
    Ok(Json(result))
}

struct Pending<T>(Mutex<HashMap<String, (Instant, T)>>);
impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}
impl<T> Pending<T> {
    fn contains(&self, key: &str) -> bool {
        self.0.lock().is_ok_and(|rows| {
            rows.get(key)
                .is_some_and(|(expiry, _)| *expiry > Instant::now())
        })
    }
    fn insert(&self, key: String, value: T) -> Result<(), Error> {
        let mut rows = self.0.lock().map_err(Error::internal)?;
        let now = Instant::now();
        rows.retain(|_, (expiry, _)| *expiry > now);
        if rows.len() >= 1024 {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many pending sign-ins".into(),
            ));
        }
        rows.insert(key, (now + TTL, value));
        Ok(())
    }
    fn take(&self, key: &str) -> Result<T, Error> {
        self.0
            .lock()
            .map_err(Error::internal)?
            .remove(key)
            .filter(|(expiry, _)| *expiry > Instant::now())
            .map(|(_, v)| v)
            .ok_or_else(Error::unauthorized)
    }
}
fn random() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn valid_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn browser(headers: &HeaderMap) -> Option<&str> {
    let mut matches = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|s| s.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE);
    let (_, value) = matches.next()?;
    (matches.next().is_none() && valid_token(value)).then_some(value)
}
fn bind_cookie(mut response: Response, secret: &str) -> Result<Response, Error> {
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "{COOKIE}={secret}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={}",
            TTL.as_secs()
        ))
        .map_err(Error::internal)?,
    );
    Ok(response)
}
fn bound_key(browser_hash: &str, token: &str) -> String {
    super::digest(&format!("{browser_hash}:{token}"))
}

fn browser_result(result: Result<Response, Error>) -> Response {
    result.unwrap_or_else(|e| {
        let location = if e.0 == StatusCode::FORBIDDEN {
            "/login?federation=denied"
        } else {
            "/login?federation=failed"
        };
        Redirect::to(location).into_response()
    })
}
