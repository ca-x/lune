//! Whole-episode media cache. SQL owns job state; the file tree owns bytes.
mod hls;
mod live;

use crate::{
    AppState, Error,
    account::{self, User},
    catalog::{self, EpisodeAddress, user_agent},
    plugin_market::{self, hls as ad_filter},
    plugins, storage,
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use futures_util::StreamExt;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env, io,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{Mutex, Notify},
};
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use unicode_normalization::UnicodeNormalization;

pub(crate) const PLUGIN: &str = "server-video-download";
pub(crate) const KIND: &str = "server_video_download";
const MAX_CACHE_ENTRIES: usize = 128;
const DEFAULT_LIMIT: u64 = 4 * 1024 * 1024 * 1024;
const DEFAULT_RETENTION_DAYS: u64 = 30;
const DEFAULT_PER_USER_JOBS: usize = 1;
/// One HLS asset (segment, init section or key) must fit this bound.
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;
/// A whole episode is many segments; this is a disk-sanity bound, not a policy limit.
const MAX_EPISODE_BYTES: u64 = 32 * 1024 * 1024 * 1024;
/// Bound the queue so a misbehaving batch cannot grow the SQLite table forever.
const MAX_QUEUE_ENTRIES: usize = 64;

type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "Video cache not found".into())
}

fn full() -> Error {
    Error(StatusCode::CONFLICT, "cache_full".into())
}

fn network() -> Error {
    Error(StatusCode::BAD_GATEWAY, "cache_network".into())
}

fn disk(_: io::Error) -> Error {
    Error(StatusCode::INTERNAL_SERVER_ERROR, "cache_storage".into())
}

fn invalid_type() -> Error {
    Error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "cache_format".into())
}

