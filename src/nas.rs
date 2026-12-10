//! Account-enabled, same-origin access to the owner's scanned NAS libraries.
use crate::{AppState, Error, account::User, plugins};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

mod audio;
pub(crate) mod index;
mod metadata;
pub(crate) use metadata::indexed_year;
mod posters;
pub(crate) mod series;
pub(crate) mod transport;

type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;

#[derive(Clone, Default)]
pub(crate) struct NasLibrary {
    source_edits: Arc<Mutex<()>>,
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/nas/sources", get(sources))
        .route("/api/nas/items", get(items))
        .route("/api/nas/items/{id}", get(item_detail))
        .route("/api/nas/items/{id}/path", get(folder_path))
        .route("/api/nas/items/{id}/stream", get(stream))
        .route("/api/nas/posters/{id}", get(posters::image))
        .route("/api/nas/admin/sources", get(admin_sources).post(create))
        .route("/api/nas/admin/sources/test", post(test_draft))
        .route("/api/nas/admin/sources/{id}", put(update).delete(remove))
        .route("/api/nas/admin/sources/{id}/test", post(test_connection))
        .route(
            "/api/nas/admin/sources/{id}/scan",
            get(scan_status).post(scan),
        )
        .merge(metadata::routes())
        .merge(audio::routes())
}

