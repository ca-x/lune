use super::{Job, MagnetPlayer, PLUGIN, Phase, Snapshot, Source};
use crate::{AppState, Error, account::User, plugins};
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::Response,
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, SeekFrom},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt},
    sync::mpsc,
    time::timeout,
};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/magnet/jobs", get(list).post(create))
        .route("/api/magnet/jobs/{id}", get(status).delete(remove))
        .route("/api/magnet/jobs/{id}/files/{index}/stream", get(stream))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    expected_user: Option<String>,
}
impl Viewer {
    async fn access(&self, state: &AppState, user: &User) -> Result<Arc<MagnetPlayer>, Error> {
        if self
            .expected_user
            .as_ref()
            .is_some_and(|u| u != &user.username)
        {
            return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
        }
        if !plugins::enabled(state, &user.username, PLUGIN).await? {
            return Err(Error::forbidden());
        }
        state.plugins.service()
    }
    async fn job(
        &self,
        state: &AppState,
        user: &User,
        headers: &HeaderMap,
        id: &str,
    ) -> Result<Arc<Job>, Error> {
        let service = self.access(state, user).await?;
        let job = service.registry.lock().await.owned(id, &user.username)?;
        let requester = crate::account::session_digest(headers)?;
        if requester != job.creator_session {
            verify_requester(state, user, &requester).await?;
        }
        if !job.creator_is_current(state).await? {
            job.stop.cancel();
            return Err(Error(StatusCode::NOT_FOUND, "Magnet job not found".into()));
        }
        job.touch();
        Ok(job)
    }
}
// Middleware authenticated before the registry lookup. An old request must not
// see jobs captured after its username was deleted and registered again.
async fn verify_requester(app: &AppState, user: &User, digest: &str) -> Result<(), Error> {
    if crate::account::session_user(app, digest).await?.username != user.username {
        return Err(Error::unauthorized());
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    magnet: String,
}
async fn create(
    State(app): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> Result<(StatusCode, Json<Snapshot>), Error> {
    let service = viewer.access(&app, &user).await?;
    let source = Source::parse(input.magnet.trim())?;
    let job = service
        .start(
            &app,
            user.username,
            crate::account::session_digest(&headers)?,
            source,
            super::configured_peer()?,
        )
        .await?;
    Ok((StatusCode::ACCEPTED, Json(job.snapshot())))
}
async fn list(
    State(app): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let service = viewer.access(&app, &user).await?;
    let owned: Vec<_> = service
        .registry
        .lock()
        .await
        .jobs
        .values()
        .filter(|j| j.owner == user.username && !j.stop.is_cancelled())
        .cloned()
        .collect();
    verify_requester(&app, &user, &crate::account::session_digest(&headers)?).await?;
    let mut jobs = Vec::with_capacity(owned.len());
    for job in owned {
        if job.creator_is_current(&app).await? {
            jobs.push(job.snapshot());
        } else {
            job.stop.cancel();
        }
    }
    Ok(Json(json!({"jobs":jobs})))
}
async fn status(
    State(app): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Snapshot>, Error> {
    Ok(Json(
        viewer.job(&app, &user, &headers, &id).await?.snapshot(),
    ))
}
async fn remove(
    State(app): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    let job = viewer.job(&app, &user, &headers, &id).await?;
    job.stop.cancel();
    job.done.cancelled().await;
    Ok(StatusCode::NO_CONTENT)
}

const PIECE_WAIT: Duration = Duration::from_secs(45);
const CHUNK: usize = 64 * 1024;

/// Returns an inclusive interval. Files exposed by the API always contain at least one byte.
pub(crate) fn interval(raw: &str, size: u64) -> Option<(u64, u64)> {
    let (unit, range) = raw.split_once('=')?;
    if !unit.eq_ignore_ascii_case("bytes") || size == 0 {
        return None;
    }
    let (first, last) = range.trim().split_once('-')?;
    // A byte position may have arbitrarily many decimal digits. Saturation keeps
    // large ends/suffixes valid, while a huge start is unsatisfiable.
    fn decimal(s: &str) -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(s.bytes().fold(0u64, |v, b| {
            v.saturating_mul(10).saturating_add((b - b'0') as u64)
        }))
    }
    if first.is_empty() {
        let suffix = decimal(last)?;
        return (suffix > 0).then(|| (size.saturating_sub(suffix), size - 1));
    }
    let start = decimal(first)?;
    let end = if last.is_empty() {
        size - 1
    } else {
        decimal(last)?.min(size - 1)
    };
    (start <= end).then_some((start, end))
}

async fn stream(
    State(app): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    Path((id, index)): Path<(String, usize)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let job = viewer.job(&app, &user, &headers, &id).await?;
    media(job, index, method, &headers).await
}

pub(super) async fn media(
    job: Arc<Job>,
    index: usize,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response, Error> {
    let file = match &*job.phase.lock().expect("job state") {
        Phase::Ready { files, .. } => files
            .iter()
            .find(|f| f.index == index)
            .cloned()
            .ok_or_else(|| Error(StatusCode::NOT_FOUND, "Video file not found".into()))?,
        _ => return Err(Error(StatusCode::CONFLICT, "Torrent is not ready".into())),
    };
    let size = file.size;
    let etag = format!("\"{}-{index}\"", job.id);
    let mut response = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, &etag)
        .header(header::CACHE_CONTROL, "private, no-store, no-transform")
        // Keep the root compression middleware from changing byte offsets or lengths.
        .header(header::CONTENT_ENCODING, "identity");
    let (start, end) = if method == Method::GET
        && let Some(raw) = headers.get(header::RANGE)
        && raw
            .to_str()
            .ok()
            .and_then(|v| v.split_once('='))
            .is_none_or(|(unit, _)| unit.eq_ignore_ascii_case("bytes"))
        && headers
            .get(header::IF_RANGE)
            .is_none_or(|v| v.as_bytes() == etag.as_bytes())
    {
        let range = raw
            .to_str()
            .ok()
            .and_then(|v| interval(v, size))
            .filter(|_| headers.get_all(header::RANGE).iter().count() == 1);
        let Some((start, end)) = range else {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .header(header::CONTENT_LENGTH, 0)
                .body(Body::empty())
                .map_err(Error::internal);
        };
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        (start, end)
    } else {
        (0, size - 1)
    };
    let length = end - start + 1;
    response = response
        .header(header::CONTENT_TYPE, file.mime)
        .header(header::CONTENT_LENGTH, length);
    if method == Method::HEAD {
        return response.body(Body::empty()).map_err(Error::internal);
    }
    let permit = job
        .readers
        .clone()
        .try_acquire_owned()
        .map_err(|e| match e {
            tokio::sync::TryAcquireError::Closed => stopped(),
            tokio::sync::TryAcquireError::NoPermits => Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many video streams".into(),
            ),
        })?;
    // Count every retained payload handle, including the interval before the producer starts.
    let handle = match &*job.phase.lock().expect("job state") {
        Phase::Ready { handle, .. } if !job.stop.is_cancelled() => handle.clone(),
        _ => return Err(stopped()),
    };
    let cancel = job.stop.clone();
    let (tx, mut rx) = mpsc::channel::<io::Result<Bytes>>(1);
    // The producer also watches the receiver while waiting for a missing piece. Dropping
    // the HTTP response unregisters the rqbit reader even if no peer ever replies.
    tokio::spawn(async move {
        let _permit = permit;
        let transfer = async {
            let mut reader = handle.stream(index).await.map_err(io::Error::other)?;
            reader.seek(SeekFrom::Start(start)).await?;
            pump(&mut reader, length, &tx, &job).await
        };
        let result = tokio::select! {
            biased;
            _ = job.stop.cancelled() => return,
            _ = tx.closed() => return,
            result = transfer => result,
        };
        if let Err(err) = result {
            tokio::select! {
                _ = job.stop.cancelled() => {},
                _ = tx.send(Err(err)) => {},
            }
        }
    });
    let first = tokio::select! { biased;
        _ = cancel.cancelled() => return Err(stopped()),
        item = timeout(PIECE_WAIT, rx.recv()) => match item {
            Ok(Some(Ok(bytes))) => bytes,
            Ok(Some(Err(err))) if err.kind()!=io::ErrorKind::TimedOut => return Err(Error(StatusCode::BAD_GATEWAY,"Torrent read failed".into())),
            Ok(None) => return Err(stopped()),
            _ => return Err(Error(StatusCode::GATEWAY_TIMEOUT,"Timed out waiting for verified video data".into())),
        }
    };
    let body = async_stream::stream! {
        let interrupted = || io::Error::new(io::ErrorKind::Interrupted, "Torrent stopped");
        if cancel.is_cancelled() {
            yield Err(interrupted());
            return;
        }
        yield Ok(first);
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => Some(Err(interrupted())),
                item = rx.recv() => item,
            };
            match next {
                Some(Ok(bytes)) => yield Ok(bytes),
                Some(Err(err)) => {
                    yield Err(err);
                    break;
                }
                None => break,
            }
        }
    };
    response
        .body(Body::from_stream(body))
        .map_err(Error::internal)
}
fn stopped() -> Error {
    Error(StatusCode::GONE, "Magnet job stopped".into())
}
async fn pump(
    reader: &mut (impl AsyncRead + Unpin),
    mut remaining: u64,
    tx: &mpsc::Sender<io::Result<Bytes>>,
    job: &Job,
) -> io::Result<()> {
    while remaining > 0 {
        let mut bytes = vec![0; remaining.min(CHUNK as u64) as usize];
        let n = timeout(PIECE_WAIT, reader.read(&mut bytes)).await??;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete torrent file",
            ));
        }
        bytes.truncate(n);
        remaining -= n as u64;
        if tx.send(Ok(bytes.into())).await.is_err() {
            break;
        }
        job.touch();
    }
    Ok(())
}
