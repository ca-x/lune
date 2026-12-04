//! Login names are mutable. Viewer keys continue to identify accounts throughout the application.
use super::{Reply, User, profile, validate_name};
use crate::{
    AppState, Error,
    storage::{self, entities::viewer},
};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use rand::{rngs::OsRng, seq::SliceRandom};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::Set,
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, EntityTrait,
    QueryFilter, QuerySelect, SqlErr, TransactionTrait,
    sea_query::{Expr, ExprTrait},
};
use serde::Deserialize;
use serde_json::json;
use viewer::NameChange;

fn effective_name() -> Expr {
    Expr::cust("COALESCE(login_name, username)")
}

pub(super) async fn lookup(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<Option<viewer::Model>, DbErr> {
    viewer::Entity::find()
        .filter(
            Condition::any()
                .add(effective_name().eq(name))
                // Keep the old login working after import from a provider until a manual rename.
                .add(
                    Condition::all()
                        .add(viewer::Column::Username.eq(name))
                        .add(viewer::Column::NameChange.eq(NameChange::Original)),
                ),
        )
        .one(db)
        .await
}

/// Acquire after the viewer and any configuration locks. All account creations and
/// name assignments participate so a login name cannot race with a new viewer key.
pub(super) async fn lock_namespace(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    if tx.get_database_backend() == DbBackend::Postgres {
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(1279413829, 4)")
            .await?;
    }
    Ok(())
}

pub(super) async fn unavailable(
    db: &impl ConnectionTrait,
    name: &str,
    except: Option<&str>,
) -> Result<bool, DbErr> {
    let mut query = viewer::Entity::find().filter(
        Condition::any()
            .add(effective_name().eq(name))
            .add(viewer::Column::Username.eq(name)),
    );
    if let Some(account) = except {
        query = query.filter(viewer::Column::Username.ne(account));
    }
    Ok(query.one(db).await?.is_some())
}

pub(super) fn is_conflict(error: &DbErr) -> bool {
    matches!(error, DbErr::RecordNotInserted)
        || matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_)))
}

fn name_conflict() -> Error {
    Error(StatusCode::CONFLICT, "该登录用户名已被使用".into())
}

pub(super) enum ProviderNameSeed {
    Unchanged,
    Seeded,
    NewConflict,
}

pub(super) async fn seed_from_provider(
    tx: &DatabaseTransaction,
    viewer: &viewer::Model,
    name: &str,
) -> Result<ProviderNameSeed, DbErr> {
    if viewer.login_name.is_some() || validate_name(name).is_err() {
        return Ok(ProviderNameSeed::Unchanged);
    }
    lock_namespace(tx).await?;
    if unavailable(tx, name, Some(&viewer.username)).await? {
        return Ok(
            if profile::flag_provider_name_conflict(tx, &viewer.username).await? {
                ProviderNameSeed::NewConflict
            } else {
                ProviderNameSeed::Unchanged
            },
        );
    }
    set(tx, viewer, name, NameChange::Original).await?;
    Ok(ProviderNameSeed::Seeded)
}

const COLORS: &[&str] = &[
    "amber", "azure", "beige", "blue", "bronze", "coral", "indigo", "ivory", "jade", "lilac",
    "ochre", "olive", "silver", "teal", "violet", "white",
];
const FRUITS: &[&str] = &[
    "apple",
    "cranberry",
    "fig",
    "grape",
    "guava",
    "kiwi",
    "lemon",
    "lime",
    "mango",
    "melon",
    "papaya",
    "peach",
    "pear",
    "plum",
    "quince",
    "yuzu",
];
fn suggested_names() -> impl Iterator<Item = String> {
    COLORS
        .iter()
        .flat_map(|color| FRUITS.iter().map(move |fruit| format!("{color}_{fruit}")))
}

pub(super) async fn suggestions(db: &impl ConnectionTrait) -> Result<Vec<String>, DbErr> {
    let mut candidates: Vec<_> = suggested_names().collect();
    candidates.shuffle(&mut OsRng);
    let used: std::collections::HashSet<_> = viewer::Entity::find()
        .select_only()
        .column(viewer::Column::Username)
        .column(viewer::Column::LoginName)
        .filter(
            Condition::any()
                .add(viewer::Column::Username.is_in(candidates.iter().cloned()))
                .add(effective_name().is_in(candidates.iter().cloned())),
        )
        .into_tuple::<(String, Option<String>)>()
        .all(db)
        .await?
        .into_iter()
        .flat_map(|(key, alias)| std::iter::once(key).chain(alias))
        .collect();
    Ok(candidates
        .into_iter()
        .filter(|name| !used.contains(name))
        .take(3)
        .collect())
}

