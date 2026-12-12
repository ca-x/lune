//! Owner-only encrypted snapshots. Restores keep the destination owner’s active credential.

use super::{Reply, User, now};
use crate::{
    AppState, Error,
    storage::{
        self,
        entities::{entry, invite, session, viewer},
    },
};
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use argon2::{Argon2, PasswordHash};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Multipart, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use md5::Md5;
use rand::{RngCore, rngs::OsRng};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, IntoActiveModel, QueryFilter,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest;
use std::{collections::BTreeSet, io::Read};
use subtle::ConstantTimeEq;

const MAGIC: &[u8; 8] = b"LUNEDAT1";
const SNAPSHOT_VERSION: u8 = 4;
pub(super) const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    owner: String,
    created: i64,
    config: Value,
    users: Vec<viewer::Model>,
    entries: Vec<entry::Model>,
    invites: Vec<invite::Model>,
    #[serde(default, skip_serializing_if = "crate::nas::index::Archive::is_empty")]
    nas: crate::nas::index::Archive,
    #[serde(default, skip_serializing_if = "super::parental::Archive::is_empty")]
    children: super::parental::Archive,
    #[serde(
        default,
        skip_serializing_if = "super::parental::ScheduleArchive::is_empty"
    )]
    child_time_policies: super::parental::ScheduleArchive,
}

impl Snapshot {
    fn check_version(&self) -> Result<(), Error> {
        if (1..=SNAPSHOT_VERSION).contains(&self.version) {
            Ok(())
        } else {
            Err(Error::bad("备份版本不兼容"))
        }
    }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/admin/data_migration/export", post(export))
        .route(
            "/api/admin/data_migration/import",
            post(import).layer(DefaultBodyLimit::max(LIMIT + 8192)),
        )
}
fn owner(s: &AppState, user: &User) -> Result<(), Error> {
    if user.username == s.owner {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}
fn phrase(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > 1024 {
        Err(Error::bad("请输入备份密码，最多 1024 字节"))
    } else {
        Ok(())
    }
}
async fn snapshot(db: &DatabaseConnection, owner: String) -> Result<Snapshot, Error> {
    let tx = super::read_snapshot(db).await?;
    let mut users = viewer::Entity::find().all(&tx).await?;
    if let Some(user) = users.iter_mut().find(|u| u.username == owner) {
        user.hash.clear();
    }
    let mut config = storage::config(&tx).await?.unwrap_or_else(|| json!({}));
    // Older imported configuration may still carry a redundant plaintext credential.
    if let Some(users) = config
        .pointer_mut("/UserConfig/Users")
        .and_then(Value::as_array_mut)
    {
        for user in users.iter_mut().filter_map(Value::as_object_mut) {
            user.remove("password");
        }
    }
    let result = Snapshot {
        version: SNAPSHOT_VERSION,
        owner: owner.clone(),
        created: now(),
        config,
        users,
        entries: entry::Entity::find()
            .filter(entry::Column::Kind.ne(crate::player_tools::ARCHIVE_KIND))
            .filter(
                sea_orm::Condition::any()
                    .add(entry::Column::Username.ne(owner))
                    .add(entry::Column::Kind.ne(super::federation::IDENTITY_KIND)),
            )
            .all(&tx)
            .await?,
        invites: invite::Entity::find().all(&tx).await?,
        nas: crate::nas::index::export(&tx).await?,
        children: super::parental::Archive::export(&tx).await?,
        child_time_policies: super::parental::ScheduleArchive::export(&tx).await?,
    };
    tx.commit().await?;
    Ok(result)
}
fn cipher(secret: &str, salt: &[u8]) -> anyhow::Result<XChaCha20Poly1305> {
    let mut key = [0; 32];
    Argon2::default().hash_password_into(secret.as_bytes(), salt, &mut key)?;
    Ok(XChaCha20Poly1305::new((&key).into()))
}
fn seal(secret: &str, data: &Snapshot) -> anyhow::Result<Vec<u8>> {
    let plain = serde_json::to_vec(data)?;
    anyhow::ensure!(plain.len() <= LIMIT - 64, "备份超过 32 MiB");
    let mut salt = [0; 16];
    let mut nonce = [0; 24];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);
    let encrypted = cipher(secret, &salt)?
        .encrypt(XNonce::from_slice(&nonce), plain.as_slice())
        .map_err(|_| anyhow::anyhow!("加密失败"))?;
    Ok([MAGIC.as_slice(), &salt, &nonce, &encrypted].concat())
}
fn open(secret: &str, bytes: &[u8]) -> anyhow::Result<Snapshot> {
    anyhow::ensure!(
        (64..=LIMIT).contains(&bytes.len()) && bytes.starts_with(MAGIC),
        "无效的备份文件头"
    );
    let plain = cipher(secret, &bytes[8..24])?
        .decrypt(XNonce::from_slice(&bytes[24..48]), &bytes[48..])
        .map_err(|_| anyhow::anyhow!("解密失败"))?;
    Ok(serde_json::from_slice(&plain)?)
}

