use crate::{
    AppState, Error,
    account::{self, login_name::ProviderNameSeed},
    storage::{
        self,
        entities::{entry, viewer},
    },
};
use axum::response::Response;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction,
    DbBackend, EntityTrait, QueryFilter, TransactionTrait,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) const KIND: &str = "federation_identity";
pub(super) fn identifier(binding: &Value) -> String {
    format!(
        "ext-{}",
        URL_SAFE_NO_PAD.encode(Sha256::digest(binding.to_string().as_bytes()))
    )
}

// Explicit links use a digest of the full identity as their key. The original provider-created
// accounts have the same digest as their username and keep the old `subject` row until unlinked.
// Serialize resolving and assigning a subject across all PostgreSQL instances, including when
// the identity has no row yet. SQLite uses a single connection with transactional writes.
pub(super) async fn lock_links(tx: &DatabaseTransaction) -> Result<(), Error> {
    if tx.get_database_backend() == DbBackend::Postgres {
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(1279413829, 3)")
            .await?;
    }
    Ok(())
}
async fn assigned(
    db: &impl ConnectionTrait,
    key: &str,
    binding: &Value,
) -> Result<Option<String>, Error> {
    let explicit = entry::Entity::find()
        .filter(entry::Column::Kind.eq(KIND))
        .filter(entry::Column::Key.eq(key))
        .all(db)
        .await?;
    let legacy = storage::item(db, key, KIND, "subject").await?;
    match (explicit.as_slice(), legacy) {
        ([], None) => Ok(None),
        ([], Some(v)) if &v == binding => Ok(Some(key.to_owned())),
        ([row], None) if &row.value == binding => Ok(Some(row.username.clone())),
        _ => Err(Error::forbidden()),
    }
}
pub(super) async fn bind(
    tx: &DatabaseTransaction,
    name: &str,
    binding: Value,
) -> Result<(), Error> {
    let key = identifier(&binding);
    match assigned(tx, &key, &binding).await? {
        Some(existing) if existing == name => Ok(()),
        Some(_) => Err(Error::forbidden()),
        None => Ok(storage::put(tx, name, KIND, &key, binding).await?),
    }
}

#[derive(Default)]
pub(super) struct Profile {
    pub login_name: Option<String>,
    pub nickname: Option<String>,
}

pub(super) struct SignIn {
    pub response: Response,
    pub name_conflict: bool,
}

