//! Deployment defaults and owner-managed settings shared by all adapters.
mod collections;
mod playback;
mod subscription;
use std::env;
pub(crate) use subscription::refresh_subscriptions;
pub(crate) use subscription::{
    decode as decode_subscription, read_payload as read_subscription_payload,
};

use anyhow::Context;
use axum::http::{HeaderMap, StatusCode, header};
use axum::{
    Extension, Json, Router,
    extract::State,
    routing::{get, post},
};
use sea_orm::TransactionTrait;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{AppState, Error, account::User, storage};

type Reply = Result<Json<Value>, Error>;

fn env_text(key: &str, fallback: &str) -> String {
    env::var(key).unwrap_or_else(|_| fallback.to_string())
}
fn defaults() -> Value {
    json!({"api_site":{},"lives":{},"custom_category":[],"cache_time":7200,
        "SiteConfig":{
            "SiteName":env_text("NEXT_PUBLIC_SITE_NAME","月白"),"Announcement":env_text("ANNOUNCEMENT",""),
            "SearchDownstreamMaxPage":env_text("NEXT_PUBLIC_SEARCH_MAX_PAGE","5").parse::<u16>().unwrap_or(5).clamp(1,50),
            "FluidSearch":env_text("NEXT_PUBLIC_FLUID_SEARCH","true")!="false",
            "EpisodeWatchedPercent":90,
            "DiscoveryDirectSearch":env_text("NEXT_PUBLIC_DISCOVERY_DIRECT_SEARCH","false")=="true",
            "DisableYellowFilter":env_text("NEXT_PUBLIC_DISABLE_YELLOW_FILTER","false")=="true",
            "DoubanProxyType":env_text("NEXT_PUBLIC_DOUBAN_PROXY_TYPE","direct"),"DoubanProxy":env_text("NEXT_PUBLIC_DOUBAN_PROXY",""),
            "DoubanImageProxyType":env_text("NEXT_PUBLIC_DOUBAN_IMAGE_PROXY_TYPE","server"),"DoubanImageProxy":env_text("NEXT_PUBLIC_DOUBAN_IMAGE_PROXY",""),
            "BangumiApiType":env_text("NEXT_PUBLIC_BANGUMI_API_TYPE","cmliussss"),"BangumiApiProxy":env_text("NEXT_PUBLIC_BANGUMI_API_PROXY",""),
            "BangumiImageProxyType":env_text("NEXT_PUBLIC_BANGUMI_IMAGE_PROXY_TYPE","server"),"BangumiImageProxy":env_text("NEXT_PUBLIC_BANGUMI_IMAGE_PROXY",""),
            "TMDBApiKey":env_text("TMDB_API_KEY","")},
        "UserConfig":{"AllowRegister":true,"RequireInviteCode":false}})
}
impl AppState {
    pub(crate) async fn config(&self) -> Result<Value, Error> {
        Ok(storage::config(&self.db).await?.unwrap_or_else(defaults))
    }
}

fn http_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_cache_quality_is_validated() {
        for quality in ["lowest", "medium", "highest", "Highest"] {
            assert!(validate(&json!({"VideoCacheConfig": {"quality": quality}})).is_ok());
        }
        for quality in [Value::String("ultra".into()), Value::from(3), Value::Null] {
            assert!(
                validate(&json!({"VideoCacheConfig": {"quality": quality}})).is_err(),
                "quality {quality:?} must be rejected"
            );
        }
        assert!(validate(&json!({"VideoCacheConfig": []})).is_err());
        assert!(validate(&json!({"VideoCacheConfig": {}})).is_ok());
        assert!(validate(&json!({"VideoCacheConfig": {"playbackCache": false}})).is_ok());
        assert!(validate(&json!({"VideoCacheConfig": {"playbackCache": "yes"}})).is_err());
    }
}