async fn export(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(input): Json<Value>,
) -> Result<Response, Error> {
    owner(&s, &user)?;
    let secret = input["password"].as_str().unwrap_or_default().to_owned();
    let (created, bytes) = export_encrypted(&s, secret).await?;
    let filename = format!("attachment; filename=\"lune-{created}.dat\"");
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, filename),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}
pub(super) async fn export_encrypted(
    s: &AppState,
    secret: String,
) -> Result<(i64, Vec<u8>), Error> {
    phrase(&secret)?;
    let data = snapshot(&s.db, s.owner.clone()).await?;
    let created = data.created;
    let bytes = super::kdf(move || seal(&secret, &data))
        .await
        .map_err(|_| Error::bad("加密失败或备份过大"))?;
    Ok((created, bytes))
}

// Remote archives use the authenticated native format. The route's middleware owns RESTORE_GATE.
pub(super) async fn import_encrypted(
    s: &AppState,
    secret: String,
    file: Vec<u8>,
    headers: &HeaderMap,
    target: (&str, &str),
) -> Reply {
    phrase(&secret)?;
    let data = super::kdf(move || open(&secret, &file))
        .await
        .map_err(|_| Error::bad("备份格式或密码错误"))?;
    finish_import(s, data, headers, Some(target)).await
}

async fn import(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Reply {
    owner(&s, &user)?;
    let mut secret = String::new();
    let mut file = None;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|_| Error::bad("无效的备份表单"))?
    {
        match field.name() {
            Some("password") => {
                secret = field.text().await.map_err(|_| Error::bad("无效的密码"))?;
                phrase(&secret)?;
            }
            Some("file") => {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|_| Error::bad("备份文件读取失败"))?;
                if bytes.len() > LIMIT {
                    return Err(Error::bad("备份文件过大"));
                }
                file = Some(bytes)
            }
            _ => {}
        }
    }
    phrase(&secret)?;
    let file = file.ok_or_else(|| Error::bad("缺少备份文件"))?;
    let data = if file.starts_with(MAGIC) {
        super::kdf(move || open(&secret, &file))
            .await
            .map_err(|_| Error::bad("备份格式或密码错误"))?
    } else {
        let legacy = super::kdf(move || legacy_data(&secret, &file))
            .await
            .map_err(|_| Error::bad("LunaTV 备份格式或密码错误"))?;
        legacy_snapshot(legacy, &s.owner).await?
    };
    finish_import(&s, data, &headers, None).await
}

