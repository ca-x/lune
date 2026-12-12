//! Persistent site configuration, accounts, sessions and each viewer's library.

pub(crate) mod entities;
pub(crate) mod nas;
pub(crate) mod parental;
use entities::{entry, invite, session, setting, viewer};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DatabaseTransaction, DbBackend, DbErr, EntityTrait, ModelTrait, QueryFilter, Schema,
    TransactionTrait,
};
use serde_json::{Map, Value};

const SCHEMA_VERSION: u64 = 8;

pub(crate) async fn connect(url: &str) -> anyhow::Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(url);
    if url.starts_with("sqlite:") {
        // Keep read-modify-write transactions serial across tasks, including in-memory tests.
        use sea_orm::sqlx::sqlite::{SqliteJournalMode, SqliteSynchronous};
        options
            .max_connections(1)
            .min_connections(1)
            .map_sqlx_sqlite_opts(|opts| {
                opts.journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Full)
                    .foreign_keys(true)
                    .busy_timeout(std::time::Duration::from_secs(5))
            });
    }
    options.sqlx_logging(false);
    let db = Database::connect(options).await?;
    let tx = db.begin().await?;
    migrate(&tx).await?;
    tx.commit().await?;
    Ok(db)
}

async fn migrate(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    let backend = tx.get_database_backend();
    // Serialize competing first boots before either instance examines the schema.
    if backend == DbBackend::Postgres {
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(1279413829, 1)")
            .await?;
    }
    let schema = Schema::new(backend);
    tx.execute_raw(
        backend.build(
            schema
                .create_table_from_entity(setting::Entity)
                .if_not_exists(),
        ),
    )
    .await?;
    let current = setting::Entity::find_by_id("schema_version")
        .one(tx)
        .await?;
    match current.as_ref().map(|row| row.value.as_u64()) {
        Some(Some(SCHEMA_VERSION)) => return Ok(()),
        Some(Some(2..=7)) => {}
        None | Some(Some(1)) => migrate_base(tx, &schema).await?,
        _ => return Err(DbErr::Custom("数据库版本不兼容".into())),
    }
    let version = current
        .and_then(|row| row.value.as_u64())
        .unwrap_or_default();
    if version < 6 {
        parental::migrate(tx, &schema).await?;
        migrate_login_names(tx).await?;
    }
    if version < 7 {
        nas::migrate_browse_projection(tx).await?;
    }
    tx.execute_raw(
        backend.build(
            schema
                .create_table_from_entity(parental::logout::Entity)
                .if_not_exists(),
        ),
    )
    .await?;
    save_setting(tx, "schema_version", &SCHEMA_VERSION.into()).await
}

async fn migrate_login_names(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    use sea_orm::Statement;
    match tx.get_database_backend() {
        DbBackend::Postgres => {
            tx.execute_unprepared(
                "ALTER TABLE viewers ADD COLUMN IF NOT EXISTS login_name TEXT, ADD COLUMN IF NOT EXISTS name_change INTEGER NOT NULL DEFAULT 0",
            )
            .await?;
        }
        _ => {
            if tx
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT name FROM pragma_table_info('viewers') WHERE name = 'login_name'",
                ))
                .await?
                .is_none()
            {
                tx.execute_unprepared("ALTER TABLE viewers ADD COLUMN login_name TEXT")
                    .await?;
                tx.execute_unprepared(
                    "ALTER TABLE viewers ADD COLUMN name_change INTEGER NOT NULL DEFAULT 0",
                )
                .await?;
            }
        }
    }
    tx.execute_unprepared(
        "CREATE UNIQUE INDEX IF NOT EXISTS viewers_effective_login_name ON viewers ((COALESCE(login_name, username)))",
    )
    .await?;
    Ok(())
}

async fn migrate_base(tx: &DatabaseTransaction, schema: &Schema) -> Result<(), DbErr> {
    let backend = tx.get_database_backend();
    for mut table in [
        schema.create_table_from_entity(viewer::Entity),
        schema.create_table_from_entity(session::Entity),
        schema.create_table_from_entity(entry::Entity),
        schema.create_table_from_entity(invite::Entity),
        schema.create_table_from_entity(nas::source::Entity),
        schema.create_table_from_entity(nas::item::Entity),
    ] {
        tx.execute_raw(backend.build(table.if_not_exists())).await?;
    }
    for mut index in schema.create_index_from_entity(session::Entity) {
        tx.execute_raw(backend.build(index.if_not_exists())).await?;
    }
    tx.execute_raw(
        backend.build(
            sea_orm::sea_query::Index::create()
                .name("nas_items_parent_name")
                .table(nas::item::Entity)
                .col(nas::item::Column::SourceId)
                .col(nas::item::Column::ParentId)
                .col(nas::item::Column::Name)
                .col(nas::item::Column::Id)
                .if_not_exists(),
        ),
    )
    .await?;
    Ok(())
}

