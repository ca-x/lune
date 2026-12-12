//! Store only exceptions to each plugin’s default, one SQL row per account and plugin.

use crate::{
    Error,
    storage::{
        self,
        entities::{entry, viewer},
    },
};
use axum::http::HeaderMap;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter, QuerySelect,
    TransactionTrait,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub(crate) const KIND: &str = "plugin_disabled";
pub(crate) const OPT_IN: &str = "plugin_enabled";

pub(super) fn default_enabled(id: &str) -> bool {
    !matches!(
        id,
        "nas-library"
            | "magnet-player"
            | "bing-wallpaper"
            | crate::resource_search::PLUGIN_ID
            | crate::account::parental::PLUGIN_ID
            | crate::plugin_market::CONTENT
            | crate::plugin_market::HLS
            | crate::plugin_market::hls::OPTION
            | crate::openlist::ID
            | crate::openlist::XIAOYA
            | crate::cloud_drives::DROPBOX
            | crate::cloud_drives::PAN123
            | crate::player_tools::ARCHIVE_PLUGIN
            | crate::rooms::PLUGIN_ID
            | crate::discovery::AI_PLUGIN_ID
    )
}

fn preference_kind(id: &str) -> &'static str {
    if default_enabled(id) { KIND } else { OPT_IN }
}

fn rows(user: &str) -> sea_orm::Select<entry::Entity> {
    entry::Entity::find()
        .filter(entry::Column::Username.eq(user))
        .filter(entry::Column::Kind.is_in([KIND, OPT_IN]))
}

// Source IDs may contain arbitrary Unicode. Keep the index bounded and the original ID lossless.
pub(crate) fn key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

pub(crate) fn valid_backup_entry(kind: &str, stored_key: &str, value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        !id.is_empty()
            && (kind == preference_kind(id)
                || (kind == KIND && id == crate::resource_search::PLUGIN_ID))
            && key(id) == stored_key
    })
}

fn stored_id(row: entry::Model) -> Result<String, DbErr> {
    if valid_backup_entry(&row.kind, &row.key, &row.value)
        && let Value::String(id) = row.value
    {
        return Ok(id);
    }
    Err(DbErr::Custom("invalid stored plugin preference".into()))
}

/// Read all deviations from defaults in one database snapshot, independent of catalog size.
pub(super) async fn exceptions(
    db: &impl ConnectionTrait,
    user: &str,
) -> Result<HashSet<String>, DbErr> {
    rows(user)
        .all(db)
        .await?
        .into_iter()
        .filter_map(|row| {
            let opt_in = row.kind == OPT_IN;
            match stored_id(row) {
                Ok(id) if opt_in != default_enabled(&id) => Some(Ok(id)),
                Ok(_) => None, // An old resource-search opt-out already matches the new default.
                Err(error) => Some(Err(error)),
            }
        })
        .collect()
}

pub(super) async fn disabled(
    db: &impl ConnectionTrait,
    user: &str,
) -> Result<HashSet<String>, DbErr> {
    let mut result = exceptions(db, user).await?;
    result.retain(|id| default_enabled(id));
    Ok(result)
}

pub(crate) async fn enabled(
    db: &impl ConnectionTrait,
    user: &str,
    id: &str,
) -> Result<bool, DbErr> {
    let entries = rows(user)
        .filter(entry::Column::Key.eq(key(id)))
        .all(db)
        .await?;
    let default_on = default_enabled(id);
    let mut has_exception = false;
    for row in entries {
        has_exception |= row.kind == preference_kind(id);
        if stored_id(row)? != id {
            return Err(DbErr::Custom("invalid stored plugin preference".into()));
        }
    }
    Ok(default_on != has_exception)
}