async fn finish_import(
    s: &AppState,
    data: Snapshot,
    headers: &HeaderMap,
    target: Option<(&str, &str)>,
) -> Reply {
    data.check_version()?;
    let imported = data.users.len();
    let timestamp = data.created;
    let magnet = s.plugins.service::<crate::magnet::MagnetPlayer>()?;
    {
        let _cache_guard = s.catalog.fence_restore(&s.db).await?;
        restore_checked(&s.db, &s.owner, data, Some((headers, target, &s.licenses))).await?;
    }
    if let Ok(archive) = s.plugins.service::<crate::player_tools::Cache>()
        && archive.prune(&s.db).await.is_err()
    {
        tracing::warn!("offline video cleanup will be retried at the next download");
    }
    // The transaction is committed. Each job also checks its session on access and on a timer.
    let cleanup_pending = !matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            magnet.purge_revoked(s, None)
        )
        .await,
        Ok(Ok(()))
    );
    if cleanup_pending {
        tracing::warn!("restore committed; magnet job cleanup awaits the session monitor");
    }
    Ok(Json(
        json!({"message":"数据导入成功，请重新登录","importedUsers":imported,"cleanupPending":cleanup_pending,"timestamp":timestamp,"serverVersion":env!("CARGO_PKG_VERSION")}),
    ))
}

pub(super) fn valid_hash(hash: &str) -> bool {
    if let Some(s) = hash.strip_prefix("lunatv-scrypt:") {
        return legacy_scrypt(s);
    }
    let Ok(hash) = PasswordHash::new(hash) else {
        return false;
    };
    hash.algorithm.as_str() == "argon2id"
        && hash.version == Some(19)
        && hash.params.get_decimal("m") == Some(19456)
        && hash.params.get_decimal("t") == Some(2)
        && hash.params.get_decimal("p") == Some(1)
        && hash.salt.is_some()
        && hash.hash.is_some()
}

fn remap_device_owner(config: &mut Value, from: &str, to: &str) {
    if from != to
        && let Some(binding) = config.pointer_mut("/tvbox/username")
        && binding.as_str().is_some_and(|user| user.trim() == from)
    {
        *binding = Value::from(to);
    }
}

#[cfg(test)]
async fn restore(db: &DatabaseConnection, owner: &str, data: Snapshot) -> Result<(), Error> {
    data.check_version()?;
    restore_checked(db, owner, data, None).await
}

