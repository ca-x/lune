//! A subscription and its last successful import are committed as one viewer-owned entry.

use super::{AppState, Source, SourceAccess, relay};
use crate::{Error, account, plugins::ViewerCheck, storage};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc, time::Duration};
use url::Url;

pub(crate) const KIND: &str = "personal_cms_subscription";
const SETTING: &str = "AllowPersonalSubscriptions";
const MAX_SUBSCRIPTIONS: usize = 8;
const MAX_SOURCES: usize = 128;
const MAX_URL_BYTES: usize = 4096;
const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
const LICENSE_REQUIRED: &str = "LICENSE_ULTIMATE_REQUIRED";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Availability {
    Enabled,
    LicenseRequired,
    SiteDisabled,
    SourceRestricted,
}

impl Availability {
    fn resolve(state: &AppState, config: &Value, access: &SourceAccess<'_>) -> Self {
        if !state.licenses.personal_subscriptions() {
            Self::LicenseRequired
        } else if config["SiteConfig"][SETTING] != true {
            Self::SiteDisabled
        } else if !access.permits_personal() {
            Self::SourceRestricted
        } else {
            Self::Enabled
        }
    }

    fn require_enabled(self) -> Result<(), Error> {
        match self {
            Self::Enabled => Ok(()),
            Self::LicenseRequired => Err(Error(StatusCode::FORBIDDEN, LICENSE_REQUIRED.into())),
            Self::SiteDisabled | Self::SourceRestricted => Err(Error::forbidden()),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Subscription {
    name: String,
    url: String,
    revision: String,
    created_at: chrono::DateTime<chrono::Utc>,
    refreshed_at: chrono::DateTime<chrono::Utc>,
    sources: Vec<ImportedSource>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ImportedSource {
    key: String,
    name: String,
    api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    is_adult: bool,
    disabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    id: String,
    name: String,
    host: String,
    source_count: usize,
    refreshed_at: chrono::DateTime<chrono::Utc>,
}

impl Subscription {
    fn summary(&self, id: String) -> Summary {
        Summary {
            id,
            name: self.name.clone(),
            host: Url::parse(&self.url)
                .map_or_else(|_| String::new(), |u| u.authority().to_owned()),
            source_count: self.sources.len(),
            refreshed_at: self.refreshed_at,
        }
    }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/account/subscriptions", get(list).post(add))
        .route("/api/account/subscriptions/{id}/refresh", post(refresh))
        .route("/api/account/subscriptions/{id}", delete(remove))
        .route(
            "/api/admin/personal-subscriptions",
            get(settings).patch(update_settings),
        )
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn random_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 160 && !label.chars().any(char::is_control)
}

fn address(raw: &str) -> Option<Url> {
    if raw.len() > MAX_URL_BYTES {
        return None;
    }
    let mut address = Url::parse(raw.trim()).ok().filter(relay::public_http)?;
    address.set_fragment(None);
    Some(address)
}

fn valid_source_key(key: &str) -> bool {
    !key.trim().is_empty() && !key.contains('+') && key.chars().count() <= 128
}

/// Only the supported public CMS fields enter the personal snapshot.
fn import(feed: &Value) -> Result<Vec<ImportedSource>, Error> {
    let rows = feed["api_site"].as_object().into_iter().flatten();
    let mut seen = HashSet::new();
    let sources = rows
        .filter_map(|(key, row)| {
            let api = address(row["api"].as_str()?)?.to_string();
            let name = row["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| valid_label(s))
                .unwrap_or(key);
            if !valid_source_key(key) || !valid_label(name) || !seen.insert(api.clone()) {
                return None;
            }
            Some(ImportedSource {
                key: key.clone(),
                name: name.to_owned(),
                api,
                detail: row["detail"].as_str().and_then(address).map(Into::into),
                is_adult: row["is_adult"] == true
                    || name.contains('🔞')
                    || super::adult_category(name),
                disabled: row["disabled"] == true,
            })
        })
        .collect::<Vec<_>>();
    if sources.is_empty() {
        return Err(Error::bad(
            "No public CMS sources found in this subscription",
        ));
    }
    if sources.len() > MAX_SOURCES {
        return Err(Error::bad(
            "This subscription contains too many CMS sources",
        ));
    }
    Ok(sources)
}

fn decode_record(id: &str, raw: Value) -> Option<Subscription> {
    if !valid_id(id) {
        return None;
    }
    serde_json::from_value(raw).ok()
}

pub(crate) fn valid_backup_entry(id: &str, raw: &Value) -> bool {
    let Some(row) = decode_record(id, raw.clone()) else {
        return false;
    };
    let mut seen = HashSet::new();
    let mut apis = HashSet::new();
    valid_label(&row.name)
        && valid_id(&row.revision)
        && row.refreshed_at >= row.created_at
        && address(&row.url).is_some_and(|u| u.as_str() == row.url)
        && (1..=MAX_SOURCES).contains(&row.sources.len())
        && raw.to_string().len() <= MAX_SNAPSHOT_BYTES
        && row.sources.iter().all(|source| {
            valid_source_key(&source.key)
                && seen.insert(&source.key)
                && valid_label(&source.name)
                && address(&source.api).is_some_and(|u| u.as_str() == source.api)
                && apis.insert(&source.api)
                && source
                    .detail
                    .as_ref()
                    .is_none_or(|raw| address(raw).is_some_and(|u| u.as_str() == raw))
        })
}

async fn records(
    db: &impl ConnectionTrait,
    username: &str,
) -> Result<Vec<(String, Subscription)>, Error> {
    let mut subscriptions = storage::items(db, username, KIND)
        .await?
        .into_iter()
        .filter_map(|(id, row)| decode_record(&id, row).map(|record| (id, record)))
        .collect::<Vec<_>>();
    subscriptions
        .sort_by(|(ka, a), (kb, b)| a.created_at.cmp(&b.created_at).then_with(|| ka.cmp(kb)));
    Ok(subscriptions)
}

fn source_key(username: &str, subscription: &str, key: &str) -> String {
    let mut hash = Sha256::new();
    for part in [username, subscription, key] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    format!("personal-cms-{:x}", hash.finalize())
}

pub(super) async fn sources(
    state: &AppState,
    config: &Value,
    username: &str,
    access: &SourceAccess<'_>,
) -> Result<Vec<Source>, Error> {
    if Availability::resolve(state, config, access) != Availability::Enabled {
        return Ok(vec![]);
    }
    // Keep the site's identity and access rules even if a site key collides with a private source.
    let mut seen: HashSet<_> = Source::load(config, &["SourceConfig", "api_site"], "api")
        .into_iter()
        .map(|source| source.key)
        .collect();
    let mut sources = Vec::new();
    for (id, subscription) in records(&state.db, username).await? {
        let revision: Arc<str> = subscription.revision.into();
        for row in subscription.sources {
            let key = source_key(username, &id, &row.key);
            let adult = row.is_adult || row.name.contains('🔞') || super::adult_category(&row.name);
            if row.disabled || !access.permits(&key, adult) || !seen.insert(key.clone()) {
                continue;
            }
            sources.push(Source {
                key,
                name: row.name,
                address: row.api,
                detail: row.detail.unwrap_or_default(),
                adult,
                weight: 50,
                personal_revision: Some(revision.clone()),
                ..Default::default()
            });
        }
    }
    Ok(sources)
}

pub(crate) fn catalog_version(config: &Value, personal: &[Source]) -> String {
    let base = crate::config::version(config);
    if personal.is_empty() {
        return base;
    }
    let mut digest = Sha256::new();
    digest.update(base.as_bytes());
    for source in personal {
        digest.update(source.key.as_bytes());
        if let Some(revision) = &source.personal_revision {
            digest.update(revision.as_bytes());
        }
    }
    format!("\"{:x}\"", digest.finalize())
}

pub(crate) async fn plugin_sources(
    state: &AppState,
    config: &Value,
    user: &account::User,
) -> Result<Vec<Source>, Error> {
    if user.role == "child" {
        return Ok(vec![]);
    }
    let mut rows = sources(
        state,
        config,
        &user.username,
        &SourceAccess::new(config, &user.username),
    )
    .await?;
    rows.extend(super::content::sources(state, &user.username).await?);
    Ok(rows)
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Query(scope): Query<ViewerCheck>,
) -> Result<Json<Value>, Error> {
    authorize(&user, &scope)?;
    let config = state.config().await?;
    let availability = availability(&state, &config, &user);
    let subscriptions = records(&state.db, &user.username)
        .await?
        .into_iter()
        .map(|(id, row)| row.summary(id))
        .collect::<Vec<_>>();
    Ok(Json(
        json!({"availability":availability,"subscriptions":subscriptions,"limit":MAX_SUBSCRIPTIONS}),
    ))
}

fn authorize(user: &account::User, scope: &ViewerCheck) -> Result<(), Error> {
    scope.verify(user)?;
    if user.role == "child" {
        return Err(Error::forbidden());
    }
    Ok(())
}

fn availability(state: &AppState, config: &Value, user: &account::User) -> Availability {
    Availability::resolve(state, config, &SourceAccess::new(config, &user.username))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    url: String,
    name: Option<String>,
}

async fn add(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Query(scope): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(body): Json<Add>,
) -> Result<(StatusCode, Json<Summary>), Error> {
    authorize(&user, &scope)?;
    availability(&state, &state.config().await?, &user).require_enabled()?;
    let url = address(&body.url)
        .ok_or_else(|| Error::bad("Enter a public HTTP or HTTPS subscription URL"))?;
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| url.authority());
    if !valid_label(name) {
        return Err(Error::bad("Enter a valid subscription name"));
    }
    can_add(&state.db, &user.username, url.as_str()).await?;
    let sources = download(&state, url.clone()).await?;
    let tx = writer(&state, &user, &headers).await?;
    let config = storage::locked_config(&tx).await?;
    availability(&state, &config, &user).require_enabled()?;
    can_add(&tx, &user.username, url.as_str()).await?;
    let id = random_id();
    let now = chrono::Utc::now();
    let row = Subscription {
        name: name.to_owned(),
        url: url.into(),
        revision: random_id(),
        created_at: now,
        refreshed_at: now,
        sources,
    };
    save(&tx, &user.username, &id, &row).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(row.summary(id))))
}

async fn can_add(db: &impl ConnectionTrait, username: &str, url: &str) -> Result<(), Error> {
    let rows = records(db, username).await?;
    if rows.iter().any(|(_, row)| row.url == url) {
        return Err(Error(
            StatusCode::CONFLICT,
            "This subscription has already been added".into(),
        ));
    }
    if rows.len() >= MAX_SUBSCRIPTIONS {
        return Err(Error::bad("Personal subscription limit reached"));
    }
    Ok(())
}

async fn download(state: &AppState, url: Url) -> Result<Vec<ImportedSource>, Error> {
    let _slot = state.catalog.slots.try_acquire().map_err(|_| {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Playback sources are busy".into(),
        )
    })?;
    tokio::time::timeout(Duration::from_secs(15), async {
        let (_, response) = state.catalog.relay.document(None, "", url).await?;
        let response = response.error_for_status().map_err(|_| {
            Error(
                StatusCode::BAD_GATEWAY,
                "Subscription request failed".into(),
            )
        })?;
        let bytes = crate::config::read_subscription_payload(response).await?;
        tokio::task::spawn_blocking(move || import(&crate::config::decode_subscription(&bytes)?))
            .await
            .map_err(Error::internal)?
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::REQUEST_TIMEOUT,
            "Subscription request timed out".into(),
        )
    })?
}

fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "Subscription not found".into())
}

async fn read_record(
    db: &impl ConnectionTrait,
    username: &str,
    id: &str,
) -> Result<Subscription, Error> {
    if !valid_id(id) {
        return Err(missing());
    }
    storage::item(db, username, KIND, id)
        .await?
        .and_then(|raw| decode_record(id, raw))
        .ok_or_else(missing)
}

async fn refresh(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Path(id): Path<String>,
    Query(scope): Query<ViewerCheck>,
    headers: HeaderMap,
) -> Result<Json<Summary>, Error> {
    authorize(&user, &scope)?;
    availability(&state, &state.config().await?, &user).require_enabled()?;
    let previous = read_record(&state.db, &user.username, &id).await?;
    let url = address(&previous.url).ok_or_else(missing)?;
    let imported = download(&state, url).await?;
    let tx = writer(&state, &user, &headers).await?;
    let config = storage::locked_config(&tx).await?;
    availability(&state, &config, &user).require_enabled()?;
    let mut row = read_record(&tx, &user.username, &id).await?;
    if row.revision != previous.revision {
        return Err(Error(
            StatusCode::CONFLICT,
            "Subscription was already refreshed".into(),
        ));
    }
    row.revision = random_id();
    row.refreshed_at = chrono::Utc::now().max(row.refreshed_at);
    row.sources = imported;
    save(&tx, &user.username, &id, &row).await?;
    tx.commit().await?;
    Ok(Json(row.summary(id)))
}