pub(crate) async fn set_enabled(
    db: &DatabaseConnection,
    user: &str,
    id: &str,
    enabled: bool,
    headers: &HeaderMap,
) -> Result<(), Error> {
    if id.is_empty() {
        return Err(Error::bad("插件标识不能为空"));
    }
    let tx = db.begin().await?;
    if tx.get_database_backend() == sea_orm::DbBackend::Sqlite
        && id == crate::account::parental::PLUGIN_ID
    {
        tx.execute_unprepared("UPDATE viewers SET created=created WHERE 0")
            .await?;
    }
    // PostgreSQL coordinates this with account deletion and bans. SQLite serializes writes
    // on the application's one connection. Return success only after the commit.
    let banned: Option<bool> = viewer::Entity::find_by_id(user)
        .select_only()
        .column(viewer::Column::Banned)
        .lock_exclusive()
        .into_tuple()
        .one(&tx)
        .await?;
    match banned {
        None => return Err(Error::unauthorized()),
        Some(true) => return Err(Error::forbidden()),
        Some(false) => {}
    }
    crate::account::lock_live_session(&tx, user, headers).await?;
    let key = key(id);
    let default_on = default_enabled(id);
    let kind = preference_kind(id);
    let mut remove = entry::Entity::delete_many()
        .filter(entry::Column::Username.eq(user))
        .filter(entry::Column::Key.eq(&key))
        .filter(entry::Column::Kind.is_in([KIND, OPT_IN]));
    if enabled != default_on {
        remove = remove.filter(entry::Column::Kind.ne(kind));
    }
    remove.exec(&tx).await?;
    if enabled != default_on {
        storage::put(&tx, user, kind, &key, Value::String(id.to_owned())).await?;
    }
    if id == crate::account::parental::PLUGIN_ID && !enabled {
        crate::account::parental::revoke_all(&tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, Set};

    async fn user_with_session(db: &DatabaseConnection, username: &str) -> HeaderMap {
        viewer::ActiveModel {
            username: Set(username.into()),
            hash: Set(String::new()),
            admin: Set(false),
            banned: Set(username == "blocked"),
            created: Set(0),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        let token = format!("{:064x}", rand::random::<u128>());
        headers.insert(
            axum::http::header::COOKIE,
            format!("user_auth={token}").parse().unwrap(),
        );
        storage::entities::session::ActiveModel {
            username: Set(username.into()),
            digest: Set(crate::account::session_digest(&headers).unwrap()),
            expires: Set(i64::MAX),
        }
        .insert(db)
        .await
        .unwrap();
        headers
    }

    #[tokio::test]
    async fn search_defaults_off_even_with_a_legacy_opt_out() {
        let db = storage::connect("sqlite::memory:").await.unwrap();
        let legacy = user_with_session(&db, "legacy").await;
        user_with_session(&db, "new").await;
        let id = crate::resource_search::PLUGIN_ID;
        let stored_key = key(id);
        let value = Value::String(id.into());
        assert!(valid_backup_entry(KIND, &stored_key, &value));
        storage::put(&db, "legacy", KIND, &stored_key, value)
            .await
            .unwrap();
        assert!(exceptions(&db, "legacy").await.unwrap().is_empty());
        assert!(!enabled(&db, "legacy", id).await.unwrap());
        assert!(!enabled(&db, "new", id).await.unwrap());

        set_enabled(&db, "legacy", id, true, &legacy).await.unwrap();
        assert!(enabled(&db, "legacy", id).await.unwrap());
        assert!(exceptions(&db, "legacy").await.unwrap().contains(id));
        assert!(
            storage::item(&db, "legacy", KIND, &stored_key)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!enabled(&db, "new", id).await.unwrap());
    }

    #[tokio::test]
    async fn preferences_are_sparse_idempotent_isolated_and_removed_with_the_owner() {
        let db = storage::connect("sqlite::memory:").await.unwrap();
        let alice = user_with_session(&db, "one").await;
        let bob = user_with_session(&db, "two").await;
        let blocked = user_with_session(&db, "blocked").await;
        let id = format!("cms:测试:{}?@", "源".repeat(1050));
        assert!(disabled(&db, "one").await.unwrap().is_empty());
        assert!(enabled(&db, "one", &id).await.unwrap());
        let (a, b, c, d) = tokio::join!(
            set_enabled(&db, "one", &id, false, &alice),
            set_enabled(&db, "one", &id, false, &alice),
            set_enabled(&db, "one", "smart-source", false, &alice),
            set_enabled(&db, "two", "smart-source", false, &bob)
        );
        for result in [a, b, c, d] {
            result.unwrap();
        }
        assert!(!enabled(&db, "one", &id).await.unwrap());
        assert!(enabled(&db, "two", &id).await.unwrap());
        assert_eq!(
            disabled(&db, "one").await.unwrap(),
            HashSet::from([id.clone(), "smart-source".into()])
        );
        assert_eq!(
            disabled(&db, "two").await.unwrap(),
            HashSet::from(["smart-source".into()])
        );
        for _ in 0..2 {
            set_enabled(&db, "one", "smart-source", true, &alice)
                .await
                .unwrap();
        }
        assert!(enabled(&db, "one", "smart-source").await.unwrap());
        assert_eq!(
            disabled(&db, "one").await.unwrap(),
            HashSet::from([id.clone()])
        );
        let tx = db.begin().await.unwrap();
        let one = viewer::Entity::find_by_id("one")
            .one(&tx)
            .await
            .unwrap()
            .unwrap();
        storage::remove_viewer(&tx, one).await.unwrap();
        tx.commit().await.unwrap();
        assert!(disabled(&db, "one").await.unwrap().is_empty());
        for enabled in [false, true] {
            assert_eq!(
                set_enabled(&db, "one", &id, enabled, &alice)
                    .await
                    .unwrap_err()
                    .0,
                axum::http::StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                set_enabled(&db, "blocked", &id, enabled, &blocked)
                    .await
                    .unwrap_err()
                    .0,
                axum::http::StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            disabled(&db, "two").await.unwrap(),
            HashSet::from(["smart-source".into()])
        );
        let recreated = user_with_session(&db, "one").await;
        assert_eq!(
            set_enabled(&db, "one", &id, false, &alice)
                .await
                .unwrap_err()
                .0,
            axum::http::StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            set_enabled(&db, "one", &id, false, &bob)
                .await
                .unwrap_err()
                .0,
            axum::http::StatusCode::UNAUTHORIZED
        );
        assert!(enabled(&db, "one", &id).await.unwrap());
        set_enabled(&db, "one", &id, false, &recreated)
            .await
            .unwrap();
        assert!(!enabled(&db, "one", &id).await.unwrap());
        assert!(valid_backup_entry(
            KIND,
            &key(&id),
            &Value::String(id.clone())
        ));
        assert!(!valid_backup_entry(KIND, &key("other"), &Value::String(id)));
        assert!(!valid_backup_entry(KIND, &key(""), &Value::Bool(false)));
    }
}
