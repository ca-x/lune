//! Persistent NAS sources and their last completely scanned directory trees.
//! Connections and credentials stay server-side. Only the HTTP layer projects public DTOs.
use super::transport;
use crate::{
    Error,
    storage::nas::{item as file, source as origin},
};
use axum::http::StatusCode;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, EntityTrait, ExprTrait, IntoActiveModel, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait,
    sea_query::{Expr, LikeExpr},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

mod archive;
mod scan;
pub(crate) use archive::{Archive, export, restore};
pub(crate) use scan::{scan, scan_status};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub address: String,
    pub username: String,
    pub password: String,
}
impl From<&origin::Model> for Source {
    fn from(s: &origin::Model) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            kind: s.kind.clone(),
            address: s.address.clone(),
            username: s.username.clone(),
            password: s.secret.clone(),
        }
    }
}
fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "NAS entry not found".into())
}
fn stale() -> Error {
    Error(StatusCode::CONFLICT, "NAS source or scan changed".into())
}
fn nonce() -> String {
    format!("{:032x}", rand::random::<u128>())
}
fn validate_source(s: &Source) -> Result<(), Error> {
    if s.id.is_empty()
        || s.id.len() > 128
        || !s
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::bad("Invalid NAS source"));
    }
    transport::validate(s)
}
#[derive(Serialize, sea_orm::FromQueryResult)]
pub(crate) struct SourceSummary {
    id: String,
    name: String,
}

pub(crate) async fn public_sources(db: &DatabaseConnection) -> Result<Vec<SourceSummary>, Error> {
    Ok(origin::Entity::find()
        .select_only()
        .columns([origin::Column::Id, origin::Column::Name])
        .order_by_asc(origin::Column::Name)
        .order_by_asc(origin::Column::Id)
        .into_model()
        .all(db)
        .await?)
}