async fn set(
    tx: &DatabaseTransaction,
    viewer: &viewer::Model,
    name: &str,
    change: NameChange,
) -> Result<(), DbErr> {
    viewer::ActiveModel {
        username: Set(viewer.username.clone()),
        login_name: Set(Some(name.to_owned())),
        name_change: Set(change),
        ..Default::default()
    }
    .update(tx)
    .await?;
    Ok(())
}

pub(super) enum RenameBy {
    Viewer,
    Admin,
}

/// Call inside a write transaction with the target viewer and name namespace locked.
pub(super) async fn rename(
    tx: &DatabaseTransaction,
    viewer: &viewer::Model,
    name: &str,
    by: RenameBy,
) -> Result<(), Error> {
    if name == viewer.login_name() {
        return Ok(());
    }
    validate_name(name)?;
    let change = match (by, viewer.name_change) {
        (RenameBy::Viewer, NameChange::SelfService) => {
            return Err(Error(StatusCode::CONFLICT, "自助改名机会已使用".into()));
        }
        (RenameBy::Viewer, _) | (RenameBy::Admin, NameChange::SelfService) => {
            NameChange::SelfService
        }
        (RenameBy::Admin, _) => NameChange::Managed,
    };
    if unavailable(tx, name, Some(&viewer.username)).await? {
        return Err(name_conflict());
    }
    set(tx, viewer, name, change).await.map_err(|err| {
        if is_conflict(&err) {
            name_conflict()
        } else {
            err.into()
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    username: String,
}

pub(super) async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(input): Json<Edit>,
) -> Reply {
    profile::check_account(&headers, &user)?;
    if matches!(user.role, "owner" | "child") {
        return Err(Error::forbidden());
    }
    let name_update = state.rooms.prepare_name_update().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    super::lock_live_session(&tx, &user.username, &headers).await?;
    lock_namespace(&tx).await?;
    let viewer = viewer::Entity::find_by_id(&user.username)
        .one(&tx)
        .await?
        .filter(|v| !v.banned && v.hash != super::parental::CHILD_VIEWER)
        .ok_or_else(Error::unauthorized)?;
    let name = input.username.trim();
    rename(&tx, &viewer, name, RenameBy::Viewer).await?;
    tx.commit().await?;
    name_update.publish(&user.username, name);
    Ok(Json(json!({"ok":true})))
}

pub(super) fn validate_backup(
    viewers: &[viewer::Model],
    source_owner: &str,
    owner: &str,
) -> Result<(), Error> {
    let keys: std::collections::HashSet<_> = viewers.iter().map(|v| v.username.as_str()).collect();
    let mut names = std::collections::HashSet::new();
    for viewer in viewers {
        if let Some(login) = &viewer.login_name {
            if viewer.username == source_owner || viewer.hash == super::parental::CHILD_VIEWER {
                return Err(Error::bad("备份中的账号不支持自定义登录用户名"));
            }
            validate_name(login)?;
            if login == owner
                || (login != &viewer.username && keys.contains(login.as_str()))
                || !names.insert(login)
            {
                return Err(name_conflict());
            }
        } else if viewer.name_change != NameChange::Original {
            return Err(Error::bad("备份中的登录用户名记录无效"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn suggestions_skip_both_occupied_login_names_and_reserved_viewer_keys() {
        let db = storage::connect("sqlite::memory:").await.unwrap();
        let free = ["blue_apple", "jade_mango", "silver_fig"];
        let rows = suggested_names()
            .filter(|name| !free.contains(&name.as_str()) && name != "amber_peach")
            .map(|name| viewer::ActiveModel {
                login_name: Set((name == "amber_fig").then(|| "amber_peach".to_owned())),
                username: Set(name),
                hash: Set("unused".into()),
                admin: Set(false),
                banned: Set(false),
                created: Set(0),
                ..Default::default()
            });
        viewer::Entity::insert_many(rows).exec(&db).await.unwrap();
        let mut suggestions = suggestions(&db).await.unwrap();
        suggestions.sort_unstable();
        assert_eq!(suggestions, free);
    }
}