/// Map internal failures to the stable codes the client renders.
fn error_code(error: &Error) -> String {
    match error.1.as_str() {
        "cache_storage" => "storage",
        "cache_format" => "format",
        "cache_large" => "limit",
        "cache_protected" => "protected",
        "cache_live" => "live",
        "cache_tracks" => "tracks",
        "cache_filter_unavailable" => "filter",
        _ => "network",
    }
    .into()
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Cache limits come from site settings; the environment variable stays as the
/// deployment default for older configs.
fn limits(config: &Value, task_limit: Option<usize>) -> (u64, u64, usize) {
    let cache = config.get("VideoCacheConfig");
    let env_limit = env::var("LUNE_SERVER_VIDEO_MAX_BYTES")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_LIMIT);
    let limit = cache
        .and_then(|c| c.get("maxBytes"))
        .and_then(Value::as_u64)
        .filter(|&n| n >= 64 * 1024 * 1024)
        .unwrap_or(env_limit);
    let retention = cache
        .and_then(|c| c.get("retentionDays"))
        .and_then(Value::as_u64)
        .filter(|&n| (1..=3650).contains(&n))
        .unwrap_or(DEFAULT_RETENTION_DAYS);
    let per_user = cache
        .and_then(|c| c.get("maxParallelPerUser"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_PER_USER_JOBS);
    let per_user = task_limit.map_or(per_user, |limit| per_user.min(limit));
    (limit, retention, per_user)
}

/// One segment gets this long per attempt before it counts as failed.
const SEGMENT_TIMEOUT: Duration = Duration::from_secs(90);
const SEGMENT_ATTEMPTS: u32 = 3;
const SEGMENT_BACKOFF: Duration = Duration::from_millis(500);
const TOUCH_INTERVAL: u64 = 60;
/// How long the first manifest request waits for a just-started cache to list its assets.
const PLAN_WAIT: Duration = Duration::from_secs(3);
/// A playback start that never produced a plan stops being awaited after this.
const STARTING_TTL: Duration = Duration::from_secs(20);
/// A viewer waits this long for a worker's download before reading the source directly.
/// Below the hls.js 10 s time-to-first-byte limit for fragments.
const LIVE_WAIT: Duration = Duration::from_secs(6);

/// Parallel segment downloads follow the site's existing
/// `VerifiedHlsConcurrency` profile (same mapping as catalog::mirrors).
fn segment_workers(config: &Value) -> usize {
    match config["SiteConfig"]["VerifiedHlsConcurrency"].as_str() {
        Some("low") => 2,
        Some("high") => 8,
        _ => 4,
    }
}

fn segment_backoff(attempt: u32) -> Duration {
    SEGMENT_BACKOFF * 2_u32.pow(attempt.min(4))
}

/// HLS variant preference for cached copies; defaults to medium.
fn cache_quality(config: &Value) -> hls::Quality {
    config
        .get("VideoCacheConfig")
        .and_then(|c| c.get("quality"))
        .and_then(Value::as_str)
        .and_then(hls::Quality::from_name)
        .unwrap_or_default()
}

/// Byte-range playlists address parts of one file; the live route serves whole assets.
fn progressive(plan: &live::Plan) -> bool {
    !plan.manifest.contains("#EXT-X-BYTERANGE")
}

/// Playing an episode starts caching it unless the operator turned this off.
pub(crate) fn playback_cache(config: &Value) -> bool {
    config
        .get("VideoCacheConfig")
        .and_then(|c| c.get("playbackCache"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

pub(crate) fn valid_cache_quality_name(name: &str) -> bool {
    hls::Quality::from_name(name).is_some()
}

#[derive(Clone)]
pub(crate) struct Cache {
    root: PathBuf,
    changes: Arc<Mutex<()>>,
    active: Arc<Mutex<HashMap<String, (String, CancellationToken)>>>,
    /// Jobs accepted but waiting for a free slot, oldest first.
    queue: Arc<Mutex<Vec<Pending>>>,
    /// Wakes the queue worker when a slot frees up.
    wake: Arc<Notify>,
    usage: Arc<Mutex<Usage>>,
    /// Episodes being cached right now, readable while they download.
    boards: live::Boards,
    /// Playback asked for a cache of (user, source) and its plan is not ready yet.
    /// The episode revision is filled in once the start request resolves it.
    starting: StartingMarks,
}

struct Starting {
    cache: Option<Arc<Cache>>,
    user: String,
    source: String,
}

impl Starting {
    fn new(cache: &Arc<Cache>, user: &str, source: &str, active: bool) -> Self {
        if active {
            cache.mark_starting(user, source, None, true);
        }
        Self {
            cache: active.then(|| cache.clone()),
            user: user.to_owned(),
            source: source.to_owned(),
        }
    }
    fn resolve(&self, revision: &str) {
        if let Some(cache) = &self.cache {
            cache.mark_starting(&self.user, &self.source, Some(revision), true);
        }
    }
    fn keep(&mut self) {
        self.cache = None;
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(cache) = &self.cache {
            cache.mark_starting(&self.user, &self.source, None, false);
        }
    }
}

/// (user, source) -> (marked at, episode revision once resolved).
type StartingMarks =
    Arc<std::sync::Mutex<HashMap<(String, String), (std::time::Instant, Option<String>)>>>;

pub(crate) struct CachedPlayback {
    pub(crate) id: String,
    pub(crate) manifest: String,
    pub(crate) assets: Vec<String>,
    pub(crate) ad_skipped: bool,
    /// Served through the live route because the episode is not complete.
    pub(crate) live: bool,
}

/// A job that was accepted while the account already had an episode running.
struct Pending {
    id: String,
    user: String,
    digest: Option<String>,
    /// Started by playback: runs ahead of batch work when a slot becomes free.
    priority: bool,
}

#[derive(Default)]
struct Usage {
    bytes: u64,
    entries: u64,
    partial: u64,
    queued: u64,
    hits: u64,
    misses: u64,
}

impl Default for Cache {
    fn default() -> Self {
        let data = PathBuf::from(env::var_os("DATA_DIR").unwrap_or_else(|| "data".into()));
        Self::with_data_dir(&data)
    }
}

impl Cache {
    pub(crate) fn with_data_dir(data: &FsPath) -> Self {
        Self {
            root: data.join("offline-video"),
            changes: Default::default(),
            active: Default::default(),
            queue: Default::default(),
            wake: Default::default(),
            usage: Default::default(),
            boards: Default::default(),
            starting: Default::default(),
        }
    }

    async fn stop_job(&self, id: &str) {
        self.queue.lock().await.retain(|item| item.id != id);
        if let Some((_, stop)) = self.active.lock().await.get(id) {
            stop.cancel();
        }
    }

    async fn queued(&self, id: &str) -> bool {
        self.queue.lock().await.iter().any(|item| item.id == id)
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }
    fn media(&self, id: &str) -> PathBuf {
        self.path(id).join("media")
    }
    fn manifest(&self, id: &str) -> PathBuf {
        self.path(id).join("index.m3u8")
    }
    pub(crate) async fn prune(&self, db: &sea_orm::DatabaseConnection) -> Result<()> {
        let _gate = self.changes.lock().await;
        let ids = self.job_ids(db).await?;
        self.collect_orphans(&ids).await?;
        self.refresh_usage(db).await
    }

    /// Retention and size limits must hold even when nobody starts a new job.
    /// Sweep periodically so an idle deployment still frees expired episodes.
    pub(crate) fn start_sweeper(self: &Arc<Self>, state: &AppState) {
        let cache = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(3600));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                if let Err(error) = cache.sweep(&state).await {
                    tracing::warn!(error = %error.1, "cache sweep failed");
                }
            }
        });
    }

    async fn sweep(&self, state: &AppState) -> Result<()> {
        let _gate = self.changes.lock().await;
        let ids = self.job_ids(&state.db).await?;
        self.collect_orphans(&ids).await?;
        self.evict(state).await?;
        self.refresh_usage(&state.db).await
    }

    /// Restart unfinished jobs left by a previous process. Completed entries and
    /// entries the user paused stay where they are.
    pub(crate) async fn resume(self: &Arc<Self>, state: &AppState) -> Result<()> {
        let rows = storage::entities::entry::Entity::find()
            .filter(storage::entities::entry::Column::Kind.eq(KIND))
            .all(&state.db)
            .await?;
        let mut pending = Vec::new();
        let mut legacy = Vec::new();
        for row in rows {
            let Ok(job) = decode(row.value) else { continue };
            if !valid_id(&row.key) {
                continue;
            }
            if !job.ready && !job.paused && !job.superseded && job.error.is_none() {
                pending.push((
                    job.created,
                    Pending {
                        id: row.key.clone(),
                        user: row.username.clone(),
                        digest: None,
                        priority: false,
                    },
                ));
            }
            if job.source_name.is_none() {
                legacy.push((row.username, row.key, job));
            }
        }
        pending.sort_by_key(|(created, _)| *created);
        self.queue
            .lock()
            .await
            .extend(pending.into_iter().map(|(_, item)| item));
        self.kick(state);
        let state = state.clone();
        tokio::spawn(async move {
            for (user, id, job) in legacy {
                if let Err(error) = hydrate_metadata(&state, &user, &id, &job).await {
                    tracing::debug!(%id, error = %error.1, "cache metadata refresh skipped");
                }
            }
        });
        Ok(())
    }

    async fn claim(
        &self,
        user: &str,
        id: &str,
        per_user: usize,
        site: Option<usize>,
    ) -> Result<Option<CancellationToken>> {
        let _gate = self.changes.lock().await;
        let mut active = self.active.lock().await;
        if active.contains_key(id) {
            return Ok(None);
        }
        if site.is_some_and(|site| active.len() >= site)
            || active.values().filter(|(owner, _)| *owner == user).count() >= per_user
        {
            return Ok(None);
        }
        let stop = CancellationToken::new();
        active.insert(id.to_owned(), (user.to_owned(), stop.clone()));
        Ok(Some(stop))
    }

    /// Run queued jobs whenever a slot frees up. One account keeps a single
    /// running episode; the rest wait their turn so a batch pick never fails.
    async fn dispatch(self: &Arc<Self>, state: &AppState) {
        loop {
            // Read the active owners first, then release the guard: neither lock
            // may stay held across an await point.
            let site = state.licenses.video_cache_task_limit();
            let per_user = limits(&state.config().await.ok().unwrap_or_default(), site).2;
            let next = {
                let _gate = self.changes.lock().await;
                let active = self.active.lock().await;
                if site.is_some_and(|limit| active.len() >= limit) {
                    return;
                }
                let mut queue = self.queue.lock().await;
                let index = queue
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        !active.contains_key(&item.id)
                            && active
                                .values()
                                .filter(|(owner, _)| owner == &item.user)
                                .count()
                                < per_user
                    })
                    .min_by_key(|(_, item)| !item.priority)
                    .map(|(index, _)| index);
                index.map(|index| queue.remove(index))
            };
            let Some(pending) = next else { return };
            let Pending {
                id,
                user,
                digest,
                priority,
            } = pending;
            let Ok(job) = get_job(&state.db, &user, &id).await else {
                continue;
            };
            if job.paused {
                continue;
            }
            let Ok(Some(stop)) = self.claim(&user, &id, per_user, site).await else {
                // The slot was taken by a concurrent dispatch; keep the job
                // queued so the next kick can run it.
                self.queue.lock().await.insert(
                    0,
                    Pending {
                        id,
                        user,
                        digest,
                        priority,
                    },
                );
                return;
            };
            if !get_job(&state.db, &user, &id)
                .await
                .is_ok_and(|job| !job.paused)
            {
                self.active.lock().await.remove(&id);
                continue;
            }
            let asset = match catalog::episode_address(
                state,
                &user,
                &job.selection.source,
                &job.selection.video_id,
                job.selection.episode,
            )
            .await
            {
                Ok(asset)
                    if asset.media_revision() == job.media_revision
                        && asset.source_revision == job.source_revision =>
                {
                    asset
                }
                _ => {
                    if let Err(error) = record_resolution_failure(state, &user, &id, &job).await {
                        tracing::warn!(%id,error=%error.1,"cache source failure could not be saved");
                    }
                    self.active.lock().await.remove(&id);
                    self.refresh_usage(&state.db).await.ok();
                    continue;
                }
            };
            let runner = Runner {
                state: state.clone(),
                cache: self.clone(),
                user,
                digest,
                id,
                asset,
                stop,
            };
            tokio::spawn(runner.run(job));
        }
    }

    /// Queue work off the request path so `dispatch` never has to be awaited
    /// from inside a job that is itself spawned by `dispatch`.
    fn kick(self: &Arc<Self>, state: &AppState) {
        self.wake.notify_one();
        let cache = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            cache.dispatch(&state).await;
        });
    }
    pub(crate) async fn shutdown(&self) {
        for (_, token) in self.active.lock().await.values() {
            token.cancel();
        }
    }
    fn adopt(&self, id: &str, board: &Arc<live::Live>) {
        self.boards
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(id.to_owned(), board.clone());
        self.mark_starting(&board.owner, &board.source, None, false);
    }
    fn release(&self, id: &str) {
        self.boards
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(id);
    }
    fn board(&self, id: &str) -> Option<Arc<live::Live>> {
        self.boards
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(id)
            .cloned()
    }
    /// Find a ready episode cache for one source and upstream address.
    /// Playback looked for a cached copy and had to go online instead.
    pub(crate) async fn record_miss(&self) {
        self.usage.lock().await.misses += 1;
    }

    /// Mark an entry as just watched so eviction is truly least-recently-used.
    async fn touch(&self, db: &sea_orm::DatabaseConnection, user: &str, id: &str) -> Result<()> {
        let _restore = account::background_write().await;
        let tx = db.begin().await?;
        storage::lock_viewer(&tx, user).await?;
        let mut job = get_job(&tx, user, id).await?;
        let now = now();
        // Avoid a DB write on every segment request.
        if now.saturating_sub(job.accessed) < TOUCH_INTERVAL {
            return Ok(());
        }
        job.accessed = now;
        storage::put(
            &tx,
            user,
            KIND,
            id,
            serde_json::to_value(&job).map_err(Error::internal)?,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Find the cache that can serve one source and upstream address. A finished
    /// episode serves from disk; one still downloading (or paused with a plan)
    /// serves through the live route, which reads finished assets and fetches
    /// the rest on demand. A cache that playback just started gets a short wait.
    pub(crate) async fn playback_manifest(
        &self,
        state: &AppState,
        user: &str,
        source: &str,
        source_revision: &str,
        address: &str,
    ) -> Result<Option<CachedPlayback>> {
        let db = &state.db;
        let config = state.config().await?;
        if !site_enabled(&config) || !plugins::preferences::enabled(db, user, PLUGIN).await? {
            return Ok(None);
        }
        let quality = cache_quality(&config).name();
        let filter = ad_filter::Filter::load(state, user).await?;
        let revision = catalog::media_revision(&address.parse().map_err(|_| missing())?);
        let mut partial = None;
        for (id, row) in storage::items(db, user, KIND).await? {
            if row["mediaRevision"] != revision || row["sourceRevision"] != source_revision {
                continue;
            }
            let Ok(job) = decode(row) else {
                continue;
            };
            if !valid_id(&id)
                || job.superseded
                || job.error.is_some()
                || job.quality != quality
                || job.selection.source != source
                || !job.matches_filter(&filter, db, user).await
            {
                continue;
            }
            if job.ready {
                let Ok(manifest) = fs::read_to_string(self.manifest(&id)).await else {
                    continue;
                };
                let assets = job.assets.iter().map(|asset| asset.name.clone()).collect();
                self.usage.lock().await.hits += 1;
                if let Err(error) = self.touch(db, user, &id).await {
                    tracing::warn!(id = %id, error = %error.1, "cache access time update failed");
                }
                return Ok(Some(CachedPlayback {
                    id,
                    manifest,
                    assets,
                    live: false,
                    ad_skipped: job.ad_skipped,
                }));
            }
            if job.progressive_plan().is_some() {
                partial = job.plan.map(|plan| (id, plan));
            }
        }
        if !state.licenses.progressive_video_cache() {
            self.record_miss().await;
            return Ok(None);
        }
        if partial.is_none() {
            let deadline = tokio::time::Instant::now() + PLAN_WAIT;
            let mut waited = false;
            while partial.is_none()
                && self.starting(user, source, &revision)
                && tokio::time::Instant::now() < deadline
            {
                waited = true;
                tokio::time::sleep(Duration::from_millis(100)).await;
                partial = self
                    .live_plan(db, user, source, source_revision, &revision, &filter)
                    .await;
            }
            if partial.is_none() {
                partial = self
                    .live_plan(db, user, source, source_revision, &revision, &filter)
                    .await;
            }
            if waited && partial.is_none() {
                // Playback falls back to the source; its later requests must not wait.
                self.mark_starting(user, source, None, false);
            }
        }
        let Some((id, plan)) = partial else {
            self.record_miss().await;
            return Ok(None);
        };
        self.usage.lock().await.hits += 1;
        Ok(Some(CachedPlayback {
            id,
            manifest: plan.manifest.clone(),
            assets: plan.names(),
            live: true,
            ad_skipped: plan.ad_skipped,
        }))
    }
    async fn live_plan(
        &self,
        db: &sea_orm::DatabaseConnection,
        user: &str,
        source: &str,
        source_revision: &str,
        revision: &str,
        filter: &ad_filter::Filter,
    ) -> Option<(String, live::Plan)> {
        let candidates: Vec<_> = self
            .boards
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .filter(|(_, board)| {
                board.owner == user
                    && board.source == source
                    && board.plan.source_revision == source_revision
                    && board.plan.media_revision == revision
                    && progressive(&board.plan)
            })
            .map(|(id, board)| (id.clone(), Arc::clone(&board.plan)))
            .collect();
        for (id, plan) in candidates {
            if filter
                .matches(
                    &plan.ad_rules,
                    plan.filter_ads,
                    db,
                    user,
                    source,
                    &plan.source_revision,
                )
                .await
            {
                return Some((id, (*plan).clone()));
            }
        }
        None
    }
    /// Playback of this source is creating a cache whose plan is not known yet.
    /// The player's start request and its first manifest request race, so the
    /// mark is set before the episode lookup and keyed by source.
    /// Only the episode's own address waits; once the revision is known, other
    /// addresses of the source (variants, segments) pass straight through.
    fn starting(&self, user: &str, source: &str, revision: &str) -> bool {
        let mut starting = self
            .starting
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        starting.retain(|_, (at, _)| at.elapsed() < STARTING_TTL);
        starting
            .get(&(user.to_owned(), source.to_owned()))
            .is_some_and(|(_, known)| known.as_deref().is_none_or(|known| known == revision))
    }
    fn mark_starting(&self, user: &str, source: &str, revision: Option<&str>, active: bool) {
        let mut starting = self
            .starting
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let key = (user.to_owned(), source.to_owned());
        if active {
            starting.insert(
                key,
                (std::time::Instant::now(), revision.map(str::to_owned)),
            );
        } else {
            starting.remove(&key);
        }
    }
    async fn job_ids(&self, db: &impl sea_orm::ConnectionTrait) -> Result<HashSet<String>> {
        let mut ids: HashSet<String> = storage::entities::entry::Entity::find()
            .filter(storage::entities::entry::Column::Kind.eq(KIND))
            .all(db)
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect();
        ids.extend(self.active.lock().await.keys().cloned());
        Ok(ids)
    }
    async fn collect_orphans(&self, ids: &HashSet<String>) -> Result<()> {
        let mut entries = match fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(disk(error)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(disk)? {
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if valid_id(&name) && !ids.contains(&name) {
                remove_dir(&entry.path()).await?;
            }
        }
        Ok(())
    }
    async fn refresh_usage(&self, db: &sea_orm::DatabaseConnection) -> Result<()> {
        let mut bytes = 0u64;
        let mut entries = 0u64;
        let rows = storage::entities::entry::Entity::find()
            .filter(storage::entities::entry::Column::Kind.eq(KIND))
            .all(db)
            .await?;
        for row in rows {
            if let Ok(job) = serde_json::from_value::<Job>(row.value)
                && job.ready
            {
                entries += 1;
                bytes = bytes.saturating_add(job.size.unwrap_or(0));
            }
        }
        let mut usage = self.usage.lock().await;
        usage.bytes = bytes;
        usage.entries = entries;
        Ok(())
    }
}

async fn remove_dir(path: &FsPath) -> Result<()> {
    match fs::remove_dir_all(path).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(disk(error)),
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Selection {
    source: String,
    video_id: String,
    episode: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    selection: Selection,
    title: String,
    #[serde(default)]
    year: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    douban_id: Option<u64>,
    #[serde(default)]
    episode_identity: Option<String>,
    #[serde(default)]
    episode_count: usize,
    #[serde(default)]
    source_name: Option<String>,
    /// Legacy jobs have unknown provenance; treat them as explicit user selections.
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    superseded: bool,
    extension: String,
    source_revision: String,
    media_revision: String,
    #[serde(default = "default_quality")]
    quality: String,
    /// The preference captured when the cache was queued. Legacy caches are unfiltered.
    #[serde(default)]
    filter_ads: bool,
    #[serde(default)]
    ad_rules: ad_filter::Stamp,
    #[serde(default)]
    ad_skipped: bool,
    adult: bool,
    #[serde(default)]
    assets: Vec<Asset>,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    parts: u64,
    #[serde(default)]
    part: u64,
    #[serde(default)]
    size: Option<u64>,
    ready: bool,
    #[serde(default)]
    paused: bool,
    error: Option<String>,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    accessed: u64,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    etag: Option<String>,
    /// Asset plan of an HLS episode still being cached. It lets playback read
    /// finished segments and relay the rest before the episode is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<live::Plan>,
}

fn normalized_title(title: &str) -> String {
    title
        .nfkc()
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Job {
    fn progressive_plan(&self) -> Option<&live::Plan> {
        self.plan.as_ref().filter(|plan| {
            !self.ready
                && self.error.is_none()
                && self.extension == "hls"
                && progressive(plan)
                && !plan.assets.is_empty()
                && plan.media_revision == self.media_revision
                && plan.source_revision == self.source_revision
                && plan.filter_ads == self.filter_ads
                && plan.ad_rules == self.ad_rules
        })
    }

    fn same_episode(
        &self,
        title: &str,
        year: Option<&str>,
        episode: Option<&str>,
        douban_id: Option<u64>,
    ) -> bool {
        year.is_some()
            && year == self.year.as_deref()
            && self
                .douban_id
                .zip(douban_id)
                .is_none_or(|(cached, requested)| cached == requested)
            && episode.is_some()
            && episode == self.episode_identity.as_deref()
            && !title.trim().is_empty()
            && title.chars().count() < 160
            && normalized_title(title) == normalized_title(&self.title)
    }

    fn preference(
        &self,
        id: &str,
        selection: &Selection,
        scope: &Scope,
    ) -> (bool, bool, bool, u64, u64) {
        let preferred = scope.playback
            && scope.preferred_cache_id.as_deref() == Some(id)
            && scope.failed_cache_id.as_deref() != Some(id)
            && self.selection == *selection
            && (self.ready || self.progressive_plan().is_some());
        (
            preferred,
            self.ready,
            !self.paused,
            self.bytes,
            self.accessed,
        )
    }

    fn can_handoff(&self, id: &str, failed_id: Option<&str>) -> bool {
        self.automatic && !self.pinned && !self.paused && failed_id == Some(id)
    }

    fn fill_metadata(&mut self, asset: &EpisodeAddress) {
        self.year.clone_from(&asset.year);
        self.douban_id = asset.douban_id;
        self.episode_count = asset.episode_count;
        self.episode_identity.clone_from(&asset.episode_identity);
        self.source_name = Some(asset.source.name.clone());
    }
    async fn matches_filter(
        &self,
        filter: &ad_filter::Filter,
        db: &impl sea_orm::ConnectionTrait,
        user: &str,
    ) -> bool {
        self.extension != "hls"
            || filter
                .matches(
                    &self.ad_rules,
                    self.filter_ads,
                    db,
                    user,
                    &self.selection.source,
                    &self.source_revision,
                )
                .await
    }
}

fn default_quality() -> String {
    hls::Quality::default().name().into()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Asset {
    name: String,
    bytes: u64,
    sha256: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    expected_user: String,
    /// The player asked for this cache while opening the episode.
    #[serde(default)]
    playback: bool,
    /// The player queued the next episode ahead of time.
    #[serde(default)]
    prefetch: bool,
    /// The exact cache whose playback failed before the new source produced frames.
    failed_cache_id: Option<String>,
    preferred_cache_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListScope {
    expected_user: String,
    job_id: Option<String>,
    match_title: Option<String>,
    match_source: Option<String>,
    match_video_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Patch {
    expected_user: String,
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectionQuery {
    expected_user: String,
    source: String,
    video_id: String,
    episode: usize,
}

fn decode(row: Value) -> Result<Job> {
    serde_json::from_value(row).map_err(|_| Error::internal("invalid cache record"))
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
) -> Result<Arc<Cache>> {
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

fn status(active: bool, job: &Job) -> &'static str {
    if active {
        "running"
    } else if job.ready && job.size.is_some_and(|size| size == job.bytes) && job.bytes > 0 {
        "ready"
    } else {
        "paused"
    }
}

async fn view(cache: &Cache, id: &str, job: &Job) -> Value {
    let running = cache.active.lock().await.contains_key(id);
    let queued = !running && !job.ready && job.error.is_none() && cache.queued(id).await;
    let state = if queued {
        "queued"
    } else {
        status(running, job)
    };
    json!({
        "id": id,
        "source": job.selection.source,
        "videoId": job.selection.video_id,
        "episode": job.selection.episode,
        "title": job.title,
        "year": job.year,
        "doubanId": job.douban_id,
        "episodeIdentity": job.episode_identity,
        "sourceName": job.source_name,
        "automatic": job.automatic,
        "superseded": job.superseded,
        "extension": job.extension,
        "filterAds": job.filter_ads,
        "filterFingerprint": job.ad_rules.learning(),
        "quality": job.quality,
        "status": state,
        "bytes": job.bytes,
        "part": job.part,
        "parts": job.parts,
        "total": job.size,
        "error": job.error,
        "pinned": job.pinned,
        "created": job.created,
        "accessed": job.accessed,
    })
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(lookup): Query<ListScope>,
    headers: HeaderMap,
) -> Reply {
    let scope = Scope {
        expected_user: lookup.expected_user,
        ..Default::default()
    };
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let title = lookup.match_title.as_deref().map(normalized_title);
    let scoped = lookup.job_id.is_some() || title.is_some();
    let rows = match lookup.job_id {
        Some(id) if !valid_id(&id) => return Err(missing()),
        Some(id) => storage::item(&state.db, &user.username, KIND, &id)
            .await?
            .into_iter()
            .map(|row| (id.clone(), row))
            .collect(),
        None => storage::items(&state.db, &user.username, KIND).await?,
    };
    let config = state.config().await?;
    let (limit, retention, per_user) = limits(&config, state.licenses.video_cache_task_limit());
    let quality = cache_quality(&config).name();
    let mut results = Vec::new();
    let access = catalog::ArchiveAccess::load(&state, &config, &user.username).await?;
    let filter = ad_filter::Filter::load(&state, &user.username).await?;
    let mut bytes = 0u64;
    let mut ready = 0u64;
    let mut partial = 0u64;
    let mut queued = 0u64;
    for (id, row) in rows {
        if !valid_id(&id) {
            continue;
        }
        if let Some(title) = &title {
            let exact = lookup
                .match_source
                .as_deref()
                .is_some_and(|source| row["selection"]["source"] == source)
                && lookup
                    .match_video_id
                    .as_deref()
                    .is_some_and(|video| row["selection"]["videoId"] == video);
            if !exact
                && row["title"]
                    .as_str()
                    .is_none_or(|name| normalized_title(name) != *title)
            {
                continue;
            }
        }
        let job = decode(row)?;
        if job.ready {
            bytes = bytes.saturating_add(job.bytes);
            ready += 1;
        } else if job.error.is_none() {
            // In-flight bytes already sit on disk; count them so usage is truthful.
            partial = partial.saturating_add(job.bytes);
            if cache.queued(&id).await {
                queued += 1;
            }
        }
        if access.permits(&job.selection.source, &job.source_revision, job.adult) {
            let mut row = view(&cache, &id, &job).await;
            let current_filter = job.matches_filter(&filter, &state.db, &user.username).await;
            row["currentFilter"] = json!(current_filter);
            let can_stream = current_filter
                && job.quality == quality
                && state.licenses.progressive_video_cache()
                && job.progressive_plan().is_some();
            row["canStream"] = json!(can_stream);
            if can_stream
                && let Some(coverage) = match cache.board(&id) {
                    Some(live) => live.coverage(),
                    None => job.plan.as_ref().and_then(|plan| {
                        hls::coverage(
                            &plan.manifest,
                            job.assets
                                .iter()
                                .filter(|asset| asset.bytes > 0)
                                .map(|asset| asset.name.as_str()),
                        )
                    }),
                }
            {
                row["durationSeconds"] = json!(coverage.duration);
                row["playableRanges"] = json!(coverage.ranges);
            }
            results.push(row);
        } else if !scoped {
            let running = cache.active.lock().await.contains_key(&id);
            results
                .push(json!({"id":id,"status":if running { "stopping" } else { "unavailable" }}));
        }
    }
    results.sort_by(|a, b| {
        b["accessed"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["accessed"].as_u64().unwrap_or(0))
    });
    if scoped {
        return Ok(Json(json!({"jobs":results,"quality":quality})));
    }
    let mut usage = cache.usage.lock().await;
    usage.bytes = bytes.saturating_add(partial);
    usage.entries = ready;
    usage.partial = partial;
    usage.queued = queued;
    let hits = usage.hits;
    let misses = usage.misses;
    drop(usage);
    Ok(Json(json!({
        "jobs": results,
        "limit": limit,
        "used": bytes.saturating_add(partial),
        "readyBytes": bytes,
        "entries": ready,
        "partialBytes": partial,
        "queued": queued,
        "hits": hits,
        "misses": misses,
        "retentionDays": retention,
        "maxParallelPerUser": per_user,
        "quality": quality,
    })))
}

async fn record_resolution_failure(
    state: &AppState,
    user: &str,
    id: &str,
    job: &Job,
) -> Result<()> {
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    let mut latest = get_job(&tx, user, id).await?;
    if !latest.ready && !latest.paused && latest.media_revision == job.media_revision {
        latest.error = Some("network".to_owned());
        storage::put(
            &tx,
            user,
            KIND,
            id,
            serde_json::to_value(latest).map_err(Error::internal)?,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn hydrate_metadata(state: &AppState, user: &str, id: &str, job: &Job) -> Result<()> {
    let asset = catalog::episode_address(
        state,
        user,
        &job.selection.source,
        &job.selection.video_id,
        job.selection.episode,
    )
    .await?;
    if asset.media_revision() != job.media_revision
        || asset.source_revision != job.source_revision
        || normalized_title(&asset.title) != normalized_title(&job.title)
    {
        return Ok(());
    }
    let _restore = account::background_write().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    let mut latest = get_job(&tx, user, id).await?;
    if latest.source_name.is_none()
        && latest.media_revision == job.media_revision
        && latest.source_revision == job.source_revision
    {
        latest.fill_metadata(&asset);
        storage::put(
            &tx,
            user,
            KIND,
            id,
            serde_json::to_value(latest).map_err(Error::internal)?,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Commit loss of ownership with the replacement, then cancel its local worker.
async fn retire_owner(
    tx: &sea_orm::DatabaseTransaction,
    user: &str,
    displaced: Option<(String, Job)>,
) -> Result<Option<String>> {
    let Some((id, mut job)) = displaced else {
        return Ok(None);
    };
    job.superseded = true;
    job.paused = !job.ready;
    storage::put(
        tx,
        user,
        KIND,
        &id,
        serde_json::to_value(job).map_err(Error::internal)?,
    )
    .await?;
    Ok(Some(id))
}

async fn start(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(selection): Json<Selection>,
) -> Reply {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let config = state.config().await?;
    let automatic = scope.playback || scope.prefetch;
    if automatic && (!state.licenses.progressive_video_cache() || !playback_cache(&config)) {
        return Err(Error::forbidden());
    }
    if selection.source.len() > 512 || selection.video_id.len() > 128 {
        return Err(Error::bad("Invalid video source or ID"));
    }
    // Cleared on every early return; a queued job clears it once its plan exists.
    let mut starting = Starting::new(&cache, &user.username, &selection.source, scope.playback);
    let asset = catalog::episode_address(
        &state,
        &user.username,
        &selection.source,
        &selection.video_id,
        selection.episode,
    )
    .await?;
    starting.resolve(&asset.media_revision());
    // The relay never serves personal sources from the cache.
    if automatic && asset.source.personal_revision.is_some() {
        return Err(Error::forbidden());
    }
    let _gate = cache.changes.lock().await;
    authorize(&state, &user, &scope, &headers).await?;
    let filter = ad_filter::Filter::load(&state, &user.username).await?;
    let digest = account::session_digest(&headers)?;
    let access = catalog::ArchiveAccess::load(&state, &config, &user.username).await?;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let config = storage::locked_config(&tx).await?;
    if !plugins::preferences::enabled(&tx, &user.username, PLUGIN).await?
        || !site_enabled(&config)
        || automatic && !playback_cache(&config)
    {
        return Err(Error::forbidden());
    }
    let quality = cache_quality(&config).name().to_owned();
    let revision = asset.media_revision();
    let failed_id = scope.failed_cache_id.as_deref().filter(|_| scope.playback);
    let mut existing = None;
    let mut winner: Option<(String, Job)> = None;
    let mut displaced = None;
    for (id, row) in storage::items(&tx, &user.username, KIND).await? {
        let job = decode(row)?;
        if !valid_id(&id) {
            continue;
        }
        let exact = job.selection == selection;
        let related = automatic
            && job.selection.source != selection.source
            && (job.extension != "hls" || job.ad_rules.matches_mode(&filter, &selection.source))
            && access.public_source(&job.selection.source)
            && job.same_episode(
                &asset.title,
                asset.year.as_deref(),
                asset.episode_identity.as_deref(),
                asset.douban_id,
            );
        if !(exact || related) || !job.matches_filter(&filter, &tx, &user.username).await {
            continue;
        }
        let current = job.quality == quality
            && access.permits(&job.selection.source, &job.source_revision, job.adult)
            && (!exact || job.media_revision == revision);
        if current && related && !job.superseded && job.can_handoff(&id, failed_id) {
            displaced = Some((id, job));
            continue;
        }
        if current && !job.superseded && job.error.is_none() && (automatic || !job.paused) {
            // A pending row already owns the work even in the interval between commit and dispatch.
            if winner.as_ref().is_none_or(|(key, old)| {
                job.preference(&id, &selection, &scope) > old.preference(key, &selection, &scope)
            }) {
                winner = Some((id, job));
            }
        } else if exact && existing.is_none() {
            existing = Some((id, job));
        }
    }
    if let Some((id, mut job)) = winner {
        if job.automatic && !automatic {
            job.automatic = false;
            storage::put(
                &tx,
                &user.username,
                KIND,
                &id,
                serde_json::to_value(&job).map_err(Error::internal)?,
            )
            .await?;
        }
        let stop_id = retire_owner(&tx, &user.username, displaced).await?;
        tx.commit().await?;
        if let Some(stop_id) = stop_id {
            cache.stop_job(&stop_id).await;
        }
        if scope.playback
            && let Some(item) = cache
                .queue
                .lock()
                .await
                .iter_mut()
                .find(|item| item.id == id)
        {
            item.priority = true;
            cache.kick(&state);
        }
        return Ok(Json(view(&cache, &id, &job).await));
    }
    if let Some((id, _)) = &existing
        && cache.active.lock().await.contains_key(id)
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Video cache still running".into(),
        ));
    }
    fs::create_dir_all(&cache.root).await.map_err(disk)?;
    let paths = cache.job_ids(&tx).await?;
    cache.collect_orphans(&paths).await?;
    if existing.is_none() && paths.len() >= MAX_CACHE_ENTRIES {
        return Err(full());
    }
    let (id, previous) = existing.map_or_else(
        || (format!("{:032x}", rand::random::<u128>()), None),
        |(id, job)| (id, Some(job)),
    );
    let previous_was_automatic = previous.as_ref().is_none_or(|job| job.automatic);
    let preserve = previous.filter(|job| {
        job.media_revision == asset.media_revision()
            && job.source_revision == asset.source_revision
            && job.quality == quality
    });
    let ad_rules = filter.pending(&selection.source);
    let job = Job {
        selection,
        title: asset.title.clone(),
        year: asset.year.clone(),
        douban_id: asset.douban_id,
        episode_identity: asset.episode_identity.clone(),
        episode_count: asset.episode_count,
        source_name: Some(asset.source.name.clone()),
        automatic: automatic && previous_was_automatic,
        superseded: false,
        extension: "hls".into(),
        adult: asset.adult,
        source_revision: asset.source_revision.clone(),
        media_revision: asset.media_revision(),
        quality,
        filter_ads: filter.enabled(),
        ad_rules,
        ad_skipped: false,
        assets: preserve
            .as_ref()
            .map(|job| job.assets.clone())
            .unwrap_or_default(),
        bytes: preserve.as_ref().map_or(0, |job| job.bytes),
        parts: preserve.as_ref().map_or(0, |job| job.parts),
        part: preserve.as_ref().map_or(0, |job| job.part),
        size: preserve.as_ref().and_then(|job| job.size),
        ready: false,
        paused: false,
        error: None,
        created: now(),
        accessed: now(),
        pinned: preserve.as_ref().is_some_and(|job| job.pinned),
        attempts: 0,
        etag: preserve.as_ref().and_then(|job| job.etag.clone()),
        plan: preserve.as_ref().and_then(|job| job.plan.clone()),
    };
    {
        let queue = cache.queue.lock().await;
        if !queue.iter().any(|item| item.id == id) && queue.len() >= MAX_QUEUE_ENTRIES {
            return Err(full());
        }
    }
    let stop_id = retire_owner(&tx, &user.username, displaced).await?;
    storage::put(
        &tx,
        &user.username,
        KIND,
        &id,
        serde_json::to_value(&job).map_err(Error::internal)?,
    )
    .await?;
    tx.commit().await?;
    if let Some(stop_id) = stop_id {
        cache.stop_job(&stop_id).await;
    }
    // A batch pick queues behind the running episode instead of failing.
    {
        let mut queue = cache.queue.lock().await;
        queue.retain(|item| item.id != id);
        queue.push(Pending {
            id: id.clone(),
            user: user.username.clone(),
            digest: Some(digest),
            priority: scope.playback,
        });
    }
    starting.keep();
    let current = view(&cache, &id, &job).await;
    cache.kick(&state);
    Ok(Json(current))
}

struct Runner {
    state: AppState,
    cache: Arc<Cache>,
    user: String,
    digest: Option<String>,
    id: String,
    asset: EpisodeAddress,
    stop: CancellationToken,
}

impl Runner {
    async fn permitted(&self, job: &Job) -> Result<()> {
        if let Some(digest) = &self.digest {
            let current = account::session_user(&self.state, digest).await?;
            if current.username != self.user {
                return Err(Error::forbidden());
            }
        }
        if !permitted(&self.state, &self.user).await?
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
        let mut value = serde_json::to_value(job).map_err(Error::internal)?;
        value["accessed"] = json!(job.accessed.max(current.accessed));
        value["paused"] = Value::Bool(current.paused);
        value["pinned"] = Value::Bool(current.pinned);
        value["superseded"] = Value::Bool(current.superseded);
        value["automatic"] = Value::Bool(current.automatic);
        if job.source_name.is_none() && current.source_name.is_some() {
            value["sourceName"] = json!(current.source_name);
            value["episodeCount"] = json!(current.episode_count);
            value["episodeIdentity"] = json!(current.episode_identity);
            value["year"] = json!(current.year);
        }
        storage::put(&tx, &self.user, KIND, &self.id, value).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn run(self, mut job: Job) {
        let result = tokio::select! {
            _ = self.stop.cancelled() => Ok(()),
            result = self.copy(&mut job) => result,
        };
        if let Err(error) = result {
            job.error = Some(error_code(&error));
        }
        // Keep every asset that landed, including ones a viewer fetched, for a resume.
        if !job.ready
            && let Some(board) = self.cache.board(&self.id)
        {
            job.assets = board
                .finished()
                .into_iter()
                .map(|(name, bytes, sha256)| Asset {
                    name,
                    bytes,
                    sha256,
                })
                .collect();
            job.part = job.assets.len() as u64;
            job.bytes = job.assets.iter().map(|asset| asset.bytes).sum();
        }
        if let Err(error) = self.checkpoint(&job).await
            && error.0 == StatusCode::NOT_FOUND
        {
            let _ = remove_dir(&self.cache.path(&self.id)).await;
        }
        tracing::info!(id = %self.id, bytes = job.bytes, ready = job.ready, error = ?job.error, "cache job finished");
        self.cache.release(&self.id);
        self.cache
            .mark_starting(&self.user, &job.selection.source, None, false);
        self.cache.active.lock().await.remove(&self.id);
        self.cache.refresh_usage(&self.state.db).await.ok();
        self.cache.kick(&self.state);
    }

    async fn copy(&self, job: &mut Job) -> Result<()> {
        self.permitted(job).await?;
        let filter = ad_filter::Filter::load(&self.state, &self.user).await?;
        if filter.enabled() != job.filter_ads
            || !job.ad_rules.matches_mode(&filter, &job.selection.source)
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "cache_filter_unavailable".into(),
            ));
        }
        let episode = ad_filter::Episode {
            work: job.selection.video_id.clone(),
            number: job.selection.episode,
        };
        let config = self.state.config().await?;
        let quality = hls::Quality::from_name(&job.quality).unwrap_or_default();
        let path = self.cache.path(&self.id);
        fs::create_dir_all(path.join("media")).await.map_err(disk)?;
        let mut target = self.asset.address.clone();
        let mut playlist = None;
        for _ in 0..4 {
            let (final_url, response) = self.fetch(&target).await?;
            let kind = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let path = final_url.path().to_ascii_lowercase();
            let mpeg = kind.contains("mpegurl");
            if mpeg || path.ends_with(".m3u8") {
                let bytes = response.bytes().await.map_err(|_| network())?;
                if bytes.len() > 4 * 1024 * 1024 {
                    return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "cache_large".into()));
                }
                let text = String::from_utf8_lossy(&bytes);
                let (filtered, ad_rules) = filter
                    .clean(
                        &self.state,
                        ad_filter::Media {
                            user: &self.user,
                            source: &self.asset.source,
                            source_revision: &job.source_revision,
                            episode: Some(&episode),
                        },
                        &text,
                        &final_url,
                    )
                    .await;
                match hls::parse(filtered.as_deref().unwrap_or(&text), &final_url, quality)? {
                    hls::Parsed::Variant(url) => {
                        target = url;
                        continue;
                    }
                    hls::Parsed::Media(found) => {
                        job.ad_skipped = filtered.is_some();
                        job.ad_rules = ad_rules;
                        playlist = Some(found);
                        break;
                    }
                }
            }
            if matches!(
                kind.as_str(),
                "text/html" | "application/json" | "application/xhtml+xml"
            ) {
                return Err(invalid_type());
            }
            let ext = path
                .rsplit_once('.')
                .map(|(_, ext)| ext)
                .filter(|ext| matches!(*ext, "mp4" | "m4v" | "webm" | "mkv" | "mov"))
                .unwrap_or("mp4");
            // A single file has no segment plan to play from while it downloads.
            self.cache
                .mark_starting(&self.user, &job.selection.source, None, false);
            return self.copy_file(&final_url, ext, response, job).await;
        }
        let playlist =
            playlist.ok_or_else(|| Error(StatusCode::BAD_GATEWAY, "cache_network".into()))?;
        let manifest = playlist.manifest;
        let plan = live::Plan {
            media_revision: job.media_revision.clone(),
            filter_ads: job.filter_ads,
            ad_rules: job.ad_rules.clone(),
            source_revision: job.source_revision.clone(),
            ad_skipped: job.ad_skipped,
            manifest: manifest.clone(),
            ua: self.asset.source.ua.clone(),
            assets: playlist
                .assets
                .iter()
                .map(|asset| live::PlanAsset {
                    name: asset.name.clone(),
                    url: asset.url.to_string(),
                    segment: asset.kind == hls::AssetKind::Segment,
                })
                .collect(),
        };
        // Keep finished segments from an earlier attempt so a resume skips them.
        let previous: HashMap<&str, &Asset> = job
            .assets
            .iter()
            .map(|asset| (asset.name.as_str(), asset))
            .collect();
        let previous_urls = job.plan.as_ref().map(|plan| {
            plan.assets
                .iter()
                .map(|asset| (asset.name.as_str(), asset.url.as_str()))
                .collect::<HashMap<_, _>>()
        });
        job.parts = plan.assets.len() as u64;
        job.part = 0;
        job.size = None;
        let board = Arc::new(live::Live::new(&self.user, &job.selection.source, plan));
        // Keep segments an earlier attempt or a viewer already stored.
        for (index, asset) in board.plan.assets.iter().enumerate() {
            if let Some(done) = previous.get(asset.name.as_str())
                && previous_urls
                    .as_ref()
                    .is_none_or(|urls| urls.get(asset.name.as_str()) == Some(&asset.url.as_str()))
                && verified(&self.cache.media(&self.id).join(&asset.name), done).await
            {
                board.finish(index, done.bytes, done.sha256.clone());
            }
        }
        job.assets = board
            .finished()
            .into_iter()
            .map(|(name, bytes, sha256)| Asset {
                name,
                bytes,
                sha256,
            })
            .collect();
        job.bytes = job.assets.iter().map(|asset| asset.bytes).sum();
        job.part = job.assets.len() as u64;
        job.plan = Some((*board.plan).clone());
        self.checkpoint(job).await?;
        self.cache.adopt(&self.id, &board);
        let total = self.download(job, &board, segment_workers(&config)).await?;
        job.assets = board
            .finished()
            .into_iter()
            .map(|(name, bytes, sha256)| Asset {
                name,
                bytes,
                sha256,
            })
            .collect();
        let manifest_path = self.cache.manifest(&self.id);
        let temporary = manifest_path.with_extension("tmp");
        fs::write(&temporary, manifest.as_bytes())
            .await
            .map_err(disk)?;
        fs::rename(&temporary, &manifest_path).await.map_err(disk)?;
        job.size = Some(total);
        job.bytes = total;
        job.extension = "hls".into();
        job.ready = true;
        job.error = None;
        job.plan = None;
        self.permitted(job).await?;
        self.checkpoint(job).await?;
        if let Err(error) = self.evict().await {
            tracing::warn!(id = %self.id, error = %error.1, "cache eviction failed");
        }
        Ok(())
    }

    async fn fetch(&self, target: &url::Url) -> Result<(url::Url, reqwest::Response)> {
        fetch_url(&self.state.http, &self.asset.source.ua, target).await
    }

    async fn copy_file(
        &self,
        _url: &url::Url,
        ext: &str,
        mut response: reqwest::Response,
        job: &mut Job,
    ) -> Result<()> {
        let path = self.cache.media(&self.id).join(format!("1.{ext}"));
        let temporary = path.with_extension("part");
        let mut file = File::create(&temporary).await.map_err(disk)?;
        let mut hasher = Sha256::new();
        let mut bytes = 0u64;
        let mut reported = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
            bytes = bytes.saturating_add(chunk.len() as u64);
            if bytes > MAX_ASSET_BYTES {
                return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "cache_large".into()));
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(disk)?;
            if bytes - reported >= 256 * 1024 {
                reported = bytes;
                job.bytes = reported;
                self.permitted(job).await?;
            }
        }
        file.sync_all().await.map_err(disk)?;
        fs::rename(&temporary, &path).await.map_err(disk)?;
        let manifest = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:3600\n#EXTINF:3600,\n1.{ext}\n#EXT-X-ENDLIST\n"
        );
        let manifest_path = self.cache.manifest(&self.id);
        let temporary = manifest_path.with_extension("tmp");
        fs::write(&temporary, manifest.as_bytes())
            .await
            .map_err(disk)?;
        fs::rename(&temporary, &manifest_path).await.map_err(disk)?;
        job.assets = vec![Asset {
            name: format!("1.{ext}"),
            bytes,
            sha256: format!("{:x}", hasher.finalize()),
        }];
        job.size = Some(bytes);
        job.bytes = bytes;
        job.extension = ext.to_owned();
        job.ad_skipped = false;
        job.plan = None;
        job.ready = true;
        job.error = None;
        self.checkpoint(job).await?;
        self.evict().await?;
        Ok(())
    }

    /// Fetch missing assets with `workers` parallel downloads. The board decides
    /// the order, so the episode fills from the viewer's position forward.
    async fn download(&self, job: &mut Job, board: &live::Live, workers: usize) -> Result<u64> {
        let mut running = futures_util::stream::FuturesUnordered::new();
        let mut last_checkpoint = tokio::time::Instant::now();
        loop {
            while running.len() < workers.max(1)
                && let Some(index) = board.next()
            {
                let asset = &board.plan.assets[index];
                let path = self.cache.media(&self.id).join(&asset.name);
                let http = &self.state.http;
                let ua = board.plan.ua.as_str();
                running.push(async move {
                    let url = url::Url::parse(&asset.url).map_err(|_| invalid_type())?;
                    let result = fetch_asset(http, ua, &url, &path, SEGMENT_ATTEMPTS).await;
                    Ok::<_, Error>((index, result))
                });
            }
            if running.is_empty() {
                if board.complete() {
                    break;
                }
                // A viewer holds the remaining assets; wait for it to finish them.
                board.changed(Duration::from_secs(1)).await;
                continue;
            }
            let next = tokio::select! {
                next = running.next() => next,
                // A seek moves the read position; refill the free slots right away.
                () = board.changed(Duration::from_secs(1)) => continue,
            };
            let Some(done) = next else { continue };
            let (index, result) = done?;
            match result {
                Ok((bytes, digest)) => board.finish(index, bytes, digest),
                Err(error) => {
                    board.release(index);
                    return Err(error);
                }
            }
            let finished = board.finished();
            job.part = finished.len() as u64;
            job.bytes = finished.iter().map(|(_, bytes, _)| bytes).sum();
            if job.bytes > MAX_EPISODE_BYTES {
                return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "cache_large".into()));
            }
            if last_checkpoint.elapsed() >= Duration::from_secs(2) {
                last_checkpoint = tokio::time::Instant::now();
                self.permitted(job).await?;
                job.assets = finished
                    .into_iter()
                    .map(|(name, bytes, sha256)| Asset {
                        name,
                        bytes,
                        sha256,
                    })
                    .collect();
                self.checkpoint(job).await?;
            }
        }
        Ok(board.finished().iter().map(|(_, bytes, _)| bytes).sum())
    }

    async fn evict(&self) -> Result<()> {
        self.cache.evict(&self.state).await
    }
}

/// An asset left by an earlier attempt still matches its recorded size and digest.
async fn verified(path: &FsPath, asset: &Asset) -> bool {
    asset.bytes > 0
        && fs::metadata(path)
            .await
            .is_ok_and(|meta| meta.len() == asset.bytes)
        && fs::read(path)
            .await
            .is_ok_and(|bytes| format!("{:x}", Sha256::digest(&bytes)) == asset.sha256)
}

async fn fetch_url(
    http: &reqwest::Client,
    ua: &str,
    target: &url::Url,
) -> Result<(url::Url, reqwest::Response)> {
    let mut target = target.clone();
    for _ in 0..=4 {
        let response = http
            .get(target.clone())
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::USER_AGENT, user_agent(ua))
            .send()
            .await
            .map_err(|_| network())?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(network)?;
            target = target.join(location).map_err(|_| network())?;
            continue;
        }
        if !response.status().is_success() {
            return Err(network());
        }
        let final_url = response.url().clone();
        return Ok((final_url, response));
    }
    Err(network())
}