type Authority<'a> = (
    &'a HeaderMap,
    Option<(&'a str, &'a str)>,
    &'a super::licensing::Licenses,
);
async fn restore_checked(
    db: &DatabaseConnection,
    owner: &str,
    mut data: Snapshot,
    authority: Option<Authority<'_>>,
) -> Result<(), Error> {
    if !data.users.iter().any(|u| u.username == data.owner)
        || (data.owner != owner && data.users.iter().any(|u| u.username == owner))
    {
        return Err(Error::bad("备份中的站长账号冲突"));
    }
    super::federation::validate_backup(&data.entries, &data.owner, owner)?;
    super::login_name::validate_backup(&data.users, &data.owner, owner)?;
    let children =
        data.children
            .validate(&data.child_time_policies, &data.users, &data.owner, owner)?;
    crate::config::validate(&data.config)?;
    crate::openlist::validate(&data.config)?;
    data = tokio::task::spawn_blocking(move || {
        super::profile::normalize_backup(&mut data.entries)?;
        Ok::<_, Error>(data)
    })
    .await
    .map_err(Error::internal)??;
    let tx = db.begin().await?;
    use sea_orm::{ConnectionTrait, DbBackend};
    if tx.get_database_backend() == DbBackend::Postgres {
        tx.execute_unprepared(
            "LOCK TABLE viewers, library_entries, sessions, invites, settings, nas_sources, nas_items, child_profiles, child_watch, child_heartbeats, child_time_policies, child_viewing_settings, child_quota_logout IN EXCLUSIVE MODE",
        )
        .await?;
    }
    // Reserve the SQLite writer before checking the authorization snapshot. On PostgreSQL the
    // table locks above already order this check with logout, plugin edits and other restores.
    if tx.get_database_backend() == DbBackend::Sqlite && authority.is_some() {
        tx.execute_unprepared("UPDATE viewers SET username=username WHERE 0")
            .await?;
    }
    let owner_model = viewer::Entity::find_by_id(owner)
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    if let Some((headers, target, licenses)) = authority {
        if owner_model.banned {
            return Err(Error::forbidden());
        }
        super::lock_live_session(&tx, owner, headers).await?;
        if let Some((id, rev)) = target {
            super::remote_backup::authorize_restore(&tx, owner, id, rev).await?;
        }
        licenses
            .check_restore(&tx, owner, &data.users, &data.owner)
            .await?;
        let current = storage::locked_config(&tx).await?;
        licenses.check_group_change(&current, &data.config)?;
        super::preserve_owner_sign_in(&tx, owner, &current, &data.config).await?;
    }
    let owner_links = super::federation::owner_links(&tx, owner).await?;
    if data.entries.iter().any(|entry| {
        entry.kind == super::federation::IDENTITY_KIND
            && owner_links.iter().any(|link| link.value == entry.value)
    }) {
        return Err(Error::bad(
            "An external identity in the backup is already linked to the destination owner",
        ));
    }
    crate::nas::index::restore(&tx, data.nas).await?;
    session::Entity::delete_many().exec(&tx).await?;
    entry::Entity::delete_many().exec(&tx).await?;
    invite::Entity::delete_many().exec(&tx).await?;
    viewer::Entity::delete_many().exec(&tx).await?;
    let mut names = BTreeSet::new();
    for mut u in data.users {
        if u.username == data.owner {
            u.username = owner.to_owned();
            u.hash = owner_model.hash.clone();
            u.admin = false;
            u.banned = false;
        } else if u.username.is_empty()
            || u.username.len() > 256
            || (!children.contains(&u.username) && !valid_hash(&u.hash))
        {
            return Err(Error::bad("无效的用户凭证"));
        }
        if !names.insert(u.username.clone()) {
            return Err(Error::bad("备份中含重复用户"));
        }
        u.into_active_model().reset_all().insert(&tx).await?;
    }
    for link in owner_links {
        link.into_active_model().reset_all().insert(&tx).await?;
    }
    data.child_time_policies.restore(&tx).await?;
    data.children.restore(&tx).await?;
    for mut item in data.entries {
        if item.kind == crate::player_tools::ARCHIVE_KIND {
            continue;
        }
        if item.username == data.owner {
            item.username = owner.into();
        }
        let valid = match item.kind.as_str() {
            crate::qbittorrent::instances::KIND => {
                item.username == owner
                    && crate::qbittorrent::instances::valid_backup_entry(&item.key, &item.value)
            }
            super::home_douban::KIND => super::home_douban::valid_backup(&item.key, &item.value),
            super::home_layout::KIND => super::home_layout::valid_backup(&item.key, &item.value),
            super::appearance::KIND => super::appearance::valid_backup(&item.key, &item.value),
            super::live::FAVORITES_KIND => {
                super::live::valid_favorite_backup(&item.key, &item.value)
            }
            super::live::RESUME_KIND => super::live::valid_resume_backup(&item.key, &item.value),
            crate::plugins::preferences::KIND | crate::plugins::preferences::OPT_IN => {
                crate::plugins::preferences::valid_backup_entry(&item.kind, &item.key, &item.value)
            }
            crate::plugins::pages::KIND => {
                crate::plugins::pages::valid_backup(&item.key, &item.value)
            }
            crate::plugin_market::hls::KIND => {
                crate::plugin_market::hls::valid_backup(&item.key, &item.value)
            }
            crate::plugin_market::hls::settings::KIND => {
                crate::plugin_market::hls::settings::valid_backup(&item.key, &item.value)
            }
            crate::resource_search::settings::KIND => {
                crate::resource_search::settings::valid_backup(&item.key, &item.value)
            }
            crate::cloud_drives::ENTRY_KIND => {
                crate::cloud_drives::valid_backup_entry(&item.key, &item.value)
            }
            crate::catalog::personal::KIND => {
                crate::catalog::personal::valid_backup_entry(&item.key, &item.value)
            }
            super::watch_history::KIND => {
                super::watch_history::valid_backup(&item.key, &item.value)
            }
            "stats" | "favorite" | "record" | "skip" | "episode_skip" | "reminder" => {
                item.value.is_object()
            }
            "history" if item.key == "keywords" => item
                .value
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_string)),
            _ => true,
        };
        if !valid
            || !names.contains(&item.username)
            || item.key.len() > 1024
            || item.kind.is_empty()
        {
            return Err(Error::bad("用户记录无效"));
        }
        item.into_active_model().reset_all().insert(&tx).await?;
    }
    let revision = json!(super::library_revision::random());
    for user in &names {
        storage::put(&tx, user, "library_state", "restore", revision.clone()).await?;
    }
    for mut code in data.invites {
        if code.creator == data.owner {
            code.creator = owner.into();
        }
        code.into_active_model().reset_all().insert(&tx).await?;
    }
    // Keep the destination owner’s current credential and deployment verifier.
    if let Some(users) = data
        .config
        .pointer_mut("/UserConfig/Users")
        .and_then(Value::as_array_mut)
    {
        for u in users {
            if let Some(obj) = u.as_object_mut() {
                obj.remove("password");
                if obj.get("username").and_then(Value::as_str) == Some(&data.owner) {
                    obj.insert("username".into(), json!(owner));
                }
            }
        }
    }
    remap_device_owner(&mut data.config, &data.owner, owner);
    storage::save_config(&tx, &data.config).await?;
    tx.commit().await?;
    Ok(())
}

