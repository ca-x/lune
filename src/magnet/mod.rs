//! Account-scoped, demand-driven BitTorrent playback. Each job owns an isolated swarm.
mod http;
mod source;
pub(crate) use http::interval as media_interval;
pub(crate) use source::public as public_torrent_peer;
mod storage;
#[cfg(test)]
mod tests;

use crate::{AppState, Error};
use anyhow::Context;
use axum::http::StatusCode;
use futures_util::FutureExt;
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, ManagedTorrent, Session, SessionOptions,
    storage::StorageFactoryExt,
};
use serde::Serialize;
use source::Source;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use storage::{Limit, Scratch};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use tokio_util::sync::CancellationToken;

pub(crate) use http::routes;
const PLUGIN: &str = "magnet-player";
const METADATA_TIMEOUT: Duration = Duration::from_secs(90);
const IDLE_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_JOBS: usize = 8;
const READERS: u32 = 4;
const ACCOUNT_JOBS: usize = 2;

#[derive(Default, Clone)]
pub(crate) struct MagnetPlayer {
    registry: Arc<AsyncMutex<Registry>>,
    preference_edits: Arc<AsyncMutex<()>>,
    cache: Scratch,
}
#[derive(Default)]
struct Registry {
    jobs: HashMap<String, Arc<Job>>,
    closed: bool,
}

struct Job {
    id: String,
    owner: String,
    creator_session: String,
    stop: CancellationToken,
    done: CancellationToken,
    phase: Mutex<Phase>,
    touched: Mutex<Instant>,
    readers: Arc<Semaphore>,
}
enum Phase {
    Resolving,
    Ready {
        handle: Arc<ManagedTorrent>,
        files: Vec<Video>,
    },
    Failed(&'static str),
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Video {
    index: usize,
    name: String,
    size: u64,
    mime: &'static str,
    stream_url: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    id: String,
    status: &'static str,
    name: String,
    files: Vec<Video>,
    error: Option<&'static str>,
    peers: Option<u32>,
    downloaded_bytes: u64,
    total_bytes: u64,
}

impl Job {
    // A deleted and re-created username must never inherit an earlier swarm. Lune
    // revokes the original login on logout, ban, deletion and backup restore.
    async fn creator_is_current(&self, app: &AppState) -> Result<bool, Error> {
        match crate::account::session_user(app, &self.creator_session).await {
            Ok(user) => Ok(user.username == self.owner),
            Err(Error(StatusCode::UNAUTHORIZED, _)) => Ok(false),
            Err(err) => Err(err),
        }
    }
    async fn until_revoked(&self, app: &AppState) {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            if !self.creator_is_current(app).await.unwrap_or(false)
                || !crate::plugins::enabled(app, &self.owner, PLUGIN)
                    .await
                    .unwrap_or(false)
            {
                return;
            }
        }
    }
    fn touch(&self) {
        *self.touched.lock().expect("job clock") = Instant::now();
    }
    fn snapshot(&self) -> Snapshot {
        let mut view = Snapshot {
            id: self.id.clone(),
            status: "resolving",
            name: String::new(),
            files: Vec::new(),
            error: None,
            peers: None,
            downloaded_bytes: 0,
            total_bytes: 0,
        };
        match &*self.phase.lock().expect("job state") {
            Phase::Resolving => {}
            Phase::Failed(message) => {
                view.status = "error";
                view.error = Some(message);
            }
            Phase::Ready { handle, files } => {
                let stats = handle.stats();
                if stats.error.is_some() {
                    view.status = "error";
                    view.error = Some("Torrent transfer failed");
                } else {
                    view.status = "ready";
                }
                view.files = files.clone();
                view.name = handle.name().unwrap_or_default();
                view.downloaded_bytes = stats.file_progress.iter().sum();
                view.total_bytes = handle
                    .with_metadata(|m| m.info.lengths().total_length())
                    .unwrap_or_default();
                view.peers = stats.live.map(|s| s.snapshot.peer_stats.live);
            }
        }
        view
    }
    async fn until_stopped_or_idle(&self) {
        loop {
            let deadline = *self.touched.lock().expect("job clock") + IDLE_TTL;
            tokio::select! {
                _ = self.stop.cancelled() => return,
                _ = tokio::time::sleep_until(deadline.into()) => {
                    if self.touched.lock().expect("job clock").elapsed() >= IDLE_TTL { self.stop.cancel(); return; }
                }
            }
        }
    }
}

fn video_type(file: &librqbit::file_info::FileInfo) -> Option<&'static str> {
    if file.len == 0 || file.attrs.padding || file.attrs.symlink {
        return None;
    }
    mime_guess::from_path(&file.relative_filename)
        .first_raw()
        .filter(|mime| mime.starts_with("video/"))
}

