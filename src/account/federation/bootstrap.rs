//! First-run OIDC proves a deployment-configured identity before accepting a local credential.
use super::{Flows, bound_key, browser, config, identity, random, valid_token};
use crate::{
    AppState, Error,
    account::{self, deployment},
    storage::{
        self,
        entities::{setting, viewer},
    },
};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Redirect, Response},
};
use sea_orm::{ConnectionTrait, DbErr, EntityTrait, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

const COOKIE: &str = "__Host-lune-owner-setup";

pub(super) struct Authority {
    pub(super) provider: String,
    rule: Rule,
}

enum Rule {
    Subject(String),
    Group(String),
}

impl Authority {
    pub(super) fn from_env() -> Option<Self> {
        let value = |key| std::env::var(key).ok().filter(|s| !s.trim().is_empty());
        if value("LUNE_OIDC_ALLOW_SETUP").as_deref() != Some("true") {
            return None;
        }
        let rule = match (
            value("LUNE_OIDC_SETUP_SUBJECT"),
            value("LUNE_OIDC_SETUP_GROUP"),
        ) {
            (Some(subject), None) if subject.is_ascii() && subject.len() <= 255 => {
                Rule::Subject(subject)
            }
            (None, Some(group)) if group.len() <= 256 => Rule::Group(group),
            _ => return None,
        };
        Some(Self {
            provider: value("LUNE_OIDC_SETUP_PROVIDER")?,
            rule,
        })
    }

    pub(super) fn group(&self) -> Option<&str> {
        match &self.rule {
            Rule::Group(group) => Some(group),
            Rule::Subject(_) => None,
        }
    }

    pub(super) fn matches_subject(&self, sub: &str) -> bool {
        matches!(&self.rule, Rule::Subject(expected) if expected == sub)
    }

    #[cfg(test)]
    pub(super) fn test_group(provider: &str, group: &str) -> Self {
        Self {
            provider: provider.into(),
            rule: Rule::Group(group.into()),
        }
    }
}

pub(in crate::account) fn configured(cfg: &Value) -> bool {
    std::env::var("SITE_BASE")
        .ok()
        .and_then(|s| config::site_base(&s))
        .is_some()
        && Authority::from_env().is_some_and(|setup| {
            config::providers(cfg)
                .iter()
                .any(|p| p.id == setup.provider && p.protocol == config::Protocol::Oidc)
        })
}

pub(in crate::account) async fn retire_legacy_grant(
    db: &impl ConnectionTrait,
) -> Result<(), DbErr> {
    setting::Entity::delete_by_id("oidc_first_administrator")
        .exec(db)
        .await?;
    Ok(())
}

pub(super) struct Candidate {
    provider: config::Provider,
    subject: String,
}

fn cookie(value: &str, age: u64) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(&format!(
        "{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={age}"
    ))
    .map_err(Error::internal)
}

fn key(headers: &HeaderMap) -> Option<String> {
    let browser = browser(headers)?;
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE);
    let (_, token) = values.next()?;
    (values.next().is_none() && valid_token(token))
        .then(|| bound_key(&account::digest(browser), token))
}

pub(super) fn verified(flows: &Flows, headers: &HeaderMap) -> bool {
    key(headers).is_some_and(|key| flows.owner_setup.contains(&key))
}

pub(super) fn challenge(
    flows: &Flows,
    headers: &HeaderMap,
    provider: config::Provider,
    subject: String,
) -> Result<Response, Error> {
    let browser = browser(headers).ok_or_else(Error::unauthorized)?;
    let token = random();
    flows.owner_setup.insert(
        bound_key(&account::digest(browser), &token),
        Candidate { provider, subject },
    )?;
    let mut response = Redirect::to("/login?setup=oidc").into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie(&token, super::TTL.as_secs())?);
    super::bind_cookie(response, browser)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Password {
    #[serde(rename = "password")]
    secret: Option<String>,
    #[serde(rename = "confirmPassword")]
    confirmation: Option<String>,
    #[serde(default)]
    defer: bool,
}

pub(super) async fn finish(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
    Json(input): Json<Password>,
) -> Result<Response, Error> {
    if headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(flows.site()?) {
        return Err(Error::forbidden());
    }
    let secret = match (input.defer, input.secret, input.confirmation) {
        (true, None, None) => random(),
        (false, Some(secret), Some(confirmation)) if secret == confirmation => {
            deployment::validate_recovery_secret(&secret)?;
            secret
        }
        _ => return Err(Error::bad("Passwords do not match")),
    };
    let key = key(&headers).ok_or_else(Error::unauthorized)?;
    if !flows.owner_setup.contains(&key) || !deployment::pending(&state.db).await? {
        return Err(Error::unauthorized());
    }
    let hash = account::hash_secret(secret)
        .await
        .map_err(account::kdf_error)?;
    let proof = flows.owner_setup.take(&key)?;
    let tx = state.db.begin().await?;
    deployment::lock(&tx).await?;
    identity::lock_links(&tx).await?;
    let cfg = storage::locked_config(&tx).await?;
    if !deployment::pending(&tx).await?
        || !config::providers(&cfg).contains(&proof.provider)
        || viewer::Entity::find().one(&tx).await?.is_some()
    {
        return Err(Error::forbidden());
    }
    account::create(&tx, &state.owner, hash).await?;
    identity::bind(
        &tx,
        &state.owner,
        json!(["oidc", proof.provider.issuer, proof.subject]),
    )
    .await?;
    let session = if input.defer {
        deployment::set_federated_owner(&tx, &state.owner).await?;
        account::issue_session(&tx, &state.owner, "f.").await?
    } else {
        deployment::set_owner(&tx, &state.owner).await?;
        account::issue(&tx, &state.owner).await?
    };
    account::stats::note_login(&tx, &state.owner, account::now()).await?;
    tx.commit().await?;
    let mut response =
        account::with_cookie(json!({"ok":true}), &session, account::SESSION_SECONDS)?;
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie("", 0)?);
    Ok(response)
}