/// Download one asset with a per-attempt timeout and bounded retries.
/// Oversized assets fail immediately; retrying cannot fix them.
async fn fetch_asset(
    http: &reqwest::Client,
    ua: &str,
    url: &url::Url,
    path: &FsPath,
    attempts: u32,
) -> Result<(u64, String)> {
    let mut last = network();
    for attempt in 0..attempts {
        if attempt > 0 {
            tokio::time::sleep(segment_backoff(attempt)).await;
        }
        match tokio::time::timeout(SEGMENT_TIMEOUT, download_asset(http, ua, url, path)).await {
            Ok(Ok(done)) => return Ok(done),
            Ok(Err(error)) if error.0 == StatusCode::PAYLOAD_TOO_LARGE => return Err(error),
            Ok(Err(error)) => last = error,
            Err(_) => last = network(),
        }
        let _ = fs::remove_file(path.with_extension("part")).await;
    }
    Err(last)
}

async fn download_asset(
    http: &reqwest::Client,
    ua: &str,
    url: &url::Url,
    path: &FsPath,
) -> Result<(u64, String)> {
    let temporary = path.with_extension("part");
    let (_, mut response) = fetch_url(http, ua, url).await?;
    let expected = response.content_length();
    let mut file = File::create(&temporary).await.map_err(disk)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
        bytes = bytes.saturating_add(chunk.len() as u64);
        if bytes > MAX_ASSET_BYTES {
            return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "cache_large".into()));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(disk)?;
    }
    if expected.is_some_and(|expected| expected != bytes) {
        return Err(network());
    }
    let digest = format!("{:x}", hasher.finalize());
    file.sync_all().await.map_err(disk)?;
    fs::rename(&temporary, path).await.map_err(disk)?;
    Ok((bytes, digest))
}

