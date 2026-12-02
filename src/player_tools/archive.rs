//! Persistent account-scoped video downloads. SQL describes the job; the file holds the bytes.
use crate::{
    AppState, Error,
    account::{self, User},
    catalog::{self, VideoAsset},
    plugins, storage,
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    env, io,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::Mutex,
};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

pub(crate) const PLUGIN: &str = "server-video-download";
pub(crate) const KIND: &str = "server_video_download";
const MAX_JOBS: usize = 16;
const MAX_ACTIVE: usize = 3;
const DEFAULT_LIMIT: u64 = 4 * 1024 * 1024 * 1024;
type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;

#[derive(Clone)]
pub(crate) struct Archive {
    root: PathBuf,
    limit: u64,
    changes: Arc<Mutex<()>>,
    active: Arc<Mutex<HashMap<String, (String, CancellationToken)>>>,
}
impl Default for Archive {
    fn default() -> Self {
        let data = PathBuf::from(env::var_os("DATA_DIR").unwrap_or_else(|| "data".into()));
        Self {
            root: data.join("offline-video"),
            limit: env::var("LUNE_SERVER_VIDEO_MAX_BYTES")
                .ok()
                .and_then(|n| n.parse::<u64>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(DEFAULT_LIMIT),
            changes: Default::default(),
            active: Default::default(),
        }
    }
}
impl Archive {
    fn path(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }
    async fn collect_orphans(&self, path_ids: &HashSet<String>) -> Result<()> {
        let mut entries = match fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(disk(error)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(disk)? {
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if valid_id(&name) && !path_ids.contains(&name) {
                remove_file(&entry.path()).await?;
            }
        }
        Ok(())
    }

    async fn job_ids(&self, db: &sea_orm::DatabaseConnection) -> Result<HashSet<String>> {
        let mut ids: HashSet<String> = storage::entities::entry::Entity::find()
            .filter(storage::entities::entry::Column::Kind.eq(KIND))
            .select_only()
            .column(storage::entities::entry::Column::Key)
            .into_tuple()
            .all(db)
            .await?
            .into_iter()
            .collect();
        ids.extend(self.active.lock().await.keys().cloned());
        Ok(ids)
    }

    pub(crate) async fn prune(&self, db: &sea_orm::DatabaseConnection) -> Result<()> {
        let _gate = self.changes.lock().await;
        self.collect_orphans(&self.job_ids(db).await?).await
    }

    pub(crate) async fn shutdown(&self) {
        for (_, token) in self.active.lock().await.values() {
            token.cancel();
        }
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Selection {
    source: String,
    video_id: String,
    episode: usize,
}

#[derive(Deserialize, Serialize)]
struct Job {
    selection: Selection,
    title: String,
    extension: String,
    source_revision: String,
    media_revision: String,
    adult: bool,
    validator: Option<String>,
    total: Option<u64>,
    ready: bool,
    error: Option<String>,
}

// Metadata stores only stable IDs, validators and a fingerprint of the source URL.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    expected_user: String,
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "Video download not found".into())
}
fn full() -> Error {
    Error(StatusCode::CONFLICT, "Archive capacity reached".into())
}
fn disk(_: io::Error) -> Error {
    Error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "video_download_storage".into(),
    )
}
fn network() -> Error {
    Error(StatusCode::BAD_GATEWAY, "video_download_network".into())
}
fn bad_range() -> Error {
    Error(StatusCode::BAD_GATEWAY, "video_download_range".into())
}
fn invalid_type() -> Error {
    Error(
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "video_download_format".into(),
    )
}

async fn remove_file(path: &FsPath) -> Result<()> {
    match fs::remove_file(path).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(disk(error)),
        _ => Ok(()),
    }
}

fn decode(row: Value) -> Result<Job> {
    serde_json::from_value(row).map_err(|_| Error::internal("invalid offline video record"))
}

async fn get_job(database: &impl sea_orm::ConnectionTrait, user: &str, id: &str) -> Result<Job> {
    if !valid_id(id) {
        return Err(missing());
    }
    decode(
        storage::item(database, user, KIND, id)
            .await?
            .ok_or_else(missing)?,
    )
}

