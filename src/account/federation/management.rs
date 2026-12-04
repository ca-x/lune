//! Owner-facing provider configuration. Deployment credentials never enter the saved list.
use super::{
    config::{Protocol, Provider, providers, saved_rows, site_base, url_char},
    github,
};
use crate::{
    AppState, Error,
    account::{self, User},
    storage,
};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

const PATH: &str = "/api/admin/login-providers";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(PATH, get(list).patch(update))
}

fn owner(user: &User) -> Result<(), Error> {
    if user.role == "owner" {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}

fn revision(cfg: &Value) -> String {
    crate::config::version(&json!([
        cfg.get("OIDCProviders"),
        cfg.get("OIDCAuthConfig")
    ]))
}

pub(crate) async fn preserve_owner_sign_in(
    tx: &DatabaseTransaction,
    owner: &str,
    before: &Value,
    after: &Value,
) -> Result<(), Error> {
    if before.get("OIDCProviders") == after.get("OIDCProviders")
        && before.get("OIDCAuthConfig") == after.get("OIDCAuthConfig")
    {
        return Ok(());
    }
    if !account::deployment::needs_local_credential(tx).await? {
        return Ok(());
    }
    let bindings = super::owner_links(tx, owner).await?;
    let current = providers(before);
    let usable = providers(after).into_iter().any(|provider| {
        bindings
            .iter()
            .any(|link| link.value[0] == provider.method() && link.value[1] == provider.issuer)
            && (current.is_empty()
                || current.iter().any(|original| {
                    provider.protocol == original.protocol
                        && provider.issuer == original.issuer
                        && provider.client_id == original.client_id
                        && provider.client_secret == original.client_secret
                        && provider.callback_path() == original.callback_path()
                }))
    });
    if usable {
        Ok(())
    } else {
        Err(Error(
            StatusCode::CONFLICT,
            "OWNER_RECOVERY_REQUIRED".into(),
        ))
    }
}

fn summary(row: &Value, site: Option<&str>) -> Option<Value> {
    let id = row["id"].as_str()?;
    let callback = if row["legacyCallback"] == true && id == "oidc" {
        "/api/auth/oidc/callback".into()
    } else {
        format!("/api/auth/oidc/callback/{id}")
    };
    let protocol = if row["protocol"] == "github" {
        "github"
    } else {
        "oidc"
    };
    Some(
        json!({"id":id,"name":row["name"].as_str().filter(|name|!name.trim().is_empty()).or_else(||row["buttonText"].as_str().filter(|name|!name.trim().is_empty())).unwrap_or(id),
        "protocol":protocol,"issuer":row["issuer"],"clientId":row["clientId"],
        "enabled":row["enabled"] == true,"enableRegistration":row["enableRegistration"] == true,
        "hasSecret":row["clientSecret"].as_str().is_some_and(|secret|!secret.trim().is_empty()),
        "callback":format!("{}{callback}", site.unwrap_or_default()),"managed":false}),
    )
}

fn snapshot(cfg: &Value) -> Value {
    let site = std::env::var("SITE_BASE")
        .ok()
        .and_then(|value| site_base(&value));
    let environment = providers(&json!({}));
    let saved = saved_rows(cfg);
    let mut rows: Vec<_> = saved
        .iter()
        .filter(|row| !environment.iter().any(|p| row["id"] == p.id))
        .filter_map(|row| summary(row, site.as_deref()))
        .collect();
    rows.extend(environment.into_iter().map(|p| json!({"id":p.id,"name":p.label(),"issuer":p.issuer,"clientId":p.client_id,
        "callback":format!("{}{}",site.as_deref().unwrap_or_default(),p.callback_path()),
        "enabled":true,"protocol":p.protocol,"enableRegistration":p.enable_registration,"hasSecret":true,"managed":true})));
    json!({"providers":rows,"revision":revision(cfg),"site":site})
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>, Error> {
    owner(&user)?;
    Ok(Json(snapshot(&state.config().await?)))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Change {
    Save {
        id: String,
        #[serde(flatten)]
        values: Input,
        #[serde(default)]
        create: bool,
    },
    Remove {
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    name: String,
    protocol: Protocol,
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    enabled: bool,
    enable_registration: bool,
}

#[derive(Deserialize)]
struct Update {
    revision: String,
    #[serde(flatten)]
    change: Change,
}

fn apply(cfg: &mut Value, change: Change) -> Result<(), Error> {
    let id = match &change {
        Change::Save { id, .. } | Change::Remove { id } => id,
    };
    if id.is_empty() || id.len() > 64 || !id.bytes().all(url_char) {
        return Err(Error::bad(
            "Use a provider ID with 1 to 64 letters, numbers, hyphens or underscores",
        ));
    }
    if providers(&json!({}))
        .iter()
        .any(|provider| &provider.id == id)
    {
        return Err(Error::forbidden());
    }
    let mut rows = saved_rows(cfg);
    let existing = rows.iter().position(|row| row["id"] == *id);
    match change {
        Change::Remove { .. } => {
            let index = existing
                .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Login provider not found".into()))?;
            rows.remove(index);
        }
        Change::Save { id, values, create } => {
            if create == existing.is_some() {
                return Err(Error(
                    StatusCode::CONFLICT,
                    "Login provider ID already in use or changed".into(),
                ));
            }
            if rows.len() >= 16 && create {
                return Err(Error::bad("At most 16 login providers can be configured"));
            }
            let mut row = existing
                .map(|i| rows[i].clone())
                .unwrap_or_else(|| json!({}));
            if !create && ((row["protocol"] == "github") != (values.protocol == Protocol::Github)) {
                return Err(Error::bad("A login provider's protocol cannot be changed"));
            }
            let name = values.name.trim();
            let client = values.client_id.trim();
            if name.is_empty()
                || name.len() > 128
                || client.len() > 512
                || values
                    .client_secret
                    .as_ref()
                    .is_some_and(|secret| secret.len() > 4096)
            {
                return Err(Error::bad("Invalid login provider details"));
            }
            row["id"] = id.into();
            row["name"] = name.into();
            row["protocol"] = json!(values.protocol);
            row["issuer"] = match values.protocol {
                Protocol::Github => github::ISSUER,
                Protocol::Oidc => values.issuer.trim(),
            }
            .into();
            row["clientId"] = client.into();
            row["enabled"] = values.enabled.into();
            row["enableRegistration"] = values.enable_registration.into();
            if let Some(secret) = values.client_secret {
                row["clientSecret"] = secret.into();
            }
            if Provider::details(&row, false).is_none() {
                return Err(Error::bad(
                    "Invalid login provider. Check the HTTPS issuer and client credentials",
                ));
            }
            if let Some(i) = existing {
                rows[i] = row;
            } else {
                rows.push(row);
            }
        }
    }
    cfg["OIDCProviders"] = rows.into();
    Ok(())
}

async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(input): Json<Update>,
) -> Result<Json<Value>, Error> {
    owner(&user)?;
    account::profile::check_account(&headers, &user)?;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let current = storage::locked_config(&tx).await?;
    if input.revision != revision(&current) {
        return Err(Error(
            StatusCode::PRECONDITION_FAILED,
            "Login providers changed".into(),
        ));
    }
    let mut cfg = current.clone();
    apply(&mut cfg, input.change)?;
    preserve_owner_sign_in(&tx, &state.owner, &current, &cfg).await?;
    storage::save_config(&tx, &cfg).await?;
    tx.commit().await?;
    Ok(Json(snapshot(&cfg)))
}