struct WatchedExpiry {
    episodes: Option<u64>,
    movies: Option<u64>,
    percent: u64,
}

impl WatchedExpiry {
    fn from_config(config: &Value) -> Self {
        let cache = &config["VideoCacheConfig"];
        Self {
            episodes: crate::config::watched_delay(cache, "watchedEpisode")
                .ok()
                .flatten(),
            movies: crate::config::watched_delay(cache, "watchedMovie")
                .ok()
                .flatten(),
            percent: config["SiteConfig"]["EpisodeWatchedPercent"]
                .as_u64()
                .unwrap_or(90),
        }
    }

    fn due(&self, job: &Job, row: &Value, now: u64) -> bool {
        let Some(count) = row["total_episodes"].as_u64() else {
            return false;
        };
        let episode = job.selection.episode as u64;
        if !job.ready
            || job.pinned
            || !(1..=count).contains(&episode)
            || row["index"].as_u64() != Some(episode)
            || row["media_key"] != job.selection.media_key()
        {
            return false;
        }
        // Offline playback of episode one may only know the current index.
        let series = count > 1
            || job.episode_count > 1
            || job
                .episode_identity
                .as_deref()
                .is_some_and(|id| id.starts_with("label:"));
        let Some(delay) = (if series { self.episodes } else { self.movies }) else {
            return false;
        };
        let (Some(saved), Some(position), Some(duration)) = (
            row["save_time"].as_u64(),
            row["play_time"].as_f64(),
            row["total_time"].as_f64(),
        ) else {
            return false;
        };
        duration > 0.
            && position <= duration
            && position * 100. >= duration * self.percent as f64
            && saved > 0
            && saved / 1000 >= job.created
            && now.saturating_mul(1000).saturating_sub(saved) >= delay * 1000
    }

