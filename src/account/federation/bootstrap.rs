//! This deployment-local grant is created before the built-in recovery owner exists.
use super::config::providers;
use crate::storage::{
    self,
    entities::{setting, viewer},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait};
use serde_json::json;

const KEY: &str = "oidc_first_administrator";

pub(in crate::account) async fn initialize(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    if viewer::Entity::find().one(tx).await?.is_some() {
        return Ok(());
    }
    let cfg = storage::config(tx).await?.unwrap_or_default();
    let eligible: Vec<_> = providers(&cfg)
        .into_iter()
        .filter(|p| super::config::registration(&cfg, p.enable_registration))
        .map(|p| p.issuer)
        .collect();
    if !eligible.is_empty()
        && cfg
            .pointer("/UserConfig/Users")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
    {
        storage::seed_setting(tx, KEY, json!(eligible)).await?;
    }
    Ok(())
}

pub(in crate::account) async fn close(db: &impl ConnectionTrait) -> Result<bool, DbErr> {
    Ok(setting::Entity::delete_by_id(KEY)
        .exec(db)
        .await?
        .rows_affected
        == 1)
}

pub(super) async fn claim(
    tx: &DatabaseTransaction,
    owner: &str,
    issuer: &str,
) -> Result<bool, DbErr> {
    use sea_orm::{ColumnTrait, QueryFilter};
    let eligible = storage::setting_value(tx, KEY)
        .await?
        .and_then(|v| v.as_array().map(|a| a.iter().any(|s| s == issuer)))
        .unwrap_or(false);
    if !eligible
        || viewer::Entity::find()
            .filter(viewer::Column::Username.ne(owner))
            .one(tx)
            .await?
            .is_some()
    {
        return Ok(false);
    }
    close(tx).await
}
