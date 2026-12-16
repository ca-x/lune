//! The installed, signed file is authoritative. Requests use its verified claims in memory.
mod domain;
mod online;
#[cfg(test)]
mod tests;

use super::{User, login_name};
use crate::{AppState, Error, request_origin::SiteOrigin, storage, storage::entities::viewer};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::Next,
    response::Response,
    routing::get,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
pub(crate) use domain::RequestSite;
use email_address::{EmailAddress, Options};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, RwLock},
};
use tokio::io::AsyncReadExt;
use url::Host;
use vouchkit_core::{Class, LicensePayload, Verifier, decode_token};

const PRODUCT: &str = "lune";
const FILE: &str = "lune-license.vk";
const LIMIT: usize = 4096;
const REMINDER_SETTING: &str = "license_reminder_days";
const MAX_REMINDER_DAYS: u16 = 365;
const DOMAIN_MISMATCH: &str = "LICENSE_DOMAIN_MISMATCH";
const LIMIT_REACHED: &str = "LICENSE_USER_LIMIT";
const CHILD_LIMIT_REACHED: &str = "LICENSE_CHILD_LIMIT";
const CHILD: &str = super::parental::CHILD_VIEWER;
static AUTHOR: LazyLock<Verifier> = LazyLock::new(|| {
    let (id, key) = include_str!("licensing/lune.pub")
        .trim()
        .split_once(':')
        .expect("LUNE author key");
    let id = id.parse().expect("LUNE author key ID");
    let public = STANDARD_NO_PAD.decode(key).expect("LUNE author public key");
    Verifier::new(
        &[(
            id,
            public.try_into().expect("32-byte LUNE author public key"),
        )],
        None,
    )
});

