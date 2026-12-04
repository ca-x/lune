//! The deployment record is the authority for ownership, including across restarts.
use super::{credentials, federation, hash_secret, login_name, revoke, verify};
use crate::{AppState, storage, storage::entities::viewer};
use anyhow::{Context, ensure};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DatabaseTransaction, DbBackend, DbErr,
    EntityTrait, TransactionTrait,
};
use serde_json::{Value, json};

const OWNER: &str = "owner_deployment";
const RESET: &str = "deployment_credential_reset";

pub(crate) struct Deployment {
    pub(super) username: Option<String>,
    pub(super) secret: Option<String>,
    pub(super) reset: bool,
}

impl Deployment {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        let value = |key| std::env::var(key).ok().filter(|s| !s.trim().is_empty());
        let reset = match value("LUNE_RESET_PASSWORD").as_deref() {
            None | Some("false") => false,
            Some("true") => true,
            _ => anyhow::bail!("LUNE_RESET_PASSWORD must be true or false"),
        };
        let deployment = Self {
            username: value("USERNAME"),
            secret: value("PASSWORD"),
            reset,
        };
        let name = deployment.username.as_deref();
        if reset {
            ensure!(
                name.is_some_and(|name| name.len() <= 256),
                "LUNE_RESET_PASSWORD requires a USERNAME of at most 256 bytes"
            );
            let secret = deployment
                .secret
                .as_deref()
                .context("LUNE_RESET_PASSWORD requires PASSWORD")?;
            validate_recovery_secret(secret).map_err(|error| anyhow::anyhow!(error.1))?;
        }
        Ok(deployment)
    }

    pub(crate) async fn resolve(self, state: &AppState) -> anyhow::Result<String> {
        let tx = state.db.begin().await?;
        lock(&tx).await?;
        let record = storage::setting_value(&tx, OWNER).await?;
        let requested = self.username.as_deref().unwrap_or("admin");
        let owner = match record.as_ref() {
            Some(row) => row["username"]
                .as_str()
                .filter(|name| !name.is_empty())
                .context("invalid persisted site owner")?,
            None => requested,
        };
        let current = viewer::Entity::find_by_id(owner).one(&tx).await?;
        if self.reset {
            ensure!(
                current.is_some() && !pending_record(record.as_ref()),
                "password recovery requires an initialized site"
            );
            ensure!(
                record.is_some(),
                "start with the original owner credentials before requesting password recovery"
            );
            reset_credential(
                &tx,
                owner,
                requested,
                self.secret
                    .as_deref()
                    .context("missing recovery credential")?,
            )
            .await?;
        } else if pending_record(record.as_ref()) || record.is_none() {
            ensure!(owner.len() <= 256, "USERNAME exceeds 256 bytes");
            if let Some(secret) = &self.secret {
                super::validate_owner_credentials(owner, secret)?;
            }
            if let Some(existing) = current {
                // A pre-deployment-record database can be adopted with its original credential.
                let secret = self
                    .secret
                    .context("supply the original local owner credentials for this database")?;
                ensure!(
                    existing.hash != super::parental::CHILD_VIEWER
                        && !existing.banned
                        && verify(secret, existing.hash).await?,
                    "could not verify the original local owner credentials"
                );
                set_owner(&tx, owner).await?;
            } else {
                ensure!(
                    viewer::Entity::find().one(&tx).await?.is_none(),
                    "could not identify the site owner in this database"
                );
                if let Some(secret) = self.secret {
                    ensure!(
                        self.username.as_deref().is_none_or(|name| name == owner),
                        "use the existing setup username or leave USERNAME empty"
                    );
                    super::create(&tx, owner, hash_secret(secret).await?).await?;
                    set_owner(&tx, owner).await?;
                } else {
                    let cfg = storage::config(&tx).await?.unwrap_or_default();
                    ensure!(
                        federation::bootstrap::configured(&cfg),
                        "set PASSWORD or configure trusted OIDC site setup"
                    );
                    storage::seed_setting(&tx, OWNER, json!({"username":owner,"pendingOidc":true}))
                        .await?;
                }
            }
        } else {
            ensure!(
                current.is_some_and(|row| row.hash != super::parental::CHILD_VIEWER),
                "persisted site owner account is missing or invalid"
            );
        }
        if record.is_none() {
            federation::bootstrap::retire_legacy_grant(&tx).await?;
        } else if record.as_ref().is_some_and(|row| row.get("hash").is_some()) {
            // Older versions saved a verifier for environment-based automatic rotation.
            set_owner(&tx, owner).await?;
            federation::bootstrap::retire_legacy_grant(&tx).await?;
        }
        tx.commit().await?;
        Ok(owner.to_owned())
    }
}