    async fn expired(
        &self,
        db: &sea_orm::DatabaseConnection,
        jobs: &[(String, String, Job)],
        now: u64,
    ) -> Result<HashSet<String>> {
        use account::watch_history;
        use sea_orm::ExprTrait;
        use storage::entities::entry::{Column, Entity};
        let mut expired = HashSet::new();
        if self.episodes.is_none() && self.movies.is_none() {
            return Ok(expired);
        }
        // Query only exact owner/episode pairs and bound SQL parameters per batch.
        for batch in jobs.chunks(100) {
            let mut wanted = HashMap::new();
            let mut condition = sea_orm::Condition::any();
            for (id, owner, job) in batch {
                if job.pinned || !job.ready {
                    continue;
                }
                let key =
                    watch_history::key(&job.selection.media_key(), job.selection.episode as u64);
                condition = condition.add(Column::Username.eq(owner).and(Column::Key.eq(&key)));
                wanted
                    .entry((owner.as_str(), key))
                    .or_insert_with(Vec::new)
                    .push((id, job));
            }
            if wanted.is_empty() {
                continue;
            }
            for row in Entity::find()
                .filter(Column::Kind.eq(watch_history::KIND))
                .filter(condition)
                .all(db)
                .await?
            {
                if let Some(matches) = wanted.get(&(row.username.as_str(), row.key)) {
                    for &(id, job) in matches {
                        if self.due(job, &row.value, now) {
                            expired.insert(id.clone());
                        }
                    }
                }
            }
        }
        Ok(expired)
    }
}