pub(crate) fn validate(config: &Value) -> Result<(), Error> {
    if !config.is_object() {
        return Err(Error::bad("Configuration must be a JSON object"));
    }
    crate::account::validate_oidc_defaults(config)?;
    if let Some(percent) = config["SiteConfig"].get("EpisodeWatchedPercent")
        && !matches!(percent.as_u64(), Some(1..=100))
    {
        return Err(Error::bad(
            "EpisodeWatchedPercent must be an integer from 1 to 100",
        ));
    }
    for (group, field) in [
        ("api_site", "api"),
        ("pan_sites", "api"),
        ("lives", "url"),
        ("live_sources", "url"),
    ] {
        let Some(entries) = config.get(group) else {
            continue;
        };
        let map = entries
            .as_object()
            .ok_or_else(|| Error::bad(format!("{group} must be an object")))?;
        if map.len() > 1024 {
            return Err(Error::bad(format!("too many {group} entries")));
        }
        for (key, entry) in map {
            if key.trim().is_empty()
                || key.contains('+')
                || key.chars().count() > 128
                || !entry[field].as_str().is_some_and(http_url)
            {
                return Err(Error::bad(format!(
                    "{group}.{key} needs a source key and an HTTP(S) {field}"
                )));
            }
        }
    }
    for key in ["SiteConfig", "UserConfig"] {
        if config.get(key).is_some_and(|v| !v.is_object()) {
            return Err(Error::bad(format!("{key} must be an object")));
        }
    }
    crate::account::appearance::SiteViews::from_config(config)?;
    if let Some(sub) = config.get("ConfigSubscribtion") {
        if !sub.is_object() {
            return Err(Error::bad("ConfigSubscribtion must be an object"));
        }
        if subscription::configured_urls(sub)?.is_empty() && sub["AutoUpdate"] == true {
            return Err(Error::bad(
                "automatic updates require an HTTP(S) subscription URL",
            ));
        }
    }
    if config
        .get("cache_time")
        .is_some_and(|n| n.as_u64().is_none())
    {
        return Err(Error::bad("cache_time must be a non-negative integer"));
    }
    if let Some(cache) = config.get("VideoCacheConfig") {
        if !cache.is_object() {
            return Err(Error::bad("VideoCacheConfig must be an object"));
        }
        watched_delay(cache, "watchedEpisode")?;
        watched_delay(cache, "watchedMovie")?;
        if cache.get("quality").is_some_and(|value| {
            !value
                .as_str()
                .is_some_and(crate::player_tools::valid_cache_quality_name)
        }) {
            return Err(Error::bad(
                "VideoCacheConfig.quality must be lowest, medium or highest",
            ));
        }
        if cache
            .get("playbackCache")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err(Error::bad(
                "VideoCacheConfig.playbackCache must be a boolean",
            ));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum RetentionUnit {
    Hours,
    Days,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchedRetention {
    enabled: bool,
    amount: u32,
    unit: RetentionUnit,
}

pub(crate) fn watched_delay(cache: &Value, name: &str) -> Result<Option<u64>, Error> {
    let Some(value) = cache.get(name) else {
        return Ok(None);
    };
    let invalid = || {
        Error::bad("Expected a watched cache rule with enabled, amount and unit (hours or days)")
    };
    let rule: WatchedRetention = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let hours = u64::from(rule.amount)
        * match rule.unit {
            RetentionUnit::Hours => 1,
            RetentionUnit::Days => 24,
        };
    if !(1..=3650 * 24).contains(&hours) {
        return Err(invalid());
    }
    Ok(rule.enabled.then_some(hours * 3600))
}

pub(super) async fn initialize(state: &AppState) -> anyhow::Result<()> {
    if storage::config(&state.db).await?.is_some() {
        return Ok(());
    }
    let mut value = defaults();
    if let Some(file) = env::var_os("CONFIG_FILE") {
        let bytes = tokio::fs::read(file).await.context("read CONFIG_FILE")?;
        let imported: Value = serde_json::from_slice(&bytes).context("parse CONFIG_FILE")?;
        validate(&imported).map_err(|e| anyhow::anyhow!("invalid CONFIG_FILE: {}", e.1))?;
        crate::openlist::validate(&imported)
            .map_err(|e| anyhow::anyhow!("invalid CONFIG_FILE: {}", e.1))?;
        let target = value
            .as_object_mut()
            .context("build configuration defaults")?;
        if let Value::Object(fields) = imported {
            target.extend(fields);
        }
    }
    state
        .licenses
        .check_group_change(&Value::Null, &value)
        .map_err(|e| anyhow::anyhow!(e.1))?;
    storage::seed_config(&state.db, value).await?;
    Ok(())
}

fn category_rows(config: &Value) -> &[Value] {
    config["CustomCategories"]
        .as_array()
        .or_else(|| config["custom_category"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) async fn public(State(state): State<AppState>) -> Reply {
    let value = state.config().await?;
    let site = &value["SiteConfig"];
    let users = &value["UserConfig"];
    let require = users["RequireInviteCode"].as_bool().unwrap_or(false);
    let setup = crate::account::setup_pending(&state.db).await?;
    let cache_eligible = state.licenses.progressive_video_cache();
    let views = crate::account::appearance::SiteViews::from_config(&value).unwrap_or_default();
    Ok(Json(
        json!({"providerRoutes":crate::discovery::provider_defaults(&value),"SiteName":site["SiteName"].as_str().unwrap_or("月白"),"Announcement":site["Announcement"].as_str().unwrap_or_default(),
        "videoCache": {"playbackEligible":cache_eligible,"autoCache":cache_eligible && crate::player_tools::playback_cache(&value),"taskLimit":state.licenses.video_cache_task_limit()},
        "viewDefaults":views.public(),
        "EpisodeWatchedPercent":site["EpisodeWatchedPercent"].as_u64().unwrap_or(90),
        "StorageType":match state.db.get_database_backend() {sea_orm::DbBackend::Sqlite => "sqlite", sea_orm::DbBackend::Postgres => "postgres", _ => "unknown"},"Version":env!("CARGO_PKG_VERSION"),"SetupPending":setup,"AllowRegister":!setup && users["AllowRegister"].as_bool().unwrap_or(true),"RequireInviteCode":require,"requireInviteCode":require,
        "FluidSearch":site["FluidSearch"].as_bool().unwrap_or(true),"DiscoveryDirectSearch":site["DiscoveryDirectSearch"].as_bool().unwrap_or(false),"custom_category":category_rows(&value).iter().filter(|c| c["disabled"] != true).map(|c|json!({"name":c["name"].as_str().filter(|s| !s.is_empty()).or_else(|| c["query"].as_str()),"type":c["type"].as_str(),"query":c["query"].as_str()})).collect::<Vec<_>>() }),
    ))
}
fn owner(user: &User, state: &AppState) -> Result<(), Error> {
    if user.username == state.owner {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}

pub(super) fn routes() -> Router<AppState> {
    collections::routes()
        .merge(playback::routes())
        .route(
            "/api/admin/config_file",
            get(raw).put(save).post(legacy_save),
        )
        .route("/api/admin/config", get(full).post(save))
        .route("/api/admin/site", post(site))
        .route(
            "/api/admin/config_subscription/fetch",
            post(subscription::fetch),
        )
}
pub(crate) fn version(value: &Value) -> String {
    format!("\"{:x}\"", Sha256::digest(value.to_string().as_bytes()))
}
async fn raw(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<([(axum::http::HeaderName, String); 1], Json<Value>), Error> {
    owner(&user, &state)?;
    let value = state.config().await?;
    let tag = version(&value);
    let mut value = value;
    crate::integrations::mask_emby_keys(&mut value);
    crate::openlist::mask(&mut value);
    Ok(([(header::ETAG, tag)], Json(value)))
}
async fn full(State(state): State<AppState>, Extension(user): Extension<User>) -> Reply {
    owner(&user, &state)?;
    let mut value = state.config().await?;
    crate::integrations::mask_emby_keys(&mut value);
    crate::openlist::mask(&mut value);
    value["ConfigFile"] = Value::String(value.to_string());
    Ok(Json(json!({"Role":"owner","Config":value})))
}
async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(mut value): Json<Value>,
) -> Reply {
    owner(&user, &state)?;
    validate(&value)?;
    let tx = state.db.begin().await?;
    let current = storage::locked_config(&tx).await?;
    state.licenses.check_group_change(&current, &value)?;
    check_personal_subscription_change(&state, &current, &value)?;
    crate::account::preserve_owner_sign_in(&tx, &state.owner, &current, &value).await?;
    if let Some(tag) = headers.get(header::IF_MATCH)
        && tag.as_bytes() != b"*"
        && tag.as_bytes() != version(&current).as_bytes()
    {
        return Err(Error(
            StatusCode::PRECONDITION_FAILED,
            "Configuration changed since it was opened".into(),
        ));
    }
    if value["tvbox"] != current["tvbox"] {
        crate::integrations::validate_tvbox(&tx, &value).await?;
    }
    if value["AIRecommendConfig"] != current["AIRecommendConfig"] {
        crate::discovery::validate_ai_settings(&value, &current)?;
    }
    crate::integrations::restore_emby_keys(&mut value, &current)?;
    crate::openlist::restore(&mut value, &current)?;
    storage::save_config(&tx, &value).await?;
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}
async fn site(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(site): Json<Value>,
) -> Reply {
    owner(&user, &state)?;
    let Value::Object(changes) = site else {
        return Err(Error::bad("expected site settings"));
    };
    edit(&state, |value| {
        // Older settings forms submit only the fields they know about.
        if let Some(saved) = value["SiteConfig"].as_object_mut() {
            saved.extend(changes);
        } else {
            value["SiteConfig"] = Value::Object(changes);
        }
        Ok(())
    })
    .await
}

async fn edit(state: &AppState, apply: impl FnOnce(&mut Value) -> Result<(), Error>) -> Reply {
    let tx = state.db.begin().await?;
    let current = storage::locked_config(&tx).await?;
    let mut value = current.clone();
    apply(&mut value)?;
    validate(&value)?;
    state.licenses.check_group_change(&current, &value)?;
    check_personal_subscription_change(state, &current, &value)?;
    crate::account::preserve_owner_sign_in(&tx, &state.owner, &current, &value).await?;
    storage::save_config(&tx, &value).await?;
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}

fn check_personal_subscription_change(
    state: &AppState,
    current: &Value,
    next: &Value,
) -> Result<(), Error> {
    let path = "/SiteConfig/AllowPersonalSubscriptions";
    if next.pointer(path) == Some(&Value::Bool(true))
        && next.pointer(path) != current.pointer(path)
        && !state.licenses.personal_subscriptions()
    {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "LICENSE_ULTIMATE_REQUIRED".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileUpdate {
    config_file: String,
    subscription_url: Option<String>,
    auto_update: Option<bool>,
    last_check_time: Option<String>,
}
async fn legacy_save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(input): Json<FileUpdate>,
) -> Reply {
    owner(&user, &state)?;
    let mut imported: Value = serde_json::from_str(&input.config_file)
        .map_err(|_| Error::bad("invalid configFile JSON"))?;
    validate(&imported)?;
    edit(&state, |value| {
        crate::integrations::restore_emby_keys(&mut imported, value)?;
        crate::openlist::restore(&mut imported, value)?;
        for key in [
            "api_site",
            "pan_sites",
            "custom_category",
            "CustomCategories",
            "lives",
            "cache_time",
        ] {
            value.as_object_mut().map(|o| o.remove(key));
        }
        for (key, field) in imported.as_object().into_iter().flatten() {
            value[key] = field.clone();
        }
        if let Some(url) = input.subscription_url {
            if let Some(sub) = value["ConfigSubscribtion"].as_object_mut() {
                sub.shift_remove("URLs");
            }
            value["ConfigSubscribtion"]["URL"] = url.into();
        }
        if let Some(stamp) = input.last_check_time {
            value["ConfigSubscribtion"]["LastCheck"] = stamp.into();
        }
        if let Some(auto) = input.auto_update {
            value["ConfigSubscribtion"]["AutoUpdate"] = auto.into();
        }
        Ok(())
    })
    .await
}