impl Registry {
    fn admit(&mut self, owner: String, creator_session: String) -> Result<Arc<Job>, Error> {
        if self.closed {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Magnet player stopped".into(),
            ));
        }
        if self.jobs.len() >= MAX_JOBS
            || self.jobs.values().filter(|j| j.owner == owner).count() >= ACCOUNT_JOBS
        {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Magnet job limit reached".into(),
            ));
        }
        let job = Arc::new(Job {
            id: format!("{:032x}", rand::random::<u128>()),
            owner,
            creator_session,
            stop: CancellationToken::new(),
            done: CancellationToken::new(),
            phase: Mutex::new(Phase::Resolving),
            touched: Mutex::new(Instant::now()),
            readers: Arc::new(Semaphore::new(READERS as usize)),
        });
        self.jobs.insert(job.id.clone(), job.clone());
        Ok(job)
    }
    fn owned(&self, id: &str, username: &str) -> Result<Arc<Job>, Error> {
        self.jobs
            .get(id)
            .filter(|j| j.owner == username && !j.stop.is_cancelled())
            .cloned()
            .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Magnet job not found".into()))
    }
}

fn configured_peer() -> Result<Option<SocketAddr>, Error> {
    Ok(match std::env::var("LUNE_MAGNET_ONLY_PEER") {
        Ok(v) => Some(
            v.parse::<SocketAddr>()
                .map_err(|_| Error::internal("Invalid LUNE_MAGNET_ONLY_PEER address"))?,
        ),
        Err(std::env::VarError::NotPresent) => None,
        Err(e) => return Err(Error::internal(e)),
    })
}

impl MagnetPlayer {
    async fn start(
        &self,
        app: &AppState,
        username: String,
        creator_session: String,
        source: Source,
        only_peer: Option<SocketAddr>,
    ) -> Result<Arc<Job>, Error> {
        let mut registry = self.registry.lock().await;
        // Serialize admission with stop_account; an earlier preference check alone races disable.
        if !crate::plugins::enabled(app, &username, PLUGIN).await? {
            return Err(Error::forbidden());
        }
        if crate::account::session_user(app, &creator_session)
            .await?
            .username
            != username
        {
            return Err(Error::unauthorized());
        }
        let job = registry.admit(username, creator_session)?;
        let work = run(
            Arc::downgrade(&self.registry),
            job.clone(),
            self.cache.clone(),
            source,
            only_peer,
        );
        let app = app.clone();
        let current = job.clone();
        tokio::spawn(async move {
            tokio::pin!(work);
            tokio::select! {
                _ = &mut work => {},
                _ = current.until_revoked(&app) => { current.stop.cancel(); work.await; }
            }
        });
        Ok(job)
    }
    /// Finish the committed disable and drain its workers before a concurrent re-enable.
    /// The write and its hook keep running together if the settings request disconnects.
    pub(crate) async fn change_preference(
        &self,
        username: String,
        enabled: bool,
        persist: impl Future<Output = Result<(), Error>> + Send + 'static,
    ) -> Result<(), Error> {
        let player = self.clone();
        tokio::spawn(async move {
            let _guard = player.preference_edits.lock().await;
            persist.await?;
            if !enabled {
                player.stop_account(&username).await;
            }
            Ok(())
        })
        .await
        .map_err(Error::internal)?
    }
    /// After a committed account deletion/ban or restore, purge invalid generations.
    /// A concurrent recreation may already have admitted a job with a fresh login.
    pub(crate) async fn purge_revoked(
        &self,
        app: &AppState,
        username: Option<&str>,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .registry
            .lock()
            .await
            .jobs
            .values()
            .filter(|j| username.is_none_or(|name| name == j.owner))
            .cloned()
            .collect();
        let mut stopped = Vec::new();
        for job in jobs {
            if !job.creator_is_current(app).await? {
                job.stop.cancel();
                stopped.push(job);
            }
        }
        for job in stopped {
            job.done.cancelled().await;
        }
        Ok(())
    }
    pub(crate) async fn stop_account(&self, username: &str) {
        self.stop(Some(username)).await;
    }
    pub(crate) async fn shutdown(&self) {
        self.stop(None).await;
    }
    async fn stop(&self, account: Option<&str>) {
        let waiting: Vec<_> = {
            let mut registry = self.registry.lock().await;
            if account.is_none() {
                registry.closed = true;
            }
            registry
                .jobs
                .values()
                .filter(|j| account.is_none_or(|name| j.owner == name))
                .map(|j| {
                    j.stop.cancel();
                    j.done.clone()
                })
                .collect()
        };
        for done in waiting {
            done.cancelled().await;
        }
    }
}