pub(crate) async fn seed_config(db: &impl ConnectionTrait, value: Value) -> Result<(), DbErr> {
    seed_setting(db, "config", value).await
}

pub(crate) async fn seed_setting(
    db: &impl ConnectionTrait,
    key: &str,
    value: Value,
) -> Result<(), DbErr> {
    setting::Entity::insert(setting::ActiveModel {
        key: Set(key.into()),
        value: Set(value),
    })
    .on_conflict(
        OnConflict::column(setting::Column::Key)
            .do_nothing()
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}

pub(crate) async fn locked_config(tx: &DatabaseTransaction) -> Result<Value, DbErr> {
    use sea_orm::QuerySelect;
    let query = setting::Entity::find_by_id("config");
    let query = if tx.get_database_backend() == DbBackend::Postgres {
        query.lock_exclusive()
    } else {
        query
    };
    Ok(query
        .one(tx)
        .await?
        .map_or_else(|| Value::Object(Map::new()), |v| v.value))
}
pub(crate) async fn config(db: &impl ConnectionTrait) -> Result<Option<Value>, DbErr> {
    setting_value(db, "config").await
}
pub(crate) async fn setting_value(
    db: &impl ConnectionTrait,
    key: &str,
) -> Result<Option<Value>, DbErr> {
    Ok(setting::Entity::find_by_id(key)
        .one(db)
        .await?
        .map(|row| row.value))
}
pub(crate) async fn save_config(db: &impl ConnectionTrait, value: &Value) -> Result<(), DbErr> {
    save_setting(db, "config", value).await
}
pub(crate) async fn save_setting(
    db: &impl ConnectionTrait,
    key: &str,
    value: &Value,
) -> Result<(), DbErr> {
    setting::Entity::insert(setting::ActiveModel {
        key: Set(key.into()),
        value: Set(value.clone()),
    })
    .on_conflict(
        OnConflict::column(setting::Column::Key)
            .update_column(setting::Column::Value)
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}

fn entries(username: &str, kind: &str) -> sea_orm::Select<entry::Entity> {
    entry::Entity::find()
        .filter(entry::Column::Username.eq(username))
        .filter(entry::Column::Kind.eq(kind))
}
pub(crate) async fn items(
    db: &impl ConnectionTrait,
    username: &str,
    kind: &str,
) -> Result<Map<String, Value>, DbErr> {
    let rows = entries(username, kind).all(db).await?;
    Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
}
pub(crate) async fn item(
    db: &impl ConnectionTrait,
    username: &str,
    kind: &str,
    key: &str,
) -> Result<Option<Value>, DbErr> {
    Ok(entries(username, kind)
        .filter(entry::Column::Key.eq(key))
        .one(db)
        .await?
        .map(|row| row.value))
}
pub(crate) async fn put(
    db: &impl ConnectionTrait,
    username: &str,
    kind: &str,
    key: &str,
    value: Value,
) -> Result<(), DbErr> {
    entry::Entity::insert(entry::ActiveModel {
        username: Set(username.into()),
        kind: Set(kind.into()),
        key: Set(key.into()),
        value: Set(value),
    })
    .on_conflict(
        OnConflict::columns([
            entry::Column::Username,
            entry::Column::Kind,
            entry::Column::Key,
        ])
        .update_column(entry::Column::Value)
        .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}
pub(crate) async fn remove(
    db: &impl ConnectionTrait,
    username: &str,
    kind: &str,
    key: Option<&str>,
) -> Result<(), DbErr> {
    let mut query = entry::Entity::delete_many()
        .filter(entry::Column::Username.eq(username))
        .filter(entry::Column::Kind.eq(kind));
    if let Some(key) = key {
        query = query.filter(entry::Column::Key.eq(key));
    }
    query.exec(db).await?;
    Ok(())
}
pub(crate) async fn remove_viewer(
    db: &impl ConnectionTrait,
    viewer: viewer::Model,
) -> Result<(), DbErr> {
    entry::Entity::delete_many()
        .filter(entry::Column::Username.eq(&viewer.username))
        .exec(db)
        .await?;
    viewer.delete(db).await?;
    Ok(())
}

/// Serialize changes to one user's JSON records across PostgreSQL connections.
pub(crate) async fn lock_viewer(db: &DatabaseTransaction, user: &str) -> Result<(), DbErr> {
    use sea_orm::QuerySelect;
    if db.get_database_backend() == DbBackend::Postgres {
        viewer::Entity::find_by_id(user)
            .lock_exclusive()
            .one(db)
            .await?;
    }
    Ok(())
}