pub(crate) async fn sources(db: &DatabaseConnection) -> Result<Vec<Source>, Error> {
    Ok(origin::Entity::find()
        .order_by_asc(origin::Column::Name)
        .order_by_asc(origin::Column::Id)
        .all(db)
        .await?
        .iter()
        .map(Source::from)
        .collect())
}
pub(crate) async fn source(db: &DatabaseConnection, id: &str) -> Result<Source, Error> {
    Ok(Source::from(
        &origin::Entity::find_by_id(id)
            .one(db)
            .await?
            .ok_or_else(missing)?,
    ))
}
async fn begin_write(db: &DatabaseConnection) -> Result<DatabaseTransaction, Error> {
    let tx = db.begin().await?;
    if tx.get_database_backend() == DbBackend::Sqlite {
        // Reserve SQLite's writer slot before reading. With two processes a deferred
        // read transaction cannot upgrade to a writer after a competing commit.
        tx.execute_unprepared("UPDATE nas_sources SET ticket = ticket WHERE 0")
            .await?;
    }
    Ok(tx)
}
async fn locked(tx: &DatabaseTransaction, id: &str) -> Result<origin::Model, Error> {
    let q = origin::Entity::find_by_id(id);
    let q = if tx.get_database_backend() == DbBackend::Postgres {
        q.lock_exclusive()
    } else {
        q
    };
    q.one(tx).await?.ok_or_else(missing)
}
fn empty_row(s: &Source) -> origin::Model {
    origin::Model {
        id: s.id.clone(),
        name: s.name.clone(),
        kind: s.kind.clone(),
        address: s.address.clone(),
        username: s.username.clone(),
        secret: s.password.clone(),
        namespace: nonce(),
        ticket: None,
        started: None,
        finished: None,
        error: None,
        counts: serde_json::json!(scan::ScanResult::default()),
    }
}
pub(crate) async fn create_source(db: &DatabaseConnection, s: &Source) -> Result<(), Error> {
    validate_source(s)?;
    let rows = origin::Entity::insert(empty_row(s).into_active_model().reset_all())
        .on_conflict(
            sea_orm::sea_query::OnConflict::column(origin::Column::Id)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    if rows == 0 {
        return Err(stale());
    }
    Ok(())
}
// A PUT never resurrects a source deleted after the HTTP handler resolved it.
pub(crate) async fn put_source_if(
    db: &DatabaseConnection,
    expected: &Source,
    s: &Source,
) -> Result<(), Error> {
    validate_source(s)?;
    let tx = begin_write(db).await?;
    let old = locked(&tx, &s.id).await?;
    if Source::from(&old) != *expected {
        return Err(stale());
    }
    if expected != s {
        let mut new = empty_row(s);
        if old.address == s.address && old.kind == s.kind && old.username == s.username {
            new.namespace = old.namespace;
            new.counts = old.counts;
        } else {
            file::Entity::delete_many()
                .filter(file::Column::SourceId.eq(&s.id))
                .exec(&tx)
                .await?;
        }
        new.into_active_model().reset_all().update(&tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
pub(crate) async fn delete_source(db: &DatabaseConnection, id: &str) -> Result<(), Error> {
    let res = origin::Entity::delete_by_id(id).exec(db).await?;
    if res.rows_affected == 0 {
        return Err(missing());
    }
    Ok(())
}
fn opaque(namespace: &str, path: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(namespace);
    hash.update([0]);
    hash.update(path);
    format!("{:x}", hash.finalize())
}
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|v| !matches!(v, "" | "." | "..") && v.len() <= 255)
}
fn kind(path: &str, is_dir: bool) -> Option<&'static str> {
    if is_dir {
        return Some("folder");
    }
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "avi" | "mov" | "m4v" | "webm" | "ts" | "m2ts" | "mpg" | "mpeg" | "wmv"
        | "flv" | "iso" | "vob" => Some("video"),
        "mp3" | "aac" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "wma" | "alac" | "aiff" => {
            Some("audio")
        }
        _ => None,
    }
}
fn id_from_name(name: &str) -> Option<String> {
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)(?:\[douban(?:id)?[-:= ]([0-9]{1,16})\]|\{douban(?:id)?[-:= ]([0-9]{1,16})\})",
        )
        .expect("static Douban tag regex")
    });
    let mut ids = TAG
        .captures_iter(name)
        .filter_map(|c| c.get(1).or(c.get(2)).map(|v| v.as_str()));
    let id = ids.next()?;
    (!id.starts_with('0') && ids.all(|other| other == id)).then(|| id.to_owned())
}
fn valid_match(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}
// The HTTP projection must explicitly select fields; paths never derive Serialize here.
pub(crate) struct Item {
    pub id: String,
    pub source_id: String,
    pub path: String,
    pub name: String,
    pub kind: String,
    pub is_dir: bool,
    pub parent_id: Option<String>,
    pub size: i64,
    pub douban_id: Option<String>,
    pub match_overridden: bool,
}
impl From<file::Model> for Item {
    fn from(v: file::Model) -> Self {
        let match_overridden = v.manual_match.is_some();
        let douban_id = if v.kind == "video" {
            v.manual_match
                .or_else(|| id_from_name(&v.name))
                .filter(|id| !id.is_empty())
        } else {
            None
        };
        Self {
            id: v.id,
            source_id: v.source_id,
            path: v.path,
            name: v.name,
            is_dir: v.kind == "folder",
            kind: v.kind,
            parent_id: v.parent_id,
            size: v.size,
            douban_id,
            match_overridden,
        }
    }
}
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub total: u64,
}
pub(crate) async fn item_by_id(db: &DatabaseConnection, id: &str) -> Result<Item, Error> {
    Ok(file::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or_else(missing)?
        .into())
}
pub(crate) async fn item(
    db: &DatabaseConnection,
    source_id: &str,
    id: &str,
) -> Result<Item, Error> {
    let i = item_by_id(db, id).await?;
    if i.source_id != source_id {
        return Err(missing());
    }
    Ok(i)
}
#[derive(Serialize)]
pub(super) struct FolderLink {
    id: String,
    name: String,
}