impl Selection {
    fn media_key(&self) -> String {
        format!("{}+{}", self.source, self.video_id)
    }
}

impl Cache {
    /// Drop expired entries first, then the least recently used ones, until the
    /// cache fits its configured size. Pinned entries stay.
    async fn evict(&self, state: &AppState) -> Result<()> {
        let config = state.config().await?;
        let (limit, retention, _) = limits(&config, state.licenses.video_cache_task_limit());
        let now = now();
        let rows = storage::entities::entry::Entity::find()
            .filter(storage::entities::entry::Column::Kind.eq(KIND))
            .all(&state.db)
            .await?;
        let mut ready: Vec<(String, String, Job)> = Vec::new();
        let mut total = 0u64;
        for row in rows {
            let Ok(job) = serde_json::from_value::<Job>(row.value) else {
                continue;
            };
            if !job.ready && !job.superseded {
                continue;
            }
            total = total.saturating_add(job.bytes);
            ready.push((row.key, row.username, job));
        }
        let watched = WatchedExpiry::from_config(&config)
            .expired(&state.db, &ready, now)
            .await?;
        ready.retain(|(_, _, job)| !job.pinned);
        let expired = |id: &str, job: &Job| {
            watched.contains(id)
                || (retention > 0
                    && job.accessed > 0
                    && now.saturating_sub(job.accessed) > retention * 86_400)
        };
        ready.sort_by_key(|(id, _, job)| (!expired(id, job), job.accessed));
        let mut removed = 0;
        for (id, owner, job) in ready {
            if total <= limit && !expired(&id, &job) {
                break;
            }
            if self.active.lock().await.contains_key(&id) {
                continue;
            }
            if remove_dir(&self.path(&id)).await.is_err() {
                continue;
            }
            storage::remove(&state.db, &owner, KIND, Some(&id)).await?;
            total = total.saturating_sub(job.bytes);
            removed += 1;
        }
        if removed > 0 {
            self.refresh_usage(&state.db).await.ok();
        }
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
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let _gate = cache.changes.lock().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let mut job = get_job(&tx, &user.username, &id).await?;
    if job.ready {
        return Ok(StatusCode::NO_CONTENT);
    }
    job.paused = true;
    storage::put(
        &tx,
        &user.username,
        KIND,
        &id,
        serde_json::to_value(job).map_err(Error::internal)?,
    )
    .await?;
    tx.commit().await?;
    cache.queue.lock().await.retain(|item| item.id != id);
    if let Some((username, token)) = cache.active.lock().await.get(&id)
        && username == &user.username
    {
        token.cancel();
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn patch(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Patch>,
) -> Reply {
    let cache = authorize(
        &state,
        &user,
        &Scope {
            expected_user: input.expected_user,
            ..Default::default()
        },
        &headers,
    )
    .await?;
    let _gate = cache.changes.lock().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let mut job = get_job(&tx, &user.username, &id).await?;
    job.pinned = input.pinned;
    storage::put(
        &tx,
        &user.username,
        KIND,
        &id,
        serde_json::to_value(&job).map_err(Error::internal)?,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(view(&cache, &id, &job).await))
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let _gate = cache.changes.lock().await;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    get_job(&tx, &user.username, &id).await?;
    if !plugins::preferences::enabled(&tx, &user.username, PLUGIN).await? {
        return Err(Error::forbidden());
    }
    if cache.active.lock().await.contains_key(&id) {
        return Err(Error(
            StatusCode::CONFLICT,
            "Video cache still running".into(),
        ));
    }
    remove_dir(&cache.path(&id)).await?;
    storage::remove(&tx, &user.username, KIND, Some(&id)).await?;
    tx.commit().await?;
    cache.refresh_usage(&state.db).await.ok();
    Ok(StatusCode::NO_CONTENT)
}

async fn clear(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let _gate = cache.changes.lock().await;
    let active = cache.active.lock().await.clone();
    let mut removed = 0;
    for (id, row) in storage::items(&state.db, &user.username, KIND).await? {
        if !valid_id(&id) || active.contains_key(&id) {
            continue;
        }
        let job = decode(row)?;
        if job.pinned {
            continue;
        }
        remove_dir(&cache.path(&id)).await?;
        storage::remove(&state.db, &user.username, KIND, Some(&id)).await?;
        removed += 1;
    }
    cache.refresh_usage(&state.db).await.ok();
    Ok(Json(json!({"removed":removed})))
}

async fn collect(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<SelectionQuery>,
    headers: HeaderMap,
) -> Reply {
    let scope = Scope {
        expected_user: query.expected_user,
        ..Default::default()
    };
    authorize(&state, &user, &scope, &headers).await?;
    let filter = ad_filter::Filter::load(&state, &user.username).await?;
    let selection = Selection {
        source: query.source,
        video_id: query.video_id,
        episode: query.episode,
    };
    for (id, row) in storage::items(&state.db, &user.username, KIND).await? {
        let job = decode(row)?;
        if job.selection == selection
            && valid_id(&id)
            && job.matches_filter(&filter, &state.db, &user.username).await
        {
            return Ok(Json(json!({"id":id})));
        }
    }
    Err(missing())
}

async fn asset(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path((id, name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    if !name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()) && ext.len() <= 5
    }) {
        return Err(missing());
    }
    let gate = cache.changes.lock().await;
    let job = get_job(&state.db, &user.username, &id).await?;
    if !job.ready || !accessible(&state, &user.username, &job).await? {
        return Err(missing());
    }
    let Some(asset) = job.assets.iter().find(|asset| asset.name == name) else {
        return Err(missing());
    };
    let path = cache.media(&id).join(&asset.name);
    let file = File::open(&path).await.map_err(disk)?;
    let size = file.metadata().await.map_err(disk)?.len();
    if size != asset.bytes || size == 0 {
        return Err(missing());
    }
    authorize(&state, &user, &scope, &headers).await?;
    drop(gate);
    let mut usage = cache.usage.lock().await;
    usage.hits += 1;
    drop(usage);
    serve_file(file, &path, size, &headers, &method).await
}

/// Serve one asset of an episode that is still being cached. A finished asset
/// comes from disk; one a worker is fetching is awaited; a missing one is fetched
/// now, stored for the cache, and served. Each request also moves the workers'
/// reading position to the viewer.
async fn live_asset(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path((id, name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    if !state.licenses.progressive_video_cache() {
        return Err(Error::forbidden());
    }
    let job = get_job(&state.db, &user.username, &id).await?;
    if !accessible(&state, &user.username, &job).await? {
        return Err(missing());
    }
    let filter = ad_filter::Filter::load(&state, &user.username).await?;
    if job.quality != cache_quality(&state.config().await?).name()
        || !job.matches_filter(&filter, &state.db, &user.username).await
    {
        return Err(missing());
    }
    // A completed job serves exactly like the asset route.
    if job.ready {
        return asset(
            State(state),
            Extension(user),
            Query(scope),
            Path((id, name)),
            method,
            headers,
        )
        .await;
    }
    let plan = job.progressive_plan().ok_or_else(missing)?;
    let board = if job.paused { None } else { cache.board(&id) };
    let index = plan.index(&name).ok_or_else(missing)?;
    let path = cache.media(&id).join(&name);
    if let Some(board) = &board {
        board.focus(index);
    }
    let deadline = tokio::time::Instant::now() + LIVE_WAIT;
    loop {
        let claim = match &board {
            Some(board) => board.claim(index),
            // Paused job: the record says which assets landed.
            None => match job.assets.iter().find(|asset| asset.name == name) {
                Some(done) => live::Claim::Done(done.bytes),
                // Without a running job nothing coordinates writers; just relay.
                None => return relay_once(&state, plan, index, &method, None).await,
            },
        };
        match claim {
            live::Claim::Done(bytes) => {
                let file = File::open(&path).await.map_err(disk)?;
                let size = file.metadata().await.map_err(disk)?.len();
                if size != bytes || size == 0 {
                    return Err(missing());
                }
                cache.usage.lock().await.hits += 1;
                return serve_file(file, &path, size, &headers, &method).await;
            }
            live::Claim::Busy if tokio::time::Instant::now() < deadline => {
                board
                    .as_ref()
                    .ok_or_else(missing)?
                    .changed(Duration::from_millis(500))
                    .await;
            }
            live::Claim::Busy => {
                // A slow worker must not stall playback; read the source directly.
                return relay_once(&state, plan, index, &method, None).await;
            }
            live::Claim::Mine => break,
        }
    }
    let hold = live::Hold::new(board.ok_or_else(missing)?, index);
    relay_once(&state, plan, index, &method, Some((hold, path))).await
}

/// Stream one asset from its source to the viewer. With a hold, the bytes are
/// also written to the cache and the asset is marked finished once complete;
/// an aborted request leaves no partial asset behind.
async fn relay_once(
    state: &AppState,
    plan: &live::Plan,
    index: usize,
    method: &Method,
    store: Option<(live::Hold, PathBuf)>,
) -> Result<Response> {
    let asset = &plan.assets[index];
    let url = url::Url::parse(&asset.url).map_err(|_| missing())?;
    let (_, mut response) = fetch_url(&state.http, &plan.ua, &url).await?;
    let expected = response.content_length();
    let mut reply = Response::builder()
        .header(header::CONTENT_TYPE, media_mime(FsPath::new(&asset.name)))
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "private, no-store");
    // A stored body finalizes the file on EOF. Keep that poll necessary even
    // when the upstream declared a length, so the last chunk commits the asset.
    if let Some(length) = expected.filter(|_| store.is_none() || *method == Method::HEAD) {
        reply = reply.header(header::CONTENT_LENGTH, length);
    }
    if *method == Method::HEAD {
        return reply.body(Body::empty()).map_err(Error::internal);
    }
    let Some((hold, path)) = store else {
        return reply
            .body(Body::from_stream(response.bytes_stream()))
            .map_err(Error::internal);
    };
    let temporary = path.with_extension("part");
    let mut file = File::create(&temporary).await.map_err(disk)?;
    let body = async_stream::stream! {
        let mut hasher = Sha256::new();
        let mut bytes = 0u64;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    bytes = bytes.saturating_add(chunk.len() as u64);
                    if bytes > MAX_ASSET_BYTES {
                        yield Err(io::Error::other("asset too large"));
                        return;
                    }
                    hasher.update(&chunk);
                    if let Err(error) = file.write_all(&chunk).await {
                        yield Err(error);
                        return;
                    }
                    yield Ok(chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    yield Err(io::Error::other(error));
                    return;
                }
            }
        }
        if expected.is_some_and(|expected| expected != bytes)
            || file.sync_all().await.is_err()
            || fs::rename(&temporary, &path).await.is_err()
        {
            return;
        }
        hold.finish(bytes, format!("{:x}", hasher.finalize()));
    };
    reply.body(Body::from_stream(body)).map_err(Error::internal)
}

fn media_mime(path: &FsPath) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("ts") => "video/mp2t",
        Some("m4s") => "video/iso.segment",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("vtt") => "text/vtt",
        Some("key") => "application/octet-stream",
        _ => "application/octet-stream",
    }
}

