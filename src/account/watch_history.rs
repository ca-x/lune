//! Per-episode progress and the legacy per-title resume pointer share a transaction.
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use serde_json::{Map, Value, json};

use crate::storage::{self, entities::entry};

pub(crate) const KIND: &str = "watch_history";

fn prefix(media: &str) -> String {
    format!("{}:", super::digest(media))
}

pub(crate) fn key(media: &str, episode: u64) -> String {
    format!("{}{episode}", prefix(media))
}

fn stamp(row: &Value) -> i64 {
    row["save_time"].as_i64().unwrap_or_default()
}

pub(super) fn valid_backup(id: &str, row: &Value) -> bool {
    row["media_key"]
        .as_str()
        .and_then(|media| super::library::media_key(media).ok())
        .zip(row["index"].as_u64().filter(|index| *index > 0))
        .is_some_and(|(media, index)| key(media, index) == id && stamp(row) > 0)
}

pub(super) async fn note(
    db: &impl ConnectionTrait,
    user: &str,
    media: &str,
    row: &Value,
) -> Result<(), DbErr> {
    let Some(episode) = row["index"]
        .as_u64()
        .filter(|index| *index > 0 && stamp(row) > 0)
    else {
        return Ok(());
    };
    let id = key(media, episode);
    let previous = storage::item(db, user, KIND, &id).await?;
    if previous
        .as_ref()
        .is_some_and(|old| stamp(old) >= stamp(row))
    {
        return Ok(());
    }
    let mut row = row.clone();
    row["media_key"] = json!(media);
    storage::put(db, user, KIND, &id, row).await
}

pub(super) async fn read(
    db: &impl ConnectionTrait,
    user: &str,
) -> Result<Map<String, Value>, DbErr> {
    let mut history = storage::items(db, user, KIND).await?;
    for (media, mut legacy) in storage::items(db, user, "record").await? {
        if !legacy.is_object() {
            continue;
        }
        let id = key(&media, legacy["index"].as_u64().unwrap_or_default());
        if history
            .get(&id)
            .is_none_or(|row| stamp(row) < stamp(&legacy))
        {
            legacy["media_key"] = json!(media);
            history.insert(id, legacy);
        }
    }
    Ok(history)
}

pub(super) async fn remove(
    db: &impl ConnectionTrait,
    user: &str,
    media: Option<&str>,
) -> Result<(), DbErr> {
    if let Some(media) = media {
        entry::Entity::delete_many()
            .filter(entry::Column::Username.eq(user))
            .filter(entry::Column::Kind.eq(KIND))
            .filter(entry::Column::Key.starts_with(prefix(media)))
            .exec(db)
            .await?;
        return Ok(());
    }
    storage::remove(db, user, KIND, None).await
}

pub(super) async fn remove_episode(
    db: &impl ConnectionTrait,
    user: &str,
    media: &str,
    episode: u64,
) -> Result<(), DbErr> {
    storage::remove(db, user, KIND, Some(&key(media, episode))).await?;
    let current = storage::item(db, user, "record", media).await?;
    if !current.is_some_and(|row| row["index"].as_u64().unwrap_or_default() == episode) {
        return Ok(());
    }
    let remaining = entry::Entity::find()
        .filter(entry::Column::Username.eq(user))
        .filter(entry::Column::Kind.eq(KIND))
        .filter(entry::Column::Key.starts_with(prefix(media)))
        .all(db)
        .await?;
    if let Some(mut row) = remaining.into_iter().map(|row| row.value).max_by_key(stamp) {
        if let Some(fields) = row.as_object_mut() {
            fields.remove("media_key");
        }
        storage::put(db, user, "record", media, row).await
    } else {
        storage::remove(db, user, "record", Some(media)).await
    }
}
