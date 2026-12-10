use super::transport::Entry;
use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SCAN_TIMEOUT: Duration = Duration::from_secs(300);
const LEASE_MS: i64 = 330_000;
const MAX_ENTRIES: usize = 50_000;
const MAX_PATH_BYTES: usize = 16 * 1024 * 1024;
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct ScanResult {
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
    pub unchanged: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanStatus {
    pub state: &'static str,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub last_error: Option<String>,
    #[serde(flatten)]
    pub counts: ScanResult,
}
fn counts(row: &origin::Model) -> Result<ScanResult, Error> {
    serde_json::from_value(row.counts.clone()).map_err(Error::internal)
}
fn live(row: &origin::Model) -> bool {
    row.ticket.is_some() && row.started.is_some_and(|t| t > now() - LEASE_MS)
}
pub(crate) async fn scan_status(db: &DatabaseConnection, id: &str) -> Result<ScanStatus, Error> {
    let row = origin::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or_else(missing)?;
    let last_error = if row.ticket.is_some() && !live(&row) {
        Some("interrupted".into())
    } else {
        row.error.clone()
    };
    let state = if live(&row) {
        "running"
    } else if last_error.is_some() {
        "failed"
    } else if row.finished.is_some() {
        "success"
    } else {
        "idle"
    };
    Ok(ScanStatus {
        state,
        started_at: row.started,
        finished_at: row.finished,
        last_error,
        counts: counts(&row)?,
    })
}
async fn begin(db: &DatabaseConnection, s: &Source) -> Result<(String, String), Error> {
    let tx = begin_write(db).await?;
    let row = locked(&tx, &s.id).await?;
    if Source::from(&row) != *s || live(&row) {
        return Err(stale());
    }
    let namespace = row.namespace.clone();
    let ticket = nonce();
    let mut row = row.into_active_model();
    row.ticket = Set(Some(ticket.clone()));
    row.error = Set(None);
    row.started = Set(Some(now()));
    row.finished = Set(None);
    row.update(&tx).await?;
    tx.commit().await?;
    Ok((namespace, ticket))
}
fn limit() -> Error {
    Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "NAS directory exceeds scan limits".into(),
    )
}
fn invalid() -> Error {
    Error(StatusCode::BAD_GATEWAY, "Invalid NAS listing".into())
}
async fn collect<F, Fut>(s: &Source, namespace: &str, list: &F) -> Result<Vec<file::Model>, Error>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Vec<Entry>, Error>>,
{
    let mut todo = VecDeque::from([String::new()]);
    let mut work = FuturesUnordered::new();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut bytes: usize = 0;
    loop {
        while work.len() < 4 {
            let Some(parent) = todo.pop_front() else {
                break;
            };
            let f = list(parent.clone());
            work.push(async move { Ok::<_, Error>((parent, f.await?)) });
        }
        let Some(result) = work.next().await else {
            break;
        };
        let (parent, children) = result?;
        for e in children {
            let (dir, name) = e.path.rsplit_once('/').unwrap_or(("", e.path.as_str()));
            if dir != parent || !valid_path(&e.path) || e.modified.len() > 256 || e.size < -1 {
                return Err(invalid());
            }
            // Identical paths in a single traversal make its completeness ambiguous.
            if !seen.insert(e.path.clone()) {
                return Err(invalid());
            }
            bytes += e.path.len() + e.modified.len();
            if seen.len() > MAX_ENTRIES
                || bytes > MAX_PATH_BYTES
                || e.path.matches('/').count() > 64
            {
                return Err(limit());
            }
            if e.is_dir {
                todo.push_back(e.path.clone())
            }
            if let Some(kind) = kind(name, e.is_dir) {
                out.push(file::Model {
                    id: opaque(namespace, &e.path),
                    source_id: s.id.clone(),
                    name: name.into(),
                    search_name: name.to_lowercase(),
                    local_year: None,
                    local_category: None,
                    series_id: None,
                    parent_id: (!parent.is_empty()).then(|| opaque(namespace, &parent)),
                    path: e.path,
                    kind: kind.into(),
                    size: e.size,
                    modified: e.modified,
                    manual_match: None,
                });
            }
        }
    }
    crate::storage::nas::rebuild_browse_projection(&mut out);
    Ok(out)
}
async fn publish(
    db: &DatabaseConnection,
    id: &str,
    ticket: &str,
    files: Vec<file::Model>,
) -> Result<ScanResult, Error> {
    let tx = begin_write(db).await?;
    let row = locked(&tx, id).await?;
    if row.ticket.as_deref() != Some(ticket) {
        return Err(stale());
    }
    let mut existing: HashMap<_, _> = file::Entity::find()
        .filter(file::Column::SourceId.eq(id))
        .all(&tx)
        .await?
        .into_iter()
        .map(|m| (m.id.clone(), m))
        .collect();
    let mut counts = ScanResult::default();
    let mut changed = Vec::new();
    for mut f in files {
        if let Some(old) = existing.remove(&f.id) {
            if old.kind == f.kind {
                f.manual_match = old.manual_match.clone();
            }
            if old == f {
                counts.unchanged += 1;
                continue;
            }
            counts.updated += 1;
        } else {
            counts.added += 1;
        }
        changed.push(f.into_active_model().reset_all());
    }
    for batch in changed.chunks(64) {
        file::Entity::insert_many(batch.iter().cloned())
            .on_conflict(
                sea_orm::sea_query::OnConflict::column(file::Column::Id)
                    .update_columns([
                        file::Column::Kind,
                        file::Column::LocalYear,
                        file::Column::LocalCategory,
                        file::Column::SeriesId,
                        file::Column::Size,
                        file::Column::Modified,
                        file::Column::ManualMatch,
                    ])
                    .to_owned(),
            )
            .exec_without_returning(&tx)
            .await?;
    }
    counts.removed = existing.len() as u64;
    let obsolete: Vec<_> = existing.into_keys().collect();
    for ids in obsolete.chunks(256) {
        file::Entity::delete_many()
            .filter(file::Column::Id.is_in(ids.iter().cloned()))
            .exec(&tx)
            .await?;
    }
    let mut row = row.into_active_model();
    row.ticket = Set(None);
    row.finished = Set(Some(now()));
    row.error = Set(None);
    row.counts = Set(serde_json::json!(counts));
    row.update(&tx).await?;
    tx.commit().await?;
    Ok(counts)
}
pub(crate) async fn scan(db: &DatabaseConnection, s: &Source) -> Result<ScanResult, Error> {
    let _permit = WORKERS
        .try_acquire()
        .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "NAS scan busy".into()))?;
    let (ns, ticket) = begin(db, s).await?;
    let result = tokio::time::timeout(
        SCAN_TIMEOUT,
        collect(s, &ns, &|parent| async move {
            transport::list(s, &parent).await
        }),
    )
    .await
    .unwrap_or_else(|_| {
        Err(Error(
            StatusCode::GATEWAY_TIMEOUT,
            "NAS scan timed out".into(),
        ))
    });
    let result = match result {
        Ok(files) => publish(db, &s.id, &ticket, files).await,
        Err(err) => Err(err),
    };
    if let Err(err) = &result {
        let reason = match err.0 {
            StatusCode::GATEWAY_TIMEOUT => "timeout",
            StatusCode::UNPROCESSABLE_ENTITY => "limit",
            StatusCode::INTERNAL_SERVER_ERROR => "database",
            _ => "source_unavailable",
        };
        origin::Entity::update_many()
            .col_expr(origin::Column::Ticket, Expr::value(Option::<String>::None))
            .col_expr(origin::Column::Finished, Expr::value(now()))
            .col_expr(origin::Column::Error, Expr::value(reason))
            .filter(origin::Column::Id.eq(&s.id))
            .filter(origin::Column::Ticket.eq(&ticket))
            .exec(db)
            .await?;
    }
    result
}
#[cfg(test)]
mod tests;