/// Verifies a detached raw Ed25519 signature made with the Lune author key,
/// the same key that signs licenses. It authenticates plugin repository certificates.
pub(crate) fn verify_detached(message: &[u8], signature: &[u8]) -> bool {
    use base64::Engine;
    let Ok(key) = STANDARD_NO_PAD.decode(
        include_str!("licensing/lune.pub")
            .trim()
            .split_once(':')
            .map_or("", |(_, key)| key),
    ) else {
        return false;
    };
    let Ok(key) = <[u8; 32]>::try_from(key) else {
        return false;
    };
    ed25519_dalek::VerifyingKey::from_bytes(&key)
        .ok()
        .zip(<[u8; 64]>::try_from(signature).ok())
        .is_some_and(|(key, signature)| {
            key.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&signature))
                .is_ok()
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Edition {
    Selfhost,
    Professional,
    Ultimate,
}

impl Edition {
    fn limit(self) -> Option<u64> {
        match self {
            Self::Selfhost => Some(20),
            Self::Professional => Some(200),
            Self::Ultimate => None,
        }
    }

    fn child_limit(self) -> Option<u64> {
        match self {
            Self::Selfhost => Some(1),
            Self::Professional => Some(5),
            Self::Ultimate => None,
        }
    }

    fn group_limit(self) -> Option<usize> {
        match self {
            Self::Selfhost => Some(3),
            Self::Professional => Some(6),
            Self::Ultimate => None,
        }
    }
}

#[derive(Clone)]
enum DomainBinding {
    Exact(String),
    Any,
}

impl DomainBinding {
    fn parse(value: &str) -> Option<Self> {
        if value == "*" {
            return Some(Self::Any);
        }
        match domain::parse_host(value)? {
            Host::Domain(host) => Some(Self::Exact(host)),
            _ => None,
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Exact(host) => host,
            Self::Any => "*",
        }
    }
}

#[derive(Clone)]
struct Grant {
    id: [u8; 16],
    edition: Edition,
    domain: Option<DomainBinding>,
    email: String,
    starts_at: u64,
    lease_until: Option<u64>,
    expires_at: Option<u64>,
    max_version: Option<(u16, u16, u16)>,
}

impl Grant {
    fn effective(&self, now: u64) -> Edition {
        if self.usable(now) {
            self.edition
        } else {
            Edition::Selfhost
        }
    }

    fn expired(&self, now: u64) -> bool {
        self.expires_at.is_some_and(|expiry| now >= expiry)
            || self.lease_until.is_some_and(|until| now >= until)
    }

    fn usable(&self, now: u64) -> bool {
        now >= self.starts_at
            && !self.expired(now)
            && self.max_version.is_none_or(|max| app_version() <= max)
    }

    fn domain_label(&self) -> Option<String> {
        self.domain.as_ref().map(|binding| binding.as_str().into())
    }
}

#[derive(Clone, Default)]
enum Installed {
    #[default]
    Included,
    Invalid,
    Signed(Grant),
}

impl Installed {
    fn grant(&self) -> Option<&Grant> {
        if let Self::Signed(grant) = self {
            Some(grant)
        } else {
            None
        }
    }

    fn effective(&self, now: u64) -> Edition {
        self.grant()
            .map_or(Edition::Selfhost, |grant| grant.effective(now))
    }

    fn blocked(&self, site: &RequestSite, configured: &domain::HostState) -> bool {
        match self.grant().and_then(|grant| grant.domain.as_ref()) {
            Some(DomainBinding::Exact(host)) => !site.permitted(configured, host),
            _ => false,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Licenses(Arc<Store>);

#[derive(Default)]
struct Store {
    path: Option<PathBuf>,
    configured: domain::HostState,
    current: RwLock<Installed>,
}

impl Licenses {
    #[cfg(test)]
    pub(crate) fn test_ultimate() -> Self {
        Self::test_edition(Edition::Ultimate)
    }

    #[cfg(test)]
    pub(crate) fn test_professional() -> Self {
        Self::test_edition(Edition::Professional)
    }

    #[cfg(test)]
    fn test_edition(edition: Edition) -> Self {
        Self(Arc::new(Store {
            configured: domain::HostState::from_url(Some("http://localhost")),
            current: RwLock::new(Installed::Signed(Grant {
                id: [1; 16],
                edition,
                domain: Some(DomainBinding::Any),
                email: "fixture@example.test".into(),
                starts_at: 0,
                lease_until: None,
                expires_at: Some(u64::MAX),
                max_version: None,
            })),
            ..Default::default()
        }))
    }

    pub(crate) async fn load(data_dir: &Path, configured_site: Option<&str>) -> Self {
        let path = data_dir.join(FILE);
        let current = match read_file(&path).await {
            Ok(None) => Installed::Included,
            Ok(Some(bytes)) => installed_grant(&bytes, &path).map_or_else(
                |_| {
                    tracing::warn!("installed LUNE license is invalid");
                    Installed::Invalid
                },
                Installed::Signed,
            ),
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "could not read the installed LUNE license");
                Installed::Invalid
            }
        };
        Self(Arc::new(Store {
            path: Some(path),
            configured: domain::HostState::from_url(
                configured_site.filter(|site| !site.is_empty()),
            ),
            current: RwLock::new(current),
        }))
    }

    fn current(&self) -> Installed {
        self.0.current.read().expect("license state lock").clone()
    }

    pub(crate) fn allows_site(&self, site: &RequestSite) -> bool {
        !self
            .0
            .current
            .read()
            .expect("license state lock")
            .blocked(site, &self.0.configured)
    }

    pub(crate) fn personal_subscriptions(&self) -> bool {
        self.current().effective(unix_time()) == Edition::Ultimate
    }

    pub(crate) fn progressive_video_cache(&self) -> bool {
        self.current().effective(unix_time()) != Edition::Selfhost
    }

    pub(crate) fn professional_plugins(&self) -> bool {
        matches!(
            self.current().effective(unix_time()),
            Edition::Professional | Edition::Ultimate
        )
    }

    pub(crate) fn video_cache_task_limit(&self) -> Option<usize> {
        match self.current().effective(unix_time()) {
            Edition::Selfhost => Some(2),
            Edition::Professional => Some(8),
            Edition::Ultimate => None,
        }
    }

    pub(super) fn group_limit(&self) -> Option<usize> {
        self.current().effective(unix_time()).group_limit()
    }

    /// Call while holding the authoritative configuration lock for group writes.
    pub(crate) fn check_group_change(
        &self,
        current: &serde_json::Value,
        next: &serde_json::Value,
    ) -> Result<(), Error> {
        let group_path = "/UserConfig/Tags";
        let before = current
            .pointer(group_path)
            .and_then(serde_json::Value::as_array);
        let Some(after) = next
            .pointer(group_path)
            .and_then(serde_json::Value::as_array)
        else {
            return Ok(());
        };
        if let Some(cap) = self.group_limit()
            && after.len() > cap
            && (after.len() > before.map_or(0, Vec::len)
                || after.iter().any(|group| {
                    !before
                        .is_some_and(|groups| groups.iter().any(|old| old["name"] == group["name"]))
                }))
        {
            return Err(Error(StatusCode::CONFLICT, "LICENSE_GROUP_LIMIT".into()));
        }
        Ok(())
    }

    pub(crate) fn origin_policy<'a>(&self, site: Option<&'a str>) -> SiteOrigin<'a> {
        let current = self.0.current.read().expect("license state lock");
        if current.grant().is_some_and(|grant| grant.domain.is_some()) {
            SiteOrigin::WithAliases(site)
        } else {
            SiteOrigin::Configured(site)
        }
    }

    pub(super) async fn reserve_account(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        owner: &str,
        site: &RequestSite,
    ) -> Result<(), Error> {
        self.reserve(tx, owner, site).await.map(|_| ())
    }

    pub(super) async fn reserve_child(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        owner: &str,
        site: &RequestSite,
    ) -> Result<(), Error> {
        let edition = self.reserve(tx, owner, site).await?;
        if let Some(cap) = edition.child_limit()
            && child_count(tx).await? >= cap
        {
            return Err(child_quota_error());
        }
        Ok(())
    }

    async fn reserve(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        owner: &str,
        site: &RequestSite,
    ) -> Result<Edition, Error> {
        login_name::lock_namespace(tx).await?;
        let current = self.current();
        if current.blocked(site, &self.0.configured) {
            return Err(domain_mismatch());
        }
        let edition = current.effective(unix_time());
        if let Some(cap) = edition.limit()
            && account_count(tx, owner).await? >= cap
        {
            return Err(quota_error());
        }
        Ok(edition)
    }

    pub(super) async fn check_restore(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        owner: &str,
        imported: &[viewer::Model],
        imported_owner: &str,
    ) -> Result<(), Error> {
        let edition = self.current().effective(unix_time());
        let adding = || {
            imported
                .iter()
                .filter(|user| user.username != imported_owner)
        };
        let account_overflow = edition
            .limit()
            .is_some_and(|cap| adding().count() as u64 > cap);
        let child_overflow = edition
            .child_limit()
            .is_some_and(|cap| adding().filter(|user| user.hash == CHILD).count() as u64 > cap);
        if !account_overflow && !child_overflow {
            return Ok(());
        }
        let existing: HashMap<_, _> = viewer::Entity::find()
            .select_only()
            .column(viewer::Column::Username)
            .column(viewer::Column::Hash)
            .filter(viewer::Column::Username.ne(owner))
            .into_tuple::<(String, String)>()
            .all(tx)
            .await?
            .into_iter()
            .map(|(key, hash)| (key, hash == CHILD))
            .collect();
        if account_overflow && adding().any(|user| !existing.contains_key(&user.username)) {
            return Err(quota_error());
        }
        if child_overflow
            && adding()
                .any(|user| user.hash == CHILD && existing.get(&user.username) != Some(&true))
        {
            return Err(child_quota_error());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<'a> {
    format: u8,
    domain: Option<String>,
    license: &'a str,
}

fn product_for(domain: Option<&DomainBinding>) -> String {
    if let Some(domain) = domain {
        let hash = Sha256::digest(domain.as_str());
        format!("{PRODUCT}.{}", URL_SAFE_NO_PAD.encode(&hash[..20]))
    } else {
        PRODUCT.into()
    }
}

fn verify(input: &[u8], author: &Verifier) -> Result<Grant, Error> {
    let invalid = || Error::bad("LICENSE_INVALID");
    if input.len() > LIMIT {
        return Err(invalid());
    }
    let text = std::str::from_utf8(input).map_err(|_| invalid())?.trim();
    let document;
    let (token, domain) = if text.starts_with('{') {
        document = serde_json::from_str::<Document<'_>>(text).map_err(|_| invalid())?;
        if document.format != 1 {
            return Err(invalid());
        }
        let domain = document
            .domain
            .as_deref()
            .map(|host| DomainBinding::parse(host).ok_or_else(invalid))
            .transpose()?;
        (document.license, domain)
    } else {
        (text, None)
    };
    let bytes = decode_token(token).map_err(|_| invalid())?;
    let signed = author.authenticate(&bytes).map_err(|_| invalid())?;
    let claim = signed.payload();
    let edition = match (claim.tier, claim.expires_at, domain.as_ref()) {
        (1, None, None) => Edition::Selfhost,
        (2, Some(_), Some(DomainBinding::Exact(_))) => Edition::Professional,
        (3, Some(_), Some(_)) => Edition::Ultimate,
        _ => return Err(invalid()),
    };
    if claim.class != Class::Standalone
        || claim.product != product_for(domain.as_ref())
        || !valid_claims(claim)
    {
        return Err(invalid());
    }
    Ok(Grant {
        id: claim.license_id,
        edition,
        domain,
        email: claim.subject.clone(),
        lease_until: None,
        starts_at: claim.issued_at.max(claim.not_before.unwrap_or_default()),
        expires_at: claim.expires_at,
        max_version: claim.max_app_version,
    })
}

fn valid_claims(claim: &LicensePayload) -> bool {
    claim.device_pub.is_none()
        && claim.grace_secs == 0
        && claim.subject.len() <= 64
        && !claim.subject.chars().any(char::is_control)
        && EmailAddress::parse_with_options(
            &claim.subject,
            Options::default()
                .without_display_text()
                .without_domain_literal(),
        )
        .is_ok()
}

fn app_version() -> (u16, u16, u16) {
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| part.parse().expect("numeric application version"));
    (major, minor, patch)
}

fn unix_time() -> u64 {
    chrono::Utc::now()
        .timestamp()
        .try_into()
        .unwrap_or_default()
}

async fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match tokio::fs::metadata(path).await {
        Ok(meta) if meta.is_file() && meta.len() <= LIMIT as u64 => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid license file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    Ok(Some(bytes))
}

fn license_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn persist(path: &Path, bytes: &[u8]) -> io::Result<Option<io::Error>> {
    let dir = license_dir(path);
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    let directory = std::fs::File::open(dir)?;
    temp.persist(path)?;
    #[cfg(unix)]
    return Ok(directory.sync_all().err());
    #[cfg(not(unix))]
    Ok(None)
}

fn remove_file(path: &Path) -> io::Result<Option<io::Error>> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            #[cfg(unix)]
            return Ok(std::fs::File::open(license_dir(path))
                .and_then(|directory| directory.sync_all())
                .err());
            #[cfg(not(unix))]
            Ok(None)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn domain_mismatch() -> Error {
    Error(StatusCode::FORBIDDEN, DOMAIN_MISMATCH.into())
}

fn quota_error() -> Error {
    Error(StatusCode::CONFLICT, LIMIT_REACHED.into())
}

fn child_quota_error() -> Error {
    Error(StatusCode::CONFLICT, CHILD_LIMIT_REACHED.into())
}

fn storage_error(error: impl std::fmt::Display) -> Error {
    tracing::error!(%error, "could not update LUNE license");
    Error(StatusCode::INTERNAL_SERVER_ERROR, "LICENSE_STORAGE".into())
}

async fn account_count(db: &impl ConnectionTrait, owner: &str) -> Result<u64, sea_orm::DbErr> {
    viewer::Entity::find()
        .filter(viewer::Column::Username.ne(owner))
        .count(db)
        .await
}

async fn child_count(db: &impl ConnectionTrait) -> Result<u64, sea_orm::DbErr> {
    viewer::Entity::find()
        .filter(viewer::Column::Hash.eq(CHILD))
        .count(db)
        .await
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/license", get(status).put(install).delete(remove))
        .route("/api/license/renewal", axum::routing::post(renewal))
        .route("/api/license/reminder", axum::routing::put(update_reminder))
        .layer(DefaultBodyLimit::max(LIMIT))
}

#[derive(Deserialize)]
pub(crate) struct BrowserHost {
    host: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SiteStatus {
    status: &'static str,
    current_domain: Option<String>,
    domain: Option<String>,
}

pub(crate) async fn public_status(
    State(state): State<AppState>,
    site: RequestSite,
    Query(query): Query<BrowserHost>,
) -> Json<SiteStatus> {
    let current = state.licenses.current();
    let configured = &state.licenses.0.configured;
    let site = site.for_browser(query.host.as_deref());
    let blocked = current.blocked(&site, configured);
    Json(SiteStatus {
        status: if blocked { "domainMismatch" } else { "ok" },
        current_domain: site.label(configured),
        domain: current.grant().and_then(Grant::domain_label),
    })
}

pub(crate) async fn enforce_domain(
    State(state): State<AppState>,
    site: RequestSite,
    request: Request,
    next: Next,
) -> Result<Response, Error> {
    let public = matches!(*request.method(), Method::GET | Method::HEAD)
        && matches!(
            request.uri().path(),
            "/api/license/site" | "/api/health" | "/api/server-config"
        );
    if !public && !state.licenses.allows_site(&site) {
        return Err(domain_mismatch());
    }
    Ok(next.run(request).await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    edition: Edition,
    licensed_edition: Option<Edition>,
    status: &'static str,
    user_count: u64,
    user_limit: Option<u64>,
    child_count: u64,
    child_limit: Option<u64>,
    expires_at: Option<u64>,
    server_time: u64,
    reminder_days: u16,
    license_id: Option<String>,
    email: Option<String>,
    domain: Option<String>,
    current_domain: Option<String>,
    can_install: bool,
    can_remove: bool,
}

fn summarize(
    current: Installed,
    owner: bool,
    site: &RequestSite,
    configured: &domain::HostState,
    account_count: u64,
    child_count: u64,
    reminder_days: u16,
) -> Status {
    let now = unix_time();
    let edition = current.effective(now);
    let blocked = current.blocked(site, configured);
    let can_manage = owner && !blocked;
    let can_remove = can_manage && !matches!(current, Installed::Included);
    let (status, grant) = match current {
        Installed::Included => ("included", None),
        Installed::Invalid => ("invalid", None),
        Installed::Signed(grant) if blocked => ("domainMismatch", Some(grant)),
        Installed::Signed(grant) if grant.expired(now) => ("expired", Some(grant)),
        Installed::Signed(grant) if grant.usable(now) => ("active", Some(grant)),
        Installed::Signed(grant) => ("invalid", Some(grant)),
    };
    Status {
        status,
        edition,
        licensed_edition: grant.as_ref().map(|grant| grant.edition),
        user_count: account_count,
        user_limit: edition.limit(),
        child_count,
        child_limit: edition.child_limit(),
        expires_at: grant.as_ref().and_then(|grant| grant.expires_at),
        server_time: now,
        reminder_days,
        license_id: grant
            .as_ref()
            .filter(|_| owner)
            .map(|grant| URL_SAFE_NO_PAD.encode(grant.id)),
        domain: grant.as_ref().and_then(Grant::domain_label),
        current_domain: site.label(configured),
        email: grant.filter(|_| owner).map(|grant| grant.email),
        can_install: can_manage,
        can_remove,
    }
}

async fn status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    site: RequestSite,
) -> Result<Json<Status>, Error> {
    let tx = super::read_snapshot(&state.db).await?;
    let owner = user.username == state.owner;
    let counts = (
        account_count(&tx, &state.owner).await?,
        child_count(&tx).await?,
    );
    let days = if owner { reminder_days(&tx).await? } else { 0 };
    let current = state.licenses.current();
    tx.commit().await?;
    Ok(Json(summarize(
        current,
        owner,
        &site,
        &state.licenses.0.configured,
        counts.0,
        counts.1,
        days,
    )))
}

async fn reminder_days(db: &impl ConnectionTrait) -> Result<u16, Error> {
    Ok(storage::setting_value(db, REMINDER_SETTING)
        .await?
        .and_then(|value| value.as_u64())
        .filter(|&days| days <= u64::from(MAX_REMINDER_DAYS))
        .map_or(0, |days| days as u16))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reminder {
    reminder_days: u16,
}

async fn update_reminder(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(reminder): Json<Reminder>,
) -> Result<Json<Reminder>, Error> {
    require_owner(&state, &user, &headers)?;
    if reminder.reminder_days > MAX_REMINDER_DAYS {
        return Err(Error::bad("LICENSE_REMINDER_DAYS"));
    }
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &state.owner).await?;
    super::lock_live_session(&tx, &state.owner, &headers).await?;
    storage::save_setting(&tx, REMINDER_SETTING, &reminder.reminder_days.into()).await?;
    tx.commit().await?;
    Ok(Json(reminder))
}

fn installed_grant(bytes: &[u8], path: &Path) -> Result<Grant, Error> {
    let Some(p) = online::Purchase::parse(bytes) else {
        return verify(bytes, &AUTHOR);
    };
    let g = p
        .verify(&path.with_file_name("lune-device.key"), unix_time())
        .map_err(|_| Error::bad("LICENSE_INVALID"))?;
    let domain = if let Ok(ip) = p.domain.parse::<std::net::Ipv4Addr>() {
        DomainBinding::Exact(ip.to_string())
    } else {
        DomainBinding::parse(&p.domain).ok_or_else(|| Error::bad("LICENSE_INVALID"))?
    };
    Ok(Grant {
        id: g.id,
        edition: if g.tier == 2 {
            Edition::Professional
        } else {
            Edition::Ultimate
        },
        domain: Some(domain),
        email: g.subject,
        starts_at: 0,
        expires_at: Some(g.paid_until),
        lease_until: Some(g.until),
        max_version: None,
    })
}

static LICENSE_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl Licenses {
    pub(crate) async fn renew(self) {
        let Some(path) = self.0.path.clone() else {
            return;
        };
        loop {
            let mut delay = 5;
            if let Ok(Some(original)) = read_file(&path).await
                && let Some(mut p) = online::Purchase::parse(&original)
                && matches!(
                    p.watch(&path.with_file_name("lune-device.key"), unix_time())
                        .await
                        .inspect_err(|_| delay = 60),
                    Ok(true)
                )
                && let Ok(bytes) = serde_json::to_vec(&p)
            {
                let active = !p.revoked_locally();
                // A concurrent owner import or removal wins over this network response.
                let _guard = super::background_write().await;
                let _write = LICENSE_WRITE.lock().await;
                if read_file(&path).await.ok().flatten().as_ref() == Some(&original) {
                    let current = if active {
                        installed_grant(&bytes, &path).map_or(Installed::Invalid, Installed::Signed)
                    } else {
                        Installed::Invalid
                    };
                    let file = path.clone();
                    if matches!(
                        tokio::task::spawn_blocking(move || persist(&file, &bytes)).await,
                        Ok(Ok(_))
                    ) || !active
                    {
                        *self.0.current.write().expect("license lock") = current;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        }
    }
}

async fn renewal(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    site: RequestSite,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Error> {
    require_owner(&state, &user, &headers)?;
    let path = state
        .licenses
        .0
        .path
        .as_deref()
        .ok_or_else(|| storage_error("license path"))?;
    let bytes = read_file(path)
        .await
        .map_err(storage_error)?
        .ok_or_else(|| Error::bad("LICENSE_INVALID"))?;
    let p = online::Purchase::parse(&bytes).ok_or_else(|| Error::bad("LICENSE_INVALID"))?;
    if p.domain != "*" && !site.permitted(&state.licenses.0.configured, &p.domain) {
        return Err(domain_mismatch());
    }
    p.renewal(&path.with_file_name("lune-device.key"))
        .await
        .map(Json)
        .map_err(|_| Error::bad("LICENSE_INVALID"))
}

async fn install(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    site: RequestSite,
    headers: HeaderMap,
    data: Bytes,
) -> Result<Json<Status>, Error> {
    require_owner(&state, &user, &headers)?;
    let (grant, data) = if let Some(mut p) = online::Purchase::parse(&data) {
        let path = state
            .licenses
            .0
            .path
            .as_deref()
            .ok_or_else(|| storage_error("license path"))?;
        if p.domain != "*" && !site.permitted(&state.licenses.0.configured, &p.domain) {
            return Err(domain_mismatch());
        }
        if !p
            .update(&path.with_file_name("lune-device.key"), unix_time())
            .await
            .map_err(|_| Error::bad("LICENSE_INVALID"))?
        {
            return Err(Error::bad("LICENSE_EXPIRED"));
        }
        let bytes = serde_json::to_vec(&p).map_err(storage_error)?;
        (installed_grant(&bytes, path)?, Bytes::from(bytes))
    } else {
        (verify(&data, &AUTHOR)?, data)
    };
    change(state, site, headers, Change::Install { grant, data }).await
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    site: RequestSite,
    headers: HeaderMap,
) -> Result<Json<Status>, Error> {
    require_owner(&state, &user, &headers)?;
    change(state, site, headers, Change::Remove).await
}

fn require_owner(state: &AppState, user: &User, headers: &HeaderMap) -> Result<(), Error> {
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    if headers
        .get("x-lune-user")
        .is_some_and(|expected| expected.as_bytes() != user.username.as_bytes())
    {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    Ok(())
}

enum Change {
    Install { grant: Grant, data: Bytes },
    Remove,
}

async fn change(
    state: AppState,
    site: RequestSite,
    headers: HeaderMap,
    change: Change,
) -> Result<Json<Status>, Error> {
    let licenses = state.licenses.clone();
    let path = licenses
        .0
        .path
        .clone()
        .ok_or_else(|| storage_error("no license directory"))?;
    // Keep the database locks and file update alive if the client disconnects.
    tokio::spawn(async move {
        let _restore = super::background_write().await;
        let _write = LICENSE_WRITE.lock().await;
        let tx = state.db.begin().await?;
        storage::lock_viewer(&tx, &state.owner).await?;
        super::lock_live_session(&tx, &state.owner, &headers).await?;
        storage::locked_config(&tx).await?;
        login_name::lock_namespace(&tx).await?;
        let previous = licenses.current();
        if previous.blocked(&site, &licenses.0.configured) {
            return Err(domain_mismatch());
        }
        let count = account_count(&tx, &state.owner).await?;
        let children = child_count(&tx).await?;
        let days = reminder_days(&tx).await?;
        let edition = match &change {
            Change::Install { grant, .. } => grant.edition,
            Change::Remove => Edition::Selfhost,
        };
        if edition == Edition::Selfhost
            && previous
                .grant()
                .is_some_and(|grant| grant.edition != Edition::Selfhost)
        {
            if Edition::Selfhost.limit().is_some_and(|cap| count > cap) {
                return Err(quota_error());
            }
            if Edition::Selfhost
                .child_limit()
                .is_some_and(|cap| children > cap)
            {
                return Err(child_quota_error());
            }
        }
        let (current, sync_error) = match change {
            Change::Install { grant, data } => {
                let now = unix_time();
                if grant.expired(now) {
                    return Err(Error::bad("LICENSE_EXPIRED"));
                }
                if !grant.usable(now) {
                    return Err(Error::bad("LICENSE_INVALID"));
                }
                let sync_error = tokio::task::spawn_blocking(move || persist(&path, &data))
                    .await
                    .map_err(storage_error)?
                    .map_err(storage_error)?;
                (Installed::Signed(grant), sync_error)
            }
            Change::Remove => {
                let sync_error = tokio::task::spawn_blocking(move || remove_file(&path))
                    .await
                    .map_err(storage_error)?
                    .map_err(storage_error)?;
                (Installed::Included, sync_error)
            }
        };
        *licenses.0.current.write().expect("license state lock") = current.clone();
        drop(tx); // The file update is the commit. The transaction only holds locks.
        if let Some(error) = sync_error {
            return Err(storage_error(error));
        }
        Ok(Json(summarize(
            current,
            true,
            &site,
            &licenses.0.configured,
            count,
            children,
            days,
        )))
    })
    .await
    .map_err(storage_error)?
}
