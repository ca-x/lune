//! Offline drafts retain the deletion generation observed when playback started.
use crate::storage::{self, entities::viewer};
use sea_orm::{ConnectionTrait, DbErr, EntityTrait};
use serde_json::{Value, json};

pub(super) fn random() -> String {
    format!("{:032x}", rand::random::<u128>())
}

pub(super) struct Revision {
    pub token: String,
    pub legacy_time: i64,
}

pub(super) async fn load(
    db: &impl ConnectionTrait,
    user: &str,
    kind: &str,
    key: &str,
) -> Result<Revision, DbErr> {
    let deleted = format!("deleted_{kind}");
    let collection = storage::item(db, user, &deleted, "*")
        .await?
        .unwrap_or_default();
    let item = storage::item(db, user, &deleted, &super::digest(key))
        .await?
        .unwrap_or_default();
    let account = viewer::Entity::find_by_id(user)
        .one(db)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("viewer".into()))?;
    let restored = storage::item(db, user, "library_state", "restore").await?;
    let legacy = |v: &Value| v.as_i64().or_else(|| v["time"].as_i64()).unwrap_or(0);
    Ok(Revision {
        token: super::digest(
            &json!([user, account.created, restored, kind, key, collection, item]).to_string(),
        ),
        legacy_time: legacy(&collection).max(legacy(&item)),
    })
}