pub(super) async fn folder_path(
    db: &DatabaseConnection,
    source: &str,
    id: &str,
) -> Result<Vec<FolderLink>, Error> {
    let tx = crate::account::read_snapshot(db).await?;
    let mut folder = Some(id.to_owned());
    let mut trail = Vec::new();
    while let Some(id) = folder {
        if trail.len() >= 65 {
            return Err(missing());
        }
        let (id, name, parent) = file::Entity::find_by_id(id)
            .filter(file::Column::SourceId.eq(source))
            .filter(file::Column::Kind.eq("folder"))
            .select_only()
            .columns([file::Column::Id, file::Column::Name, file::Column::ParentId])
            .into_tuple::<(String, String, Option<String>)>()
            .one(&tx)
            .await?
            .ok_or_else(missing)?;
        trail.push(FolderLink { id, name });
        folder = parent;
    }
    tx.commit().await?;
    trail.reverse();
    Ok(trail)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BrowseMode {
    All,
    Folders,
}

pub(super) async fn page(
    db: &DatabaseConnection,
    id: &str,
    parent: Option<&str>,
    q: &str,
    offset: u64,
    limit: u64,
    mode: BrowseMode,
) -> Result<Page, Error> {
    if !(1..=200).contains(&limit) || offset > i64::MAX as u64 || q.len() > 512 {
        return Err(Error::bad("Invalid NAS page"));
    }
    let tx = crate::account::read_snapshot(db).await?;
    if origin::Entity::find_by_id(id)
        .select_only()
        .column(origin::Column::Id)
        .into_tuple::<String>()
        .one(&tx)
        .await?
        .is_none()
    {
        return Err(missing());
    }
    let mut rows = file::Entity::find().filter(file::Column::SourceId.eq(id));
    if mode == BrowseMode::Folders {
        rows = rows.filter(file::Column::Kind.eq("folder"));
    }
    let q = q.trim();
    if !q.is_empty() {
        let pattern = q
            .to_lowercase()
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        rows = rows.filter(
            Expr::col(file::Column::SearchName)
                .like(LikeExpr::new(format!("%{pattern}%")).escape('!')),
        );
    } else if let Some(parent) = parent {
        if file::Entity::find_by_id(parent)
            .filter(file::Column::SourceId.eq(id))
            .filter(file::Column::Kind.eq("folder"))
            .count(&tx)
            .await?
            != 1
        {
            return Err(missing());
        }
        rows = rows.filter(file::Column::ParentId.eq(parent));
    } else {
        rows = rows.filter(file::Column::ParentId.is_null());
    }
    let total = rows.clone().count(&tx).await?;
    let items = rows
        .order_by_asc(file::Column::Name)
        .order_by_asc(file::Column::Id)
        .offset(offset)
        .limit(limit)
        .all(&tx)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    tx.commit().await?;
    Ok(Page { items, total })
}
pub(crate) async fn set_match_guarded(
    state: &crate::AppState,
    user: &crate::account::User,
    headers: &axum::http::HeaderMap,
    source_id: &str,
    id: &str,
    douban_id: Option<&str>,
) -> Result<(), Error> {
    use crate::{account, plugins::preferences, storage};
    use storage::entities::viewer;
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    let tx = begin_write(&state.db).await?;
    let banned: Option<bool> = viewer::Entity::find_by_id(&user.username)
        .select_only()
        .column(viewer::Column::Banned)
        .lock_exclusive()
        .into_tuple()
        .one(&tx)
        .await?;
    if banned.ok_or_else(Error::unauthorized)? {
        return Err(Error::forbidden());
    }
    account::lock_live_session(&tx, &user.username, headers).await?;
    let config = storage::locked_config(&tx).await?;
    let catalog = state.plugins.service::<crate::discovery::DoubanCatalog>()?;
    if !catalog.configured(&config)
        || !preferences::enabled(&tx, &user.username, "nas-library").await?
        || !preferences::enabled(&tx, &user.username, "douban-catalog").await?
    {
        return Err(Error::forbidden());
    }
    write_match(&tx, source_id, id, douban_id).await?;
    tx.commit().await?;
    Ok(())
}

async fn write_match(
    tx: &DatabaseTransaction,
    source_id: &str,
    id: &str,
    douban_id: Option<&str>,
) -> Result<(), Error> {
    if douban_id.is_some_and(|s| !valid_match(s)) {
        return Err(Error::bad("Invalid Douban ID"));
    }
    locked(tx, source_id).await?;
    let res = file::Entity::update_many()
        .col_expr(
            file::Column::ManualMatch,
            Expr::value(douban_id.unwrap_or_default()),
        )
        .filter(file::Column::SourceId.eq(source_id))
        .filter(file::Column::Id.eq(id))
        .filter(file::Column::Kind.eq("video"))
        .exec(tx)
        .await?;
    if res.rows_affected != 1 {
        return Err(missing());
    }
    Ok(())
}

pub(crate) async fn media(
    db: &DatabaseConnection,
    source_id: &str,
    id: &str,
) -> Result<(Source, Item), Error> {
    let tx = crate::account::read_snapshot(db).await?;
    let s = origin::Entity::find_by_id(source_id)
        .one(&tx)
        .await?
        .ok_or_else(missing)?;
    let i = file::Entity::find_by_id(id)
        .filter(file::Column::SourceId.eq(source_id))
        .one(&tx)
        .await?
        .ok_or_else(missing)?;
    tx.commit().await?;
    Ok((Source::from(&s), i.into()))
}