pub(super) async fn access(
    state: &AppState,
    user: &User,
    owner_only: bool,
) -> Result<Arc<NasLibrary>> {
    if (owner_only && user.role != "owner")
        || !plugins::enabled(state, &user.username, "nas-library").await?
    {
        return Err(Error::forbidden());
    }
    state.plugins.service::<NasLibrary>()
}
fn admin_row(src: &index::Source) -> Value {
    json!({"id":src.id,"name":src.name,"kind":src.kind,"address":src.address,"username":src.username,"hasPassword":!src.password.is_empty()})
}
async fn sources(State(s): State<AppState>, Extension(u): Extension<User>) -> Reply {
    access(&s, &u, false).await?;
    Ok(Json(json!({"sources":index::public_sources(&s.db).await?})))
}
async fn admin_sources(State(s): State<AppState>, Extension(u): Extension<User>) -> Reply {
    access(&s, &u, true).await?;
    Ok(Json(
        json!({"sources":index::sources(&s.db).await?.iter().map(admin_row).collect::<Vec<_>>()}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SourceInput {
    name: String,
    kind: String,
    address: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    clear_password: bool,
}
impl SourceInput {
    fn prepare(self, id: String, old: Option<&index::Source>) -> Result<index::Source> {
        let mut target = index::Source {
            id,
            name: self.name.trim().into(),
            kind: self.kind,
            address: self.address.trim().into(),
            username: self.username.trim().into(),
            password: self.password,
        };
        if self.clear_password && !target.password.is_empty() {
            return Err(Error::bad("Conflicting NAS credential options"));
        }
        if !self.clear_password
            && target.password.is_empty()
            && let Some(old) = old
            && !old.password.is_empty()
            && matches!(target.kind.as_str(), "webdav" | "smb")
            && old.kind == target.kind
            && old.username == target.username
        {
            if transport::same_credentials(old, &target)? {
                target.password = old.password.clone();
            } else if !target.username.is_empty() {
                return Err(Error::bad("Enter credentials for the new NAS address"));
            }
        }
        transport::validate(&target)?;
        Ok(target)
    }
}
async fn create(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Json(input): Json<SourceInput>,
) -> Reply {
    let service = access(&s, &u, true).await?;
    let src = input.prepare(format!("{:032x}", rand::random::<u128>()), None)?;
    let _write = service.source_edits.lock().await;
    index::create_source(&s.db, &src).await?;
    Ok(Json(admin_row(&src)))
}
async fn update(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Json(input): Json<SourceInput>,
) -> Reply {
    let service = access(&s, &u, true).await?;
    let _write = service.source_edits.lock().await;
    let old = index::source(&s.db, &id).await?;
    let src = input.prepare(id, Some(&old))?;
    index::put_source_if(&s.db, &old, &src).await?;
    Ok(Json(admin_row(&src)))
}
async fn remove(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
) -> Reply {
    let service = access(&s, &u, true).await?;
    let _write = service.source_edits.lock().await;
    index::delete_source(&s.db, &id).await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
struct DraftTest {
    id: Option<String>,
    #[serde(flatten)]
    fields: SourceInput,
}
async fn test_draft(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Json(draft): Json<DraftTest>,
) -> Reply {
    let service = access(&s, &u, true).await?;
    let saved = match &draft.id {
        Some(id) => Some(index::source(&s.db, id).await?),
        None => None,
    };
    let source = draft
        .fields
        .prepare(draft.id.unwrap_or_default(), saved.as_ref())?;
    service.test(&source).await?;
    Ok(Json(json!({"ok": true})))
}
async fn test_connection(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
) -> Reply {
    let service = access(&s, &u, true).await?;
    service.test(&index::source(&s.db, &id).await?).await?;
    Ok(Json(json!({"ok":true})))
}
async fn scan(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
) -> Reply {
    access(&s, &u, true).await?;
    Ok(Json(json!(
        index::scan(&s.db, &index::source(&s.db, &id).await?).await?
    )))
}
async fn scan_status(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
) -> Reply {
    access(&s, &u, true).await?;
    Ok(Json(json!(index::scan_status(&s.db, &id).await?)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Browse {
    source: String,
    parent: Option<String>,
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: u64,
    limit: Option<u64>,
    #[serde(default)]
    folders: bool,
    #[serde(default)]
    grouped: bool,
    kind: Option<index::BrowseMode>,
    decade: Option<i32>,
    #[serde(default)]
    sort: index::BrowseSort,
}
async fn items(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Query(q): Query<Browse>,
) -> Reply {
    access(&s, &u, false).await?;
    let show_metadata = !q.folders && can_read_metadata(&s, &u).await?;
    let browse_snapshot = crate::account::read_snapshot(&s.db).await?;
    let page = index::page(
        &browse_snapshot,
        index::PageQuery {
            id: &q.source,
            parent: q.parent.as_deref(),
            search: &q.q,
            offset: q.offset,
            limit: q.limit.unwrap_or(60),
            mode: if q.folders {
                index::BrowseMode::Folders
            } else {
                q.kind.unwrap_or(index::BrowseMode::All)
            },
            decade: if q.folders { None } else { q.decade },
            sort: if q.folders {
                index::BrowseSort::Name
            } else {
                q.sort
            },
            directory_tree: q.folders,
            grouped: q.grouped && !q.folders,
        },
    )
    .await?;
    let groups = if q.folders {
        series::BrowseSeries::default()
    } else {
        series::browse(
            &browse_snapshot,
            &q.source,
            q.parent.as_deref(),
            &page.items,
        )
        .await?
    };
    let posters = if q.folders {
        Default::default()
    } else {
        posters::for_items(&browse_snapshot, &q.source, &page.items).await?
    };
    browse_snapshot.commit().await?;
    let items: Vec<_> = page
        .items
        .iter()
        .map(|row| {
            let mut value = item_row(row, show_metadata, posters.get(&row.id));
            if let Some(group) = groups.entries.get(&row.id) {
                value["series"] = json!(group);
            }
            value
        })
        .collect();
    Ok(Json(json!({
        "items": items, "total": page.total, "decades": page.decades,
        "series": groups.current,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowseMedia {
    source: String,
}
async fn item_detail(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<BrowseMedia>,
) -> Reply {
    access(&s, &u, false).await?;
    let show_metadata = can_read_metadata(&s, &u).await?;
    let db = crate::account::read_snapshot(&s.db).await?;
    let row = index::item(&db, &q.source, &id).await?;
    let series = series::for_item(&db, &row).await?;
    let row = if row.is_dir
        && let Some(series) = &series
    {
        index::item(&db, &q.source, &series.episodes[0].id).await?
    } else {
        row
    };
    if row.kind != "video" {
        return Err(Error(StatusCode::NOT_FOUND, "Video not found".into()));
    }
    let posters = posters::for_items(&db, &q.source, std::slice::from_ref(&row)).await?;
    db.commit().await?;
    Ok(Json(
        json!({"item": item_row(&row, show_metadata, posters.get(&row.id)), "series": series}),
    ))
}

async fn can_read_metadata(s: &AppState, u: &User) -> Result<bool> {
    let catalog = s.plugins.service::<crate::discovery::DoubanCatalog>()?;
    match catalog.require(s, &u.username, &s.config().await?).await {
        Ok(()) => Ok(true),
        Err(e) if e.0 == StatusCode::FORBIDDEN => Ok(false),
        Err(e) => Err(e),
    }
}

fn item_row(row: &index::Item, show_metadata: bool, poster: Option<&String>) -> Value {
    let display_title = metadata::display_title(row);
    let metadata = row
        .douban_id
        .as_ref()
        .filter(|_| show_metadata)
        .map(|id| json!({"doubanId": id}));
    json!({
        "id": row.id,
        "sourceId": row.source_id,
        "name": row.name,
        "displayTitle": display_title,
        "year": row.local_year,
        "kind": row.kind,
        "parentId": row.parent_id,
        "size": (!row.is_dir && row.size >= 0).then_some(row.size),
        "poster": poster,
        "metadata": metadata,
    })
}

async fn folder_path(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<BrowseMedia>,
) -> Reply {
    access(&s, &u, false).await?;
    Ok(Json(
        json!({"trail":index::folder_path(&s.db, &q.source, &id).await?}),
    ))
}

async fn stream(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(q): Query<BrowseMedia>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let service = access(&s, &u, false).await?;
    let (src, item) = index::media(&s.db, &q.source, &id).await?;
    if !matches!(item.kind.as_str(), "audio" | "video") {
        return Err(Error(StatusCode::NOT_FOUND, "Media not found".into()));
    }
    service.stream(&src, &item.path, method, &headers).await
}
impl NasLibrary {
    async fn test(&self, src: &index::Source) -> Result<()> {
        transport::test(src).await
    }
    async fn stream(
        &self,
        src: &index::Source,
        path: &str,
        method: Method,
        headers: &HeaderMap,
    ) -> Result<Response> {
        transport::stream(src, path, method, headers).await
    }
}