pub(super) async fn lock(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    if tx.get_database_backend() == DbBackend::Postgres {
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(1279413829, 2)")
            .await?;
    } else {
        // Start as a writer even with separate SQLite connections to the same file.
        tx.execute_unprepared("UPDATE settings SET key=key WHERE 0")
            .await?;
    }
    Ok(())
}

pub(crate) async fn pending(db: &impl ConnectionTrait) -> Result<bool, DbErr> {
    Ok(pending_record(
        storage::setting_value(db, OWNER).await?.as_ref(),
    ))
}

pub(super) async fn needs_local_credential(db: &impl ConnectionTrait) -> Result<bool, DbErr> {
    Ok(storage::setting_value(db, OWNER)
        .await?
        .is_some_and(|value| value["needsLocalPassword"] == true))
}

pub(super) async fn set_federated_owner(
    tx: &DatabaseTransaction,
    owner: &str,
) -> Result<(), DbErr> {
    storage::save_setting(
        tx,
        OWNER,
        &json!({"username":owner,"needsLocalPassword":true}),
    )
    .await
}

fn pending_record(row: Option<&Value>) -> bool {
    row.is_some_and(|value| value["pendingOidc"] == true)
}

pub(super) async fn set_owner(tx: &DatabaseTransaction, owner: &str) -> Result<(), DbErr> {
    storage::save_setting(tx, OWNER, &json!({"username":owner})).await
}

pub(super) fn validate_recovery_secret(secret: &str) -> Result<(), crate::Error> {
    if secret.trim().chars().count() < 12 || secret.len() > 1024 {
        return Err(crate::Error::bad(
            "Use a password of at least 12 characters and at most 1024 bytes",
        ));
    }
    Ok(())
}

async fn reset_credential(
    tx: &DatabaseTransaction,
    owner: &str,
    name: &str,
    secret: &str,
) -> anyhow::Result<()> {
    validate_recovery_secret(secret).map_err(|error| anyhow::anyhow!(error.1))?;
    let target = login_name::lookup(tx, name)
        .await?
        .filter(|row| row.login_name() == name && row.hash != super::parental::CHILD_VIEWER)
        .context("USERNAME does not match an existing non-child account for password recovery")?;
    storage::lock_viewer(tx, &target.username).await?;
    let current = viewer::Entity::find_by_id(&target.username)
        .one(tx)
        .await?
        .filter(|row| {
            row.created == target.created
                && row.login_name() == name
                && row.hash != super::parental::CHILD_VIEWER
        })
        .context("the intended recovery account changed")?;
    if let Some(previous) = storage::setting_value(tx, RESET).await?
        && previous["login"] == name
        && let Some(hash) = previous["hash"].as_str()
        && verify(secret.into(), hash.into()).await?
    {
        ensure!(
            previous["viewer"] == current.username && previous["created"] == current.created,
            "the previous recovery request referred to a different account"
        );
        return Ok(());
    }
    let hash = hash_secret(secret.into()).await?;
    let key = current.username.clone();
    let created = current.created;
    let mut row: viewer::ActiveModel = current.into();
    row.hash = Set(hash.clone());
    row.update(tx).await?;
    if key == owner && needs_local_credential(tx).await? {
        set_owner(tx, owner).await?;
    }
    credentials::mark_local(tx, &key).await?;
    revoke(tx, &key).await?;
    storage::save_setting(
        tx,
        RESET,
        &json!({"login":name,"viewer":key,"created":created,"hash":hash}),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) async fn initialize(state: &AppState, secret: &str) -> anyhow::Result<()> {
    Deployment {
        username: Some(state.owner.clone()),
        secret: Some(secret.into()),
        reset: false,
    }
    .resolve(state)
    .await?;
    Ok(())
}
