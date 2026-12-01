use super::*;
use crate::storage::{self, entities::setting};
use sea_orm::{ConnectionTrait, DbBackend, EntityTrait, QuerySelect, TransactionTrait};
use url::Url;

const KEY: &str = "remote_backup_destinations_v1";
const MAX_TARGETS: usize = 32;
pub(super) const LEASE_MS: i64 = 180_000;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Webdav,
    S3,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    pub kind: Kind,
    pub endpoint: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub secret_access_key: String,
    #[serde(default)]
    pub backup_password: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "daily")]
    pub interval_minutes: i64,
}
fn daily() -> i64 {
    1440
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    pub id: Option<String>,
    pub revision: Option<String>,
    #[serde(flatten)]
    pub config: Config,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    pub id: String,
    pub revision: String,
    pub config: Config,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub last_status: String,
    pub claim: Option<String>,
    pub lease_until: i64,
}
impl Target {
    pub fn public(&self) -> Value {
        let c = &self.config;
        json!({"id":self.id,"revision":self.revision,"name":c.name,"kind":c.kind,"endpoint":c.endpoint,"path":c.path,"bucket":c.bucket,"region":c.region,"username":c.username,"accessKeyId":c.access_key_id,"enabled":c.enabled,"intervalMinutes":c.interval_minutes,"hasPassword":!c.password.is_empty(),"hasSecretAccessKey":!c.secret_access_key.is_empty(),"hasBackupPassword":!c.backup_password.is_empty(),"nextRunAt":self.next_run_at,"lastRunAt":self.last_run_at,"lastStatus":self.last_status})
    }
    pub fn current(&self, rev: &str) -> Result<()> {
        if self.revision != rev {
            Err(conflict())
        } else {
            Ok(())
        }
    }
    pub fn busy(&self) -> bool {
        self.claim.is_some() && self.lease_until > now()
    }
}
fn token() -> String {
    format!("{:032x}", rand::random::<u128>())
}
impl Config {
    pub fn prepare(mut self, old: Option<&Config>, test: bool) -> Result<Self> {
        let invalid = || Error::bad("Invalid backup destination");
        if self.endpoint.len() > 2048 || self.endpoint.contains(['\\', '\r', '\n']) {
            return Err(invalid());
        }
        let mut endpoint = Url::parse(self.endpoint.trim()).map_err(|_| invalid())?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(invalid());
        }
        if !endpoint.path().ends_with('/') {
            endpoint
                .path_segments_mut()
                .map_err(|_| invalid())?
                .push("");
        }
        self.endpoint = endpoint.into();
        self.path = self.path.trim_matches('/').to_owned();
        if self.path.len() > 512
            || (!self.path.is_empty()
                && self.path.split('/').any(|s| {
                    s.is_empty()
                        || s == "."
                        || s == ".."
                        || s.contains(['\\', '%', '?', '#'])
                        || s.chars().any(char::is_control)
                }))
        {
            return Err(invalid());
        }
        self.name = self.name.trim().to_owned();
        if (!test && self.name.is_empty())
            || self.name.chars().count() > 100
            || !(1..=525600).contains(&self.interval_minutes)
            || [
                &self.username,
                &self.access_key_id,
                &self.secret_access_key,
                &self.password,
                &self.backup_password,
            ]
            .iter()
            .any(|v| v.len() > 1024 || v.chars().any(char::is_control))
        {
            return Err(invalid());
        }
        let same = old.filter(|c| {
            c.kind == self.kind
                && c.endpoint == self.endpoint
                && c.path == self.path
                && c.bucket == self.bucket
                && c.region == self.region
                && c.username == self.username
                && c.access_key_id == self.access_key_id
        });
        if self.backup_password.is_empty()
            && let Some(prev) = old
        {
            self.backup_password = prev.backup_password.clone();
        }
        if !test && self.backup_password.is_empty() {
            return Err(Error::bad("A backup passphrase is required"));
        }
        match self.kind {
            Kind::Webdav => {
                self.secret_access_key.clear();
                self.access_key_id.clear();
                self.bucket.clear();
                self.region.clear();
                if self.username.is_empty() {
                    self.password.clear()
                } else if self.password.is_empty() {
                    self.password = same.map(|v| v.password.clone()).ok_or_else(|| {
                        Error::bad("Enter the DAV credential for this destination")
                    })?;
                }
                if self.username.contains(':') {
                    return Err(invalid());
                }
            }
            Kind::S3 => {
                self.username.clear();
                self.password.clear();
                if self.secret_access_key.is_empty() {
                    self.secret_access_key = same
                        .map(|v| v.secret_access_key.clone())
                        .unwrap_or_default();
                }
                if self.access_key_id.is_empty()
                    || self.secret_access_key.is_empty()
                    || self.bucket.len() > 63
                    || self.bucket.is_empty()
                    || self.bucket.starts_with('.')
                    || self.bucket.ends_with('.')
                    || self.bucket.contains("..")
                    || !self
                        .bucket
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-".contains(&c))
                    || self.region.is_empty()
                    || self.region.len() > 64
                    || !self
                        .region
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                {
                    return Err(invalid());
                }
            }
        }
        Ok(self)
    }
}
fn parse(value: Option<Value>) -> Result<Vec<Target>> {
    value
        .map(serde_json::from_value)
        .transpose()
        .map(|v| v.unwrap_or_default())
        .map_err(|_| Error::internal("Invalid private backup settings"))
}
pub(super) async fn read(s: &AppState) -> Result<Vec<Target>> {
    parse(storage::setting_value(&s.db, KEY).await?)
}
pub(super) fn find<'a>(rows: &'a [Target], id: &str) -> Result<&'a Target> {
    rows.iter()
        .find(|v| v.id == id)
        .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Backup destination not found".into()))
}
// The first SQLite statement takes its writer lock. PostgreSQL serializes claims and edits on this one private row.
async fn update<T>(s: &AppState, f: impl FnOnce(&mut Vec<Target>) -> Result<T>) -> Result<T> {
    let tx = s.db.begin().await?;
    storage::seed_setting(&tx, KEY, json!([])).await?;
    let mut query = setting::Entity::find_by_id(KEY);
    if tx.get_database_backend() == DbBackend::Postgres {
        query = query.lock_exclusive();
    }
    let row = query
        .one(&tx)
        .await?
        .ok_or_else(|| Error::internal("Missing backup settings"))?;
    let mut rows = parse(Some(row.value))?;
    let out = f(&mut rows)?;
    storage::save_setting(
        &tx,
        KEY,
        &serde_json::to_value(rows)
            .map_err(|_| Error::internal("Invalid private backup settings"))?,
    )
    .await?;
    tx.commit().await?;
    Ok(out)
}
pub(super) async fn save(s: &AppState, id: Option<String>, input: Input) -> Result<Value> {
    update(s, |rows| {
        if input.id.is_some() {
            return Err(Error::bad("Unexpected destination id"));
        }
        if let Some(id) = id {
            let target = rows
                .iter_mut()
                .find(|v| v.id == id)
                .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Unknown destination".into()))?;
            target.current(input.revision.as_deref().unwrap_or_default())?;
            if target.busy() {
                return Err(conflict());
            }
            let config = input.config.prepare(Some(&target.config), false)?;
            if config.enabled != target.config.enabled
                || config.interval_minutes != target.config.interval_minutes
            {
                target.next_run_at = config
                    .enabled
                    .then(|| now() + config.interval_minutes * 60000);
            }
            target.revision = token();
            target.config = config;
            Ok(target.public())
        } else {
            if rows.len() >= MAX_TARGETS {
                return Err(Error::bad("Too many backup destinations"));
            }
            let config = input.config.prepare(None, false)?;
            let next = config
                .enabled
                .then(|| now() + config.interval_minutes * 60000);
            let row = Target {
                id: token(),
                revision: token(),
                config,
                next_run_at: next,
                last_run_at: None,
                last_status: "idle".into(),
                claim: None,
                lease_until: 0,
            };
            let out = row.public();
            rows.push(row);
            Ok(out)
        }
    })
    .await
}
pub(super) async fn remove(s: &AppState, id: String, rev: String) -> Result<()> {
    update(s, |rows| {
        let t = find(rows, &id)?;
        t.current(&rev)?;
        if t.busy() {
            return Err(conflict());
        }
        rows.retain(|t| t.id != id);
        Ok(())
    })
    .await
}
pub(super) async fn claim(s: &AppState, id: &str, rev: &str, scheduled: bool) -> Result<Target> {
    update(s, |rows| {
        let pos = rows.iter().position(|v| v.id == id).ok_or_else(conflict)?;
        let t = &mut rows[pos];
        t.current(rev)?;
        let time = now();
        if t.busy() || scheduled && (!t.config.enabled || t.next_run_at.is_none_or(|n| n > time)) {
            return Err(conflict());
        }
        if scheduled {
            t.next_run_at = Some(time + t.config.interval_minutes * 60000);
        }
        t.claim = Some(token());
        t.lease_until = time + LEASE_MS;
        t.last_run_at = Some(time);
        t.last_status = "running".into();
        Ok(t.clone())
    })
    .await
}
pub(super) async fn finish(s: &AppState, job: &Target, ok: bool) -> Result<()> {
    update(s, |rows| {
        if let Some(t) = rows
            .iter_mut()
            .find(|r| r.id == job.id && r.revision == job.revision && r.claim == job.claim)
        {
            t.claim = None;
            t.lease_until = 0;
            t.last_status = if ok { "success" } else { "failed" }.into();
        }
        Ok(())
    })
    .await
}

pub(super) async fn authorized(
    db: &impl ConnectionTrait,
    owner: &str,
    id: &str,
    rev: &str,
) -> Result<Target> {
    if !crate::plugins::preferences::enabled(db, owner, "remote-backup").await? {
        return Err(Error::forbidden());
    }
    let rows = parse(storage::setting_value(db, KEY).await?)?;
    let t = find(&rows, id)?;
    t.current(rev)?;
    Ok(t.clone())
}
