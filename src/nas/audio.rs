//! Audio selection for browsers that only expose the first embedded track.
use super::{BrowseMedia, Result, access, index, transport};
use crate::{AppState, Error, account::User};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::StreamExt;
use moka::future::Cache;
use serde::{Deserialize, Serialize};
use std::{
    process::Stdio,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt, net::TcpListener, process::Command, sync::Semaphore, task::JoinHandle,
};
use tokio_util::io::ReaderStream;

const PROBE_TIMEOUT: Duration = Duration::from_secs(18);
const PROBE_BYTES: u64 = 256 * 1024;
static PROBES: Semaphore = Semaphore::const_new(4);
static STREAMS: Semaphore = Semaphore::const_new(8);
type Version = (String, i64, String);
static TRACKS: LazyLock<Cache<Version, Arc<Vec<Track>>>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(4096)
        .time_to_live(Duration::from_secs(6 * 3600))
        .build()
});

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/nas/items/{id}/audio-tracks", get(tracks))
        .route("/api/nas/items/{id}/audio", get(audio))
}

// FFmpeg can seek through the same Range transport used by the web player. It sees only a
// disposable loopback URL, so NAS and LUNE credentials never appear in its arguments.
struct Input {
    url: String,
    server: JoinHandle<()>,
}

impl Drop for Input {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Input {
    async fn open(source: index::Source, path: String) -> Result<Self> {
        let media = std::sync::Arc::new(transport::TranscodeInput::open(source, path).await?);
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(Error::internal)?;
        let port = listener.local_addr().map_err(Error::internal)?.port();
        let path = format!("/{:032x}", rand::random::<u128>());
        let routes = Router::new().route(
            &path,
            get(move |method: Method, headers: HeaderMap| {
                let media = media.clone();
                async move { media.stream(method, &headers).await }
            }),
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, routes).await;
        });
        Ok(Self {
            url: format!("http://127.0.0.1:{port}{path}"),
            server,
        })
    }

    fn command(&self, executable: &str) -> Command {
        let mut command = Command::new(executable);
        command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .env_remove("http_proxy")
            .env_remove("HTTP_PROXY")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "http,tcp",
                "-format_whitelist",
                "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,flv,asf,ogg,rm",
                "-rw_timeout",
                "15000000",
                "-probesize",
                "2000000",
                "-analyzeduration",
                "4000000",
            ]);
        command
    }
}

fn busy() -> Error {
    Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "NAS audio workers are busy".into(),
    )
}
fn unavailable() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Could not read NAS audio tracks".into(),
    )
}
fn command_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        Error(
            StatusCode::NOT_IMPLEMENTED,
            "Install FFmpeg and ffprobe for NAS audio selection".into(),
        )
    } else {
        unavailable()
    }
}

async fn video(
    s: &AppState,
    u: &User,
    source: &str,
    id: &str,
) -> Result<(index::Source, index::Item)> {
    access(s, u, false).await?;
    let (source, item) = index::media(&s.db, source, id).await?;
    if item.kind != "video" {
        return Err(Error::bad("Audio selection requires a video"));
    }
    Ok((source, item))
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Track>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
struct Track {
    index: u16,
    codec_name: Option<String>,
    tags: Option<Tags>,
    disposition: Option<Disposition>,
}
#[derive(Clone, Deserialize, Serialize)]
struct Tags {
    #[serde(alias = "LANGUAGE")]
    language: Option<String>,
    #[serde(alias = "TITLE")]
    title: Option<String>,
}
#[derive(Clone, Deserialize, Serialize)]
struct Disposition {
    default: u8,
}

async fn tracks(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(query): Query<BrowseMedia>,
) -> Result<impl IntoResponse> {
    let (source, item) = video(&s, &u, &query.source, &id).await?;
    let header_tracks = item.path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["mkv", "webm", "mp4", "m4v", "mov"]
            .iter()
            .any(|kind| ext.eq_ignore_ascii_case(kind))
    });
    let read = async {
        let _permit = PROBES.acquire().await.map_err(|_| busy())?;
        let input = Input::open(source, item.path).await?;
        if header_tracks
            && let Ok(result) = probe(&input, true).await
            && !result.streams.is_empty()
        {
            return Ok(Arc::new(result.streams));
        }
        Ok(Arc::new(probe(&input, false).await?.streams))
    };
    // Unversioned listings still work but cannot reliably invalidate a cached probe.
    let tracks = tokio::time::timeout(PROBE_TIMEOUT, async {
        if item.modified.is_empty() || item.size < 0 {
            read.await
        } else {
            TRACKS
                .try_get_with((id, item.size, item.modified), read)
                .await
                .map_err(|error: Arc<Error>| Error(error.0, error.1.clone()))
        }
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::GATEWAY_TIMEOUT,
            "NAS audio probe timed out".into(),
        )
    })??;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(tracks.as_ref().clone()),
    ))
}

async fn probe(input: &Input, header_only: bool) -> Result<Probe> {
    let mut command = input.command("ffprobe");
    if header_only {
        command.arg("-nofind_stream_info");
    }
    let mut child = command
        .args([
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index,codec_name:stream_tags=language,title:stream_disposition=default",
            "-of",
            "json",
            "-i",
            &input.url,
        ])
        .spawn()
        .map_err(command_error)?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(unavailable)?
        .take(PROBE_BYTES + 1)
        .read_to_end(&mut output)
        .await
        .map_err(|_| unavailable())?;
    if output.len() as u64 > PROBE_BYTES
        || !child.wait().await.map_err(|_| unavailable())?.success()
    {
        return Err(unavailable());
    }
    serde_json::from_slice(&output).map_err(|_| unavailable())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    source: String,
    track: u16,
    start: f64,
}

async fn audio(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Path(id): Path<String>,
    Query(query): Query<Selection>,
) -> Result<Response> {
    let (source, item) = video(&s, &u, &query.source, &id).await?;
    if !(0.0..=7.0 * 86400.0).contains(&query.start) || query.track > 1024 {
        return Err(Error::bad("Invalid NAS audio selection"));
    }
    let permit = STREAMS.try_acquire().map_err(|_| busy())?;
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    let timed_out = || {
        Error(
            StatusCode::GATEWAY_TIMEOUT,
            "NAS audio stream timed out".into(),
        )
    };
    let input = tokio::time::timeout_at(deadline, Input::open(source, item.path))
        .await
        .map_err(|_| timed_out())??;
    let start = format!("{:.3}", query.start);
    let track = format!("0:{}", query.track);
    let mut child = input
        .command("ffmpeg")
        .args([
            "-threads",
            "1",
            "-ss",
            &start,
            "-i",
            &input.url,
            "-map",
            &track,
            "-vn",
            "-sn",
            "-dn",
            "-ac",
            "2",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "160k",
            "-write_xing",
            "0",
            // Wait for encoded audio on stdout instead of accepting an ID3 header.
            "-id3v2_version",
            "0",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .spawn()
        .map_err(command_error)?;
    let stream = ReaderStream::new(child.stdout.take().ok_or_else(unavailable)?);
    let mut stream = Box::pin(stream);
    let first = tokio::time::timeout_at(deadline, stream.next())
        .await
        .map_err(|_| timed_out())?
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())?;
    let resources = (input, child, permit);
    let body = async_stream::stream! {
        let _resources = resources;
        yield Ok(first);
        while let Some(chunk) = stream.next().await { yield chunk; }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "audio/mpeg"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        Body::from_stream(body),
    )
        .into_response())
}