pub(super) async fn sign_in(
    state: &AppState,
    site: &account::licensing::RequestSite,
    identity: [&str; 3],
    profile: Option<Profile>,
    registration: impl Fn(&Value) -> Result<bool, Error>,
) -> Result<SignIn, Error> {
    let binding = json!(identity);
    let key = identifier(&binding);
    // Hash a generated secret outside the write transaction. Re-resolve after locking, as a
    // simultaneous link or provisioning request may already have assigned this subject.
    let hash = if assigned(&state.db, &key, &binding).await?.is_none()
        && registration(&state.config().await?)?
    {
        Some(account::hash_secret(super::random()).await?)
    } else {
        None
    };
    let name_update = if profile.as_ref().is_some_and(|p| p.login_name.is_some()) {
        Some(state.rooms.prepare_name_update().await)
    } else {
        None
    };
    let tx = state.db.begin().await?;
    lock_links(&tx).await?;
    let linked = assigned(&tx, &key, &binding).await?;
    let name = linked.as_deref().unwrap_or(&key);
    if name == state.owner {
        return Err(Error::forbidden());
    }
    storage::lock_viewer(&tx, name).await?;
    let cfg = storage::locked_config(&tx).await?;
    let allowed = registration(&cfg)?;
    let row = viewer::Entity::find_by_id(name).one(&tx).await?;
    if linked.is_some() {
        if row.is_none_or(|v| v.banned || v.hash == account::parental::CHILD_VIEWER) {
            return Err(Error::forbidden());
        }
    } else {
        if !allowed
            || row.is_some()
            || cfg
                .pointer("/UserConfig/Users")
                .and_then(Value::as_array)
                .is_some_and(|users| users.iter().any(|u| u["username"] == name))
            || entry::Entity::find()
                .filter(entry::Column::Username.eq(name))
                .one(&tx)
                .await?
                .is_some()
        {
            return Err(Error::forbidden());
        }
        let admin = identity[0] == "oidc"
            && super::bootstrap::claim(&tx, &state.owner, identity[1]).await?;
        state
            .licenses
            .reserve_account(&tx, &state.owner, site)
            .await?;
        if account::login_name::unavailable(&tx, name, None).await? {
            return Err(Error::forbidden());
        }
        viewer::ActiveModel {
            username: Set(name.into()),
            hash: Set(hash.ok_or_else(Error::forbidden)?),
            admin: Set(admin),
            banned: Set(false),
            created: Set(account::now()),
            ..Default::default()
        }
        .insert(&tx)
        .await?;
        storage::put(&tx, name, KIND, "subject", binding).await?;
        account::permissions::new_viewer(&tx, name, None).await?;
    }
    let mut name_conflict = false;
    let mut seeded_name = None;
    // A linked identity authenticates an existing local account. Import initial profile fields
    // only for an account originally created by this identity.
    if let Some(profile) = profile
        && name == key
        && storage::item(&tx, name, KIND, "subject").await?.is_some()
    {
        if let Some(login_name) = profile.login_name {
            let row = viewer::Entity::find_by_id(name)
                .one(&tx)
                .await?
                .ok_or_else(Error::forbidden)?;
            match account::login_name::seed_from_provider(&tx, &row, &login_name).await? {
                ProviderNameSeed::Seeded => seeded_name = Some(login_name),
                ProviderNameSeed::NewConflict => name_conflict = true,
                ProviderNameSeed::Unchanged => {}
            }
        }
        if let Some(nickname) = profile.nickname {
            account::profile::seed_provider_nickname(&tx, name, &nickname).await?;
        }
    }
    let token = account::issue_session(&tx, name, "f.").await?;
    account::stats::note_login(&tx, name, account::now()).await?;
    tx.commit().await?;
    if let Some((name_update, login_name)) = name_update.zip(seeded_name) {
        name_update.publish(name, &login_name);
    }
    Ok(SignIn {
        response: account::with_cookie(json!({"ok":true}), &token, account::SESSION_SECONDS)?,
        name_conflict,
    })
}

pub(in crate::account) fn validate_backup(
    entries: &[entry::Model],
    source_owner: &str,
    owner: &str,
) -> Result<(), Error> {
    let mut subjects = std::collections::HashSet::new();
    let invalid = || Error::bad("Invalid or duplicate external identity in backup");
    for row in entries.iter().filter(|r| r.kind == KIND) {
        if row.key == account::credentials::LOCAL {
            if row.value != true || !row.username.starts_with("ext-") {
                return Err(invalid());
            }
            continue;
        }
        let fields: [String; 3] =
            serde_json::from_value(row.value.clone()).map_err(|_| invalid())?;
        let [method, issuer, subject] = &fields;
        let valid = match method.as_str() {
            "oidc" => {
                super::config::https_url(issuer).is_some_and(|u| u.query().is_none())
                    && subject.is_ascii()
                    && !subject.is_empty()
                    && subject.len() <= 255
            }
            "telegram" => [issuer, subject].iter().all(|v| {
                v.parse::<u64>()
                    .is_ok_and(|n| n > 0 && n.to_string() == v.as_str())
            }),
            _ => false,
        };
        let key = identifier(&row.value);
        if !valid
            || row.username == source_owner
            || row.username == owner
            || !subjects.insert(key.clone())
            || if row.key == "subject" {
                row.username != key
            } else {
                method != "oidc" || row.key != key
            }
        {
            return Err(invalid());
        }
    }
    Ok(())
}