async fn authorize(
    state: &AppState,
    user: &User,
    scope: &Scope,
    headers: &HeaderMap,
) -> Result<Arc<Archive>> {
    if scope.expected_user != user.username {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    account::require_live_session(&state.db, &user.username, headers).await?;
    if !permitted(state, &user.username).await? {
        return Err(Error::forbidden());
    }
    state.plugins.service()
}

async fn permitted(state: &AppState, username: &str) -> Result<bool> {
    Ok(plugins::enabled(state, username, PLUGIN).await? && site_enabled(&state.config().await?))
}

fn site_enabled(config: &Value) -> bool {
    config
        .get("DownloadConfig")
        .is_none_or(|config| config["enabled"] == true)
}

async fn accessible(state: &AppState, user: &str, job: &Job) -> Result<bool> {
    catalog::permits_video_archive(
        state,
        user,
        &job.selection.source,
        &job.source_revision,
        job.adult,
    )
    .await
}

async fn meta(path: &FsPath) -> u64 {
    fs::metadata(path)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

async fn view(service: &Archive, id: &str, job: &Job) -> Value {
    let bytes = meta(&service.path(id)).await;
    let status = if service.active.lock().await.contains_key(id) {
        "running"
    } else if job.ready && job.total == Some(bytes) && bytes > 0 {
        "ready"
    } else {
        "paused"
    };
    json!({"id":id,"source":job.selection.source,"videoId":job.selection.video_id,"episode":job.selection.episode,
        "title":job.title,"extension":job.extension,"status":status,"bytes":bytes,"total":job.total,"error":job.error})
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    let service = authorize(&state, &user, &scope, &headers).await?;
    let mut results = Vec::new();
    for (id, row) in storage::items(&state.db, &user.username, KIND).await? {
        let job = decode(row)?;
        if valid_id(&id) {
            if accessible(&state, &user.username, &job).await? {
                results.push(view(&service, &id, &job).await);
            } else {
                let running = service.active.lock().await.contains_key(&id);
                results.push(
                    json!({"id":id,"status":if running { "stopping" } else { "unavailable" }}),
                );
            }
        }
    }
    authorize(&state, &user, &scope, &headers).await?;
    Ok(Json(json!({"jobs":results})))
}

async fn start(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(selection): Json<Selection>,
) -> Reply {
    let service = authorize(&state, &user, &scope, &headers).await?;
    if selection.source.len() > 512 || selection.video_id.len() > 128 {
        return Err(Error::bad("Invalid video source or ID"));
    }
    let asset = catalog::video_asset(
        &state,
        &user.username,
        &selection.source,
        &selection.video_id,
        selection.episode,
    )
    .await?;
    let _gate = service.changes.lock().await;
    authorize(&state, &user, &scope, &headers).await?;
    let digest = account::session_digest(&headers)?;
    let mut existing = None;
    for (id, row) in storage::items(&state.db, &user.username, KIND).await? {
        let job = decode(row)?;
        if valid_id(&id) && job.selection == selection {
            existing = Some((id, job));
            break;
        }
    }
    if let Some((id, job)) = &existing {
        let current = view(&service, id, job).await;
        let same_asset = job.media_revision == asset.media_revision
            && job.source_revision == asset.source_revision
            && job.adult == asset.adult;
        if matches!(current["status"].as_str(), Some("running" | "ready"))
            && same_asset
            && accessible(&state, &user.username, job).await?
        {
            return Ok(Json(current));
        }
        if current["status"] == "running" {
            return Err(Error(
                StatusCode::CONFLICT,
                "Video download still running".into(),
            ));
        }
    }
    fs::create_dir_all(&service.root).await.map_err(disk)?;
    let paths = service.job_ids(&state.db).await?;
    service.collect_orphans(&paths).await?;
    if existing.is_none() && paths.len() >= MAX_JOBS {
        return Err(full());
    }
    {
        let active = service.active.lock().await;
        if active.len() >= MAX_ACTIVE || active.values().any(|(owner, _)| owner == &user.username) {
            return Err(full());
        }
    }
    let (id, previous) = existing.map_or_else(
        || (format!("{:032x}", rand::random::<u128>()), None),
        |(id, job)| (id, Some(job)),
    );
    let preserve = previous.filter(|job| {
        job.source_revision == asset.source_revision && job.media_revision == asset.media_revision
    });
    if preserve.is_none() {
        remove_file(&service.path(&id)).await?;
    }
    let job = Job {
        selection,
        title: asset.title.clone(),
        extension: asset.extension.into(),
        adult: asset.adult,
        source_revision: asset.source_revision.clone(),
        media_revision: asset.media_revision.clone(),
        validator: preserve.as_ref().and_then(|job| job.validator.clone()),
        total: preserve.and_then(|job| job.total),
        ready: false,
        error: None,
    };
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    if !plugins::preferences::enabled(&tx, &user.username, PLUGIN).await?
        || !site_enabled(&storage::locked_config(&tx).await?)
    {
        return Err(Error::forbidden());
    }
    storage::put(
        &tx,
        &user.username,
        KIND,
        &id,
        serde_json::to_value(&job).map_err(Error::internal)?,
    )
    .await?;
    tx.commit().await?;
    let stop = CancellationToken::new();
    service
        .active
        .lock()
        .await
        .insert(id.clone(), (user.username.clone(), stop.clone()));
    let current = view(&service, &id, &job).await;
    let runner = Runner {
        state,
        service: service.clone(),
        user: user.username,
        digest,
        id,
        asset,
        stop,
    };
    tokio::spawn(runner.run(job));
    Ok(Json(current))
}

struct Runner {
    state: AppState,
    service: Arc<Archive>,
    user: String,
    digest: String,
    id: String,
    asset: VideoAsset,
    stop: CancellationToken,
}

fn text_header(headers: &HeaderMap, name: axum::http::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}
fn known_range(headers: &HeaderMap, offset: u64, total: Option<u64>) -> Option<u64> {
    let (bytes, size) = text_header(headers, header::CONTENT_RANGE)?
        .strip_prefix("bytes ")?
        .split_once('/')?;
    let (start, end) = bytes.split_once('-')?;
    let size = size.parse::<u64>().ok()?;
    (start.parse::<u64>().ok()? == offset
        && size > offset
        && end.parse::<u64>().ok()?.checked_add(1)? == size
        && total.is_none_or(|total| total == size))
    .then_some(size)
}

impl Runner {
    async fn permitted(&self, job: &Job) -> Result<()> {
        let current = account::session_user(&self.state, &self.digest).await?;
        if current.username != self.user
            || !permitted(&self.state, &self.user).await?
            || !accessible(&self.state, &self.user, job).await?
        {
            return Err(Error::forbidden());
        }
        Ok(())
    }

    async fn checkpoint(&self, job: &Job) -> Result<()> {
        let _restore = account::background_write().await;
        let tx = self.state.db.begin().await?;
        storage::lock_viewer(&tx, &self.user).await?;
        let current = get_job(&tx, &self.user, &self.id).await?;
        if current.media_revision != job.media_revision {
            return Err(missing());
        }
        storage::put(
            &tx,
            &self.user,
            KIND,
            &self.id,
            serde_json::to_value(job).map_err(Error::internal)?,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn run(self, mut job: Job) {
        let result = tokio::select! {
            _ = self.stop.cancelled() => Ok(()),
            result = self.copy(&mut job) => result,
        };
        if let Err(error) = result {
            job.error = Some(
                match error.1.as_str() {
                    "video_download_storage" => "storage",
                    "video_download_range" => "range",
                    "video_download_format" => "format",
                    "video_download_limit" => "limit",
                    _ => "network",
                }
                .into(),
            );
        }
        if let Err(error) = self.checkpoint(&job).await
            && error.0 == StatusCode::NOT_FOUND
        {
            let _ = remove_file(&self.service.path(&self.id)).await;
        }
        self.service.active.lock().await.remove(&self.id);
    }

    async fn copy(&self, job: &mut Job) -> Result<()> {
        self.permitted(job).await?;
        let path = self.service.path(&self.id);
        let partial = meta(&path).await;
        let mut offset = if job.validator.is_some() && partial < job.total.unwrap_or(u64::MAX) {
            partial
        } else {
            0
        };
        let mut headers = HeaderMap::new();
        if offset > 0 {
            headers.insert(
                header::RANGE,
                HeaderValue::from_str(&format!("bytes={offset}-")).map_err(|_| bad_range())?,
            );
            headers.insert(
                header::IF_RANGE,
                HeaderValue::from_str(job.validator.as_deref().ok_or_else(bad_range)?)
                    .map_err(|_| bad_range())?,
            );
        }
        let mut reply = self.asset.open(&self.state, &headers).await?;
        let kind = text_header(reply.headers(), header::CONTENT_TYPE).unwrap_or_default();
        if kind.starts_with("text/")
            || kind.starts_with("application/json")
            || kind.contains("mpegurl")
            || reply.headers().contains_key(header::CONTENT_ENCODING)
        {
            return Err(invalid_type());
        }
        let (total, validator) = match reply.status() {
            StatusCode::OK => {
                offset = 0;
                let validator = text_header(reply.headers(), header::ETAG)
                    .filter(|value| {
                        value.starts_with('"') && value.ends_with('"') && value.len() <= 256
                    })
                    .map(str::to_owned);
                (reply.content_length(), validator)
            }
            StatusCode::PARTIAL_CONTENT if offset > 0 => {
                if text_header(reply.headers(), header::ETAG) != job.validator.as_deref() {
                    return Err(bad_range());
                }
                (
                    Some(known_range(reply.headers(), offset, job.total).ok_or_else(bad_range)?),
                    job.validator.clone(),
                )
            }
            _ => return Err(network()),
        };
        let limit = || Error(StatusCode::PAYLOAD_TOO_LARGE, "video_download_limit".into());
        if total.is_some_and(|size| size == 0 || size > self.service.limit) {
            return Err(limit());
        }
        if offset == 0 {
            // Once a replacement starts, a crash or pause must not pair the old
            // bytes with the new representation's validator.
            job.validator = None;
            job.total = None;
            self.checkpoint(job).await?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .open(&path)
            .await
            .map_err(disk)?;
        file.seek(io::SeekFrom::Start(offset)).await.map_err(disk)?;
        job.total = total;
        job.validator = validator;
        self.checkpoint(job).await?;
        let mut recheck = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = recheck.tick() => self.permitted(job).await?,
                chunk = reply.chunk() => {
                    let Some(chunk) = chunk.map_err(|_| network())? else { break; };
                    offset = offset.checked_add(chunk.len() as u64).ok_or_else(limit)?;
                    if offset > self.service.limit { return Err(limit()); }
                    if job.total.is_some_and(|size| offset > size) { return Err(bad_range()); }
                    file.write_all(&chunk).await.map_err(disk)?;
                },
            }
        }
        if offset == 0 || job.total.is_some_and(|expected| expected != offset) {
            return Err(network());
        }
        self.permitted(job).await?;
        file.sync_all().await.map_err(disk)?;
        job.total = Some(offset);
        job.ready = true;
        Ok(())
    }
}

async fn pause(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let service = authorize(&state, &user, &scope, &headers).await?;
    get_job(&state.db, &user.username, &id).await?;
    if let Some((username, token)) = service.active.lock().await.get(&id)
        && username == &user.username
    {
        token.cancel();
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let service = authorize(&state, &user, &scope, &headers).await?;
    let _gate = service.changes.lock().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    get_job(&tx, &user.username, &id).await?;
    if !plugins::preferences::enabled(&tx, &user.username, PLUGIN).await? {
        return Err(Error::forbidden());
    }
    if service.active.lock().await.contains_key(&id) {
        return Err(Error(
            StatusCode::CONFLICT,
            "Video download still running".into(),
        ));
    }
    remove_file(&service.path(&id)).await?;
    storage::remove(&tx, &user.username, KIND, Some(&id)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stream(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let service = authorize(&state, &user, &scope, &headers).await?;
    let gate = service.changes.lock().await;
    let job = get_job(&state.db, &user.username, &id).await?;
    if !job.ready || !accessible(&state, &user.username, &job).await? {
        return Err(missing());
    }
    let mut file = File::open(service.path(&id)).await.map_err(disk)?;
    let size = file.metadata().await.map_err(disk)?.len();
    if job.total != Some(size) || size == 0 {
        return Err(missing());
    }
    authorize(&state, &user, &scope, &headers).await?;
    drop(gate);
    let mime = if job.extension == "webm" {
        "video/webm"
    } else {
        "video/mp4"
    };
    let interval = if headers.contains_key(header::IF_RANGE) {
        None
    } else {
        headers.get(header::RANGE)
    };
    let mut reply = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "private, no-store, no-transform");
    let (start, length) = if let Some(range) = interval {
        let Some((start, end)) = range
            .to_str()
            .ok()
            .and_then(|range| crate::magnet::media_interval(range, size))
        else {
            return reply
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .map_err(Error::internal);
        };
        reply = reply
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        (start, end - start + 1)
    } else {
        (0, size)
    };
    file.seek(io::SeekFrom::Start(start)).await.map_err(disk)?;
    reply
        .header(header::CONTENT_LENGTH, length)
        .body(if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from_stream(ReaderStream::new(file.take(length)))
        })
        .map_err(Error::internal)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/video-downloads", get(list).post(start))
        .route("/api/video-downloads/{id}", axum::routing::delete(remove))
        .route("/api/video-downloads/{id}/pause", post(pause))
        .route("/api/video-downloads/{id}/stream", get(stream))
}