// Old CryptoJS exports are OpenSSL Salted__ AES-256-CBC containing base64(gzip(JSON)).
fn legacy_data(secret: &str, bytes: &[u8]) -> anyhow::Result<Value> {
    let encrypted = STANDARD.decode(std::str::from_utf8(bytes)?.trim())?;
    anyhow::ensure!(
        encrypted.len() > 16 && encrypted.starts_with(b"Salted__"),
        "无效的 LunaTV 文件头"
    );
    let mut derived = Vec::with_capacity(48);
    let mut digest = Vec::new();
    while derived.len() < 48 {
        let mut md = Md5::new();
        md.update(&digest);
        md.update(secret.as_bytes());
        md.update(&encrypted[8..16]);
        digest = md.finalize().to_vec();
        derived.extend_from_slice(&digest);
    }
    let decryptor =
        cbc::Decryptor::<aes::Aes256>::new_from_slices(&derived[..32], &derived[32..48])
            .map_err(|_| anyhow::anyhow!("无效的密钥"))?;
    let encoded = decryptor
        .decrypt_padded_vec_mut::<Pkcs7>(&encrypted[16..])
        .map_err(|_| anyhow::anyhow!("解密失败"))?;
    let gzip = STANDARD.decode(encoded)?;
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(gzip.as_slice())
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut plain)?;
    anyhow::ensure!(plain.len() <= LIMIT, "备份解压后过大");
    Ok(serde_json::from_slice(&plain)?)
}
fn legacy_scrypt(hash: &str) -> bool {
    hash.split_once(':').is_some_and(|(salt, digest)| {
        salt.len() == 32
            && digest.len() == 128
            && salt
                .bytes()
                .chain(digest.bytes())
                .all(|b| b.is_ascii_hexdigit())
    })
}
pub(super) fn verify_legacy(secret: &str, stored: &str) -> anyhow::Result<bool> {
    let Some(hash) = stored
        .strip_prefix("lunatv-scrypt:")
        .filter(|s| legacy_scrypt(s))
    else {
        return Ok(false);
    };
    let Some((salt, expected)) = hash.split_once(':') else {
        return Ok(false);
    };
    let mut key = [0; 64];
    scrypt::scrypt(
        secret.as_bytes(),
        salt.as_bytes(),
        &scrypt::Params::new(14, 8, 1, 64).map_err(|e| anyhow::anyhow!(e.to_string()))?,
        &mut key,
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let digest = key.iter().map(|v| format!("{v:02x}")).collect::<String>();
    Ok(digest.as_bytes().ct_eq(expected.as_bytes()).into())
}
async fn legacy_snapshot(value: Value, owner: &str) -> Result<Snapshot, Error> {
    let cfg = value
        .pointer("/data/adminConfig")
        .filter(|v| v.is_object())
        .ok_or_else(|| Error::bad("缺少 adminConfig"))?;
    let accounts = value
        .pointer("/data/userData")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::bad("缺少用户数据"))?;
    let config_users = cfg
        .pointer("/UserConfig/Users")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let src_owner = config_users
        .iter()
        .find(|v| v["role"] == "owner")
        .and_then(|v| v["username"].as_str())
        .unwrap_or(owner);
    let mut users = Vec::new();
    let mut entries = Vec::new();
    for (name, data) in accounts {
        let info = config_users
            .iter()
            .find(|v| v["username"].as_str() == Some(name))
            .unwrap_or(&data["userInfoV2"]);
        let hash = if name == src_owner {
            String::new()
        } else {
            match data["password"].as_str() {
                Some(s) if legacy_scrypt(s) => format!("lunatv-scrypt:{s}"),
                Some(s) if !s.is_empty() && s.len() <= 1024 => {
                    super::hash_secret(s.to_string()).await?
                }
                _ => {
                    let mut random = [0; 32];
                    OsRng.fill_bytes(&mut random);
                    super::hash_secret(STANDARD.encode(random)).await?
                }
            }
        };
        users.push(viewer::Model {
            username: name.clone(),
            hash,
            admin: info["role"] == "admin",
            banned: info["banned"].as_bool().unwrap_or(false),
            created: info["createdAt"].as_i64().unwrap_or_else(now),
            login_name: None,
            name_change: viewer::NameChange::Original,
        });
        for (key, kind) in [
            ("playRecords", "record"),
            ("favorites", "favorite"),
            ("skipConfigs", "skip"),
            ("reminders", "reminder"),
            ("episodeSkipConfigs", "episode_skip"),
        ] {
            if let Some(map) = data[key].as_object() {
                for (key, val) in map {
                    entries.push(entry::Model {
                        username: name.clone(),
                        kind: kind.into(),
                        key: key.clone(),
                        value: val.clone(),
                    });
                }
            }
        }
        for (field, kind, key) in [
            ("searchHistory", "history", "keywords"),
            ("loginStats", "stats", "totals"),
        ] {
            if !data[field].is_null() {
                entries.push(entry::Model {
                    username: name.clone(),
                    kind: kind.into(),
                    key: key.into(),
                    value: data[field].clone(),
                });
            }
        }
    }
    Ok(Snapshot {
        version: 1,
        owner: src_owner.to_string(),
        created: value["timestamp"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map_or_else(now, |d| d.timestamp_millis()),
        config: cfg.clone(),
        users,
        entries,
        invites: Vec::new(),
        nas: Default::default(),
        children: Default::default(),
        child_time_policies: Default::default(),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Make one malformed entry after all valid entries to exercise rollback late in restore.
    pub(in crate::account) fn unowned_entry(bytes: &[u8], secret: &str) -> Vec<u8> {
        let mut data = open(secret, bytes).unwrap();
        let mut extra = data.entries.first().unwrap().clone();
        extra.username = "missing-account".into();
        data.entries.push(extra);
        seal(secret, &data).unwrap()
    }

    #[test]
    fn restoring_under_a_new_owner_preserves_other_and_shared_device_bindings() {
        for expected in [
            json!({}),
            json!({"tvbox":{}}),
            json!({"tvbox":{"username":null}}),
            json!({"tvbox":{"username":"regular"}}),
        ] {
            let mut config = expected.clone();
            remap_device_owner(&mut config, "owner", "new-owner");
            assert_eq!(config, expected);
        }
    }

    #[tokio::test]
    async fn encrypted_restore_changes_owner_name_revokes_sessions_and_rolls_back_errors() {
        let db = storage::connect("sqlite::memory:").await.expect("database");
        super::super::create_fixture(&db, "owner", "environment-credential".into())
            .await
            .expect("owner");
        let token = super::super::issue(&db, "owner").await.expect("session");
        storage::put(&db, "owner", "record", "source+1", json!({"title":"星辰"}))
            .await
            .expect("record");
        let plugin = "iptv:星辰:高清";
        let plugin_key = format!("{:x}", sha2::Sha256::digest(plugin.as_bytes()));
        let kind = crate::plugins::preferences::KIND;
        storage::put(&db, "owner", kind, &plugin_key, json!(plugin))
            .await
            .unwrap();
        storage::save_config(
            &db,
            &json!({"tvbox":{"username":" owner "},"UserConfig":{"Users":[{"username":"owner","password":"legacy-credential"}]}}),
        )
        .await
        .unwrap();
        let mut data = snapshot(&db, "owner".into()).await.expect("snapshot");
        assert!(data.users[0].hash.is_empty());
        assert!(
            data.config["UserConfig"]["Users"][0]
                .get("password")
                .is_none()
        );
        let bytes = seal("备份口令", &data).expect("encrypted snapshot");
        assert!(open("错误口令", &bytes).is_err());
        data.entries[0].username = "unknown".into();
        assert!(restore(&db, "owner", data).await.is_err());
        assert!(
            session::Entity::find_by_id(super::super::digest(&token))
                .one(&db)
                .await
                .expect("read session")
                .is_some()
        );
        assert!(
            storage::item(&db, "owner", "record", "source+1")
                .await
                .expect("read record")
                .is_some()
        );
        let mut invalid_plugin = open("备份口令", &bytes).unwrap();
        invalid_plugin
            .entries
            .iter_mut()
            .find(|entry| entry.kind == kind)
            .unwrap()
            .value = json!("different-plugin");
        assert!(restore(&db, "owner", invalid_plugin).await.is_err());
        assert_eq!(
            storage::item(&db, "owner", kind, &plugin_key)
                .await
                .unwrap(),
            Some(json!(plugin))
        );
        super::super::create_fixture(&db, "new-owner", "another-credential".into())
            .await
            .expect("new owner");
        let data = open("备份口令", &bytes).expect("decrypted snapshot");
        restore(&db, "new-owner", data).await.expect("restore");
        assert_eq!(
            storage::config(&db).await.unwrap().unwrap()["tvbox"]["username"],
            "new-owner"
        );
        assert_eq!(
            storage::item(&db, "new-owner", kind, &plugin_key)
                .await
                .unwrap(),
            Some(json!(plugin))
        );
        assert!(storage::items(&db, "owner", kind).await.unwrap().is_empty());
        assert!(
            session::Entity::find()
                .one(&db)
                .await
                .expect("sessions")
                .is_none()
        );
        assert_eq!(
            viewer::Entity::find_by_id("new-owner")
                .one(&db)
                .await
                .expect("read")
                .expect("new owner")
                .hash,
            "another-credential"
        );
        assert_eq!(
            storage::item(&db, "new-owner", "record", "source+1")
                .await
                .expect("read")
                .expect("restored record")["title"],
            "星辰"
        );
    }
    #[tokio::test]
    async fn cryptojs_compatible_legacy_file_recovers_library() {
        // OpenSSL EVP_BytesToKey matches the CryptoJS AES passphrase formatter.
        let data=legacy_data("fixture",b"U2FsdGVkX1++tHNdB2d7RC4vetLkeaAEOBNEDsx3xByqt5Lf47muwSoY/Ae/DookinOZ/Me+0yKB/GJgRNVLT2pT2gPUpTJPqRvseZ/f4Zi1AtOtJVDIipzmz9HS0RYZqSVxdXo9PMspd1FnuY6PBhMGQlpk5BRuAeo8/RdEkjcfo84hXLVOuzmyxtPsyMXD2pewAehNepjedCAdc3Npbu9YVrwWyX8rS0BKcJv8xMU=").expect("reference export");
        let snapshot = legacy_snapshot(data, "admin")
            .await
            .expect("legacy metadata");
        assert_eq!(snapshot.entries[0].key, "site+1");
        assert_eq!(snapshot.entries[0].value["title"], "星光");
    }
}