async fn save(
    tx: &DatabaseTransaction,
    username: &str,
    id: &str,
    row: &Subscription,
) -> Result<(), Error> {
    let value = serde_json::to_value(row).map_err(Error::internal)?;
    if value.to_string().len() > MAX_SNAPSHOT_BYTES {
        return Err(Error::bad("Subscription data is too large"));
    }
    storage::put(tx, username, KIND, id, value).await?;
    Ok(())
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Path(id): Path<String>,
    Query(scope): Query<ViewerCheck>,
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    authorize(&user, &scope)?;
    let tx = writer(&state, &user, &headers).await?;
    read_record(&tx, &user.username, &id).await?;
    storage::remove(&tx, &user.username, KIND, Some(&id)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn writer(
    state: &AppState,
    user: &account::User,
    headers: &HeaderMap,
) -> Result<DatabaseTransaction, Error> {
    let tx = state.db.begin().await?;
    if tx.get_database_backend() == DbBackend::Sqlite {
        // Reserve the writer before reading across separately running processes.
        tx.execute_unprepared("UPDATE settings SET key=key WHERE 0")
            .await?;
    }
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, headers).await?;
    Ok(tx)
}

#[derive(Serialize)]
struct Settings {
    eligible: bool,
    enabled: bool,
}

fn owner(state: &AppState, user: &account::User, scope: &ViewerCheck) -> Result<(), Error> {
    authorize(user, scope)?;
    if user.role != "owner" || user.username != state.owner {
        return Err(Error::forbidden());
    }
    Ok(())
}

async fn settings(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Query(scope): Query<ViewerCheck>,
) -> Result<Json<Settings>, Error> {
    owner(&state, &user, &scope)?;
    let config = state.config().await?;
    Ok(Json(Settings {
        eligible: state.licenses.personal_subscriptions(),
        enabled: config["SiteConfig"][SETTING] == true,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    enabled: bool,
    expected: bool,
}

async fn update_settings(
    State(state): State<AppState>,
    Extension(user): Extension<account::User>,
    Query(scope): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Result<Json<Settings>, Error> {
    owner(&state, &user, &scope)?;
    let tx = writer(&state, &user, &headers).await?;
    let mut config = storage::locked_config(&tx).await?;
    let eligible = state.licenses.personal_subscriptions();
    if change.enabled && !eligible {
        return Err(Error(StatusCode::FORBIDDEN, LICENSE_REQUIRED.into()));
    }
    let current = config["SiteConfig"][SETTING] == true;
    if change.enabled != current {
        if change.expected != current {
            return Err(Error(
                StatusCode::CONFLICT,
                "Personal subscription settings changed".into(),
            ));
        }
        config["SiteConfig"][SETTING] = change.enabled.into();
        storage::save_config(&tx, &config).await?;
    }
    tx.commit().await?;
    Ok(Json(Settings {
        eligible,
        enabled: change.enabled,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn imported_sources_require_the_current_license_site_and_member_scope() {
        let cfg = json!({"SiteConfig":{"AllowPersonalSubscriptions":true}});
        let mut app = AppState {
            db: storage::connect("sqlite::memory:").await.unwrap(),
            owner: "owner".into(),
            http: Default::default(),
            catalog: Default::default(),
            rooms: Default::default(),
            plugins: crate::plugins::Runtime::start().await.unwrap(),
            licenses: account::licensing::Licenses::test_ultimate(),
        };
        let member = "reader";
        account::create_fixture(&app.db, member, "fixture".into())
            .await
            .unwrap();
        let now = chrono::Utc::now();
        let imported = import(&json!({"api_site":{
            "films":{"api":"https://catalog.example.test/api","name":"Films"},
            "local":{"api":"http://127.0.0.1/videos","name":"Local"}
        }}))
        .unwrap();
        assert_eq!(imported.len(), 1);
        let mut row = Subscription {
            name: "Fixture feed".into(),
            url: "https://catalog.example.test/feed.json".into(),
            revision: random_id(),
            created_at: now,
            refreshed_at: now,
            sources: imported,
        };
        let id = random_id();
        let tx = app.db.begin().await.unwrap();
        save(&tx, member, &id, &row).await.unwrap();
        tx.commit().await.unwrap();
        let access = SourceAccess::new(&cfg, member);
        let initial = sources(&app, &cfg, member, &access).await.unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].name, "Films");
        let key = initial[0].key.clone();
        let tag = catalog_version(&cfg, &initial);
        assert!(
            sources(&app, &cfg, "other", &access)
                .await
                .unwrap()
                .is_empty()
        );

        row.revision = random_id();
        let tx = app.db.begin().await.unwrap();
        save(&tx, member, &id, &row).await.unwrap();
        tx.commit().await.unwrap();
        let refreshed = sources(&app, &cfg, member, &access).await.unwrap();
        assert_eq!(refreshed[0].key, key);
        assert_ne!(catalog_version(&cfg, &refreshed), tag);
        assert!(valid_backup_entry(
            &id,
            &serde_json::to_value(&row).unwrap()
        ));

        let restricted = SourceAccess {
            enabled: Some(vec![]),
            ..access
        };
        assert!(
            sources(&app, &cfg, member, &restricted)
                .await
                .unwrap()
                .is_empty()
        );
        let disabled = json!({"SiteConfig":{"AllowPersonalSubscriptions":false}});
        let access = SourceAccess::new(&cfg, member);
        assert!(
            sources(&app, &disabled, member, &access)
                .await
                .unwrap()
                .is_empty()
        );
        app.licenses = Default::default();
        assert!(
            sources(&app, &cfg, member, &access)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_record(&app.db, member, &id).await.unwrap().revision,
            row.revision
        );
    }
}