async fn run(
    registry: Weak<AsyncMutex<Registry>>,
    job: Arc<Job>,
    cache: Scratch,
    source: Source,
    only_peer: Option<SocketAddr>,
) {
    let _done = job.done.clone().drop_guard();
    let network = job.stop.child_token();
    let _network_guard = network.clone().drop_guard();
    let opts = SessionOptions {
        dht: only_peer.is_none().then(|| DhtSessionConfig {
            persistence: None,
            ..Default::default()
        }),
        disable_trackers: only_peer.is_some(),
        disable_local_service_discovery: true,
        cancellation_token: Some(network.clone()),
        default_storage_factory: Some(cache.boxed()),
        peer_limit: Some(32),
        runtime_worker_threads: Some(24),
        ..Default::default()
    };
    let mut session = None;
    let prepare = async {
        // All payload storage goes through Scratch, including files spanning piece boundaries.
        let engine = Session::new_with_opts(std::env::temp_dir(), opts).await?;
        session = Some(engine.clone());
        let (url, peers) = source.resolve(only_peer).await;
        let handle = engine
            .add_torrent(
                AddTorrent::from_url(url),
                Some(AddTorrentOptions {
                    initial_peers: Some(peers),
                    only_files: Some(Vec::new()),
                    ..Default::default()
                }),
            )
            .await?
            .into_handle()
            .context("missing torrent handle")?;
        handle.wait_until_initialized().await?;
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("expectedUser", &job.owner)
            .finish();
        let files = handle.with_metadata(|meta| {
            meta.file_infos
                .iter()
                .enumerate()
                .filter_map(|(index, f)| {
                    Some(Video {
                        index,
                        name: f.relative_filename.to_string_lossy().into_owned(),
                        size: f.len,
                        mime: video_type(f)?,
                        stream_url: format!(
                            "/api/magnet/jobs/{}/files/{index}/stream?{query}",
                            job.id
                        ),
                    })
                })
                .collect()
        })?;
        Ok::<_, anyhow::Error>(Phase::Ready { handle, files })
    };
    // Peer metadata is parsed inside the engine. Retire the job and release its
    // network token even if an invalid metadata structure unwinds its parser.
    let prepare = std::panic::AssertUnwindSafe(prepare)
        .catch_unwind()
        .map(|r| r.unwrap_or_else(|_| Err(anyhow::anyhow!("invalid torrent metadata"))));
    let phase = tokio::select! { biased;
        _ = job.stop.cancelled() => None,
        result = tokio::time::timeout(METADATA_TIMEOUT, prepare) => Some(match result {
            Ok(Ok(ready)) => ready,
            Ok(Err(err)) => Phase::Failed(err.downcast_ref::<Limit>().map_or("Could not open torrent metadata", |l| l.0)),
            Err(_) => Phase::Failed("Timed out waiting for torrent metadata"),
        })
    };
    let failed = matches!(phase, Some(Phase::Failed(_)));
    if let Some(phase) = phase {
        *job.phase.lock().expect("job state") = phase;
    }
    if !failed {
        job.until_stopped_or_idle().await;
    }
    network.cancel();
    if let Some(engine) = session {
        engine.stop().await;
    }
    if failed {
        job.until_stopped_or_idle().await;
    }
    // Stop wakes producers even when the HTTP consumer is idle. Wait for all read
    // handles to close before acknowledging teardown or making the slot reusable.
    let _readers = job
        .readers
        .acquire_many(READERS)
        .await
        .expect("reader semaphore");
    job.readers.close();
    *job.phase.lock().expect("job state") = Phase::Failed("Stopped");
    if let Some(registry) = registry.upgrade() {
        let mut registry = registry.lock().await;
        // A concurrent purge that observes absence must also observe completed teardown.
        job.done.cancel();
        registry.jobs.remove(&job.id);
    }
}