async fn serve_file(
    mut file: File,
    path: &FsPath,
    size: u64,
    headers: &HeaderMap,
    method: &Method,
) -> Result<Response> {
    let mime = media_mime(path);
    let interval = if headers.contains_key(header::IF_RANGE) {
        None
    } else {
        headers.get(header::RANGE)
    };
    let mut reply = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "private, max-age=3600");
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
        .body(if *method == Method::HEAD {
            Body::empty()
        } else {
            Body::from_stream(ReaderStream::new(file.take(length)))
        })
        .map_err(Error::internal)
}

async fn manifest<const ALLOW_PARTIAL: bool>(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let cache = authorize(&state, &user, &scope, &headers).await?;
    let gate = cache.changes.lock().await;
    let job = get_job(&state.db, &user.username, &id).await?;
    if !accessible(&state, &user.username, &job).await?
        || job.quality != cache_quality(&state.config().await?).name()
    {
        return Err(missing());
    }
    let filter = ad_filter::Filter::load(&state, &user.username).await?;
    if !job.matches_filter(&filter, &state.db, &user.username).await {
        return Err(missing());
    }
    let (text, names, route) = if job.ready {
        let text = fs::read_to_string(cache.manifest(&id))
            .await
            .map_err(|_| missing())?;
        (
            text,
            job.assets.iter().map(|asset| asset.name.clone()).collect(),
            "asset",
        )
    } else if ALLOW_PARTIAL {
        if !state.licenses.progressive_video_cache() {
            return Err(Error::forbidden());
        }
        let plan = job.progressive_plan().ok_or_else(missing)?;
        (plan.manifest.clone(), plan.names(), "live")
    } else {
        return Err(missing());
    };
    authorize(&state, &user, &scope, &headers).await?;
    drop(gate);
    let mut usage = cache.usage.lock().await;
    usage.hits += 1;
    drop(usage);
    if let Err(error) = cache.touch(&state.db, &user.username, &id).await {
        tracing::warn!(id = %id, error = %error.1, "cache access time update failed");
    }
    let rendered = catalog::rewrite_cache_manifest(&text, &names, &id, route, &user.username);
    let bytes = rendered.as_bytes();
    plugin_market::ad_skip_headers(Response::builder(), job.ad_skipped)
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(rendered)
        })
        .map_err(Error::internal)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/video-cache", get(list).post(start).delete(clear))
        .route("/api/video-cache/clear", post(clear))
        .route("/api/video-cache/collect", get(collect))
        .route(
            "/api/video-cache/{id}",
            get(manifest::<false>).delete(remove).patch(patch),
        )
        .route("/api/video-cache/{id}/pause", post(pause))
        .route("/api/video-cache/{id}/index.m3u8", get(manifest::<false>))
        .route("/api/video-cache/{id}/play.m3u8", get(manifest::<true>))
        .route("/api/video-cache/{id}/asset/{name}", get(asset))
        .route("/api/video-cache/{id}/live/{name}", get(live_asset))
}

#[cfg(test)]
mod tests;
