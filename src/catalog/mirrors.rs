//! Whole-segment verification for operator-pinned VOD replicas. No client-supplied destinations.
use super::{Failure, Result, Source, UPSTREAM, relay};
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use moka::future::Cache;
use relay::Relay;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::OwnedSemaphorePermit;
use url::Url;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MIN_STRIPE: usize = 128 * 1024;
const MAX_LANES: usize = 8;
const HEDGE: Duration = Duration::from_millis(250);
const DEADLINE: Duration = Duration::from_secs(8);
const TIMED_OUT: Failure = Failure(
    StatusCode::GATEWAY_TIMEOUT,
    "Verified segment deadline exceeded",
);
const FILL_BUDGET: usize = 32 * 1024 * 1024;
pub(super) const READER_SLOTS: usize = 16;
const BUSY: Failure = Failure(
    StatusCode::SERVICE_UNAVAILABLE,
    "Verified segment capacity exhausted",
);

#[derive(Clone, Copy)]
pub(super) enum FillProfile {
    Low,
    Balanced,
    High,
}

impl FillProfile {
    pub(super) fn load(site: &Value) -> Self {
        match site["VerifiedHlsConcurrency"].as_str() {
            Some("low") => Self::Low,
            Some("high") => Self::High,
            _ => Self::Balanced,
        }
    }

    fn ceiling(self) -> usize {
        match self {
            Self::Low => 2,
            Self::Balanced => 4,
            Self::High => 8,
        }
    }
}

#[derive(Hash, PartialEq, Eq, Clone)]
pub(super) struct SegmentKey {
    source: String,
    revision: String,
    playlist: String,
    target: Url,
    digest: [u8; 32],
    length: usize,
}

pub(super) type SegmentCache = Cache<SegmentKey, Bytes>;

pub(super) fn segment_cache() -> SegmentCache {
    Cache::builder()
        .max_capacity(32 * 1024 * 1024)
        .weigher(|_: &SegmentKey, bytes: &Bytes| bytes.len() as u32)
        .time_to_live(Duration::from_secs(120))
        .build()
}

#[derive(Default)]
pub(super) struct FillCapacity(Mutex<(usize, usize)>);

struct FillPermit<'a> {
    capacity: &'a FillCapacity,
    reserved: usize,
}

impl FillCapacity {
    fn acquire(&self, profile: FillProfile, length: usize) -> Result<FillPermit<'_>> {
        // A fill can hold both the assembled segment and one segment's worth of lane buffers.
        let reserved = 2 * length;
        let mut active = self.0.lock().expect("fill capacity lock");
        if active.0 >= profile.ceiling() || active.1 + reserved > FILL_BUDGET {
            return Err(BUSY);
        }
        active.0 += 1;
        active.1 += reserved;
        Ok(FillPermit {
            capacity: self,
            reserved,
        })
    }
}

impl Drop for FillPermit<'_> {
    fn drop(&mut self) {
        let mut active = self.capacity.0.lock().expect("fill capacity lock");
        active.0 -= 1;
        active.1 -= self.reserved;
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Scope {
    Playlist(String),
    Segment { playlist: String, sha256: String },
}

pub(super) struct Policy {
    playlists: HashSet<String>,
    segments: HashMap<String, Segment>,
    has_replica: bool,
}
struct Segment {
    mirrors: Vec<Url>,
    bytes: usize,
    digest: [u8; 32],
    hex: String,
}

fn endpoint(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (raw.len() <= 2048
        && url.has_host()
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

impl Policy {
    pub(super) fn load(config: &Value) -> Option<Arc<Self>> {
        if config["enabled"] != true {
            return None;
        }
        let lists = config["playlists"].as_array()?;
        let rows = config["segments"].as_object()?;
        if lists.is_empty() || lists.len() > 64 || rows.is_empty() || rows.len() > 4096 {
            return None;
        }
        let mut playlists = HashSet::new();
        for item in lists {
            let url = endpoint(item.as_str()?)?;
            if !url.path().ends_with(".m3u8") {
                return None;
            }
            playlists.insert(url.to_string());
        }
        let mut segments = HashMap::new();
        for (canonical, row) in rows {
            let primary = endpoint(canonical)?;
            let mirrors = match row.get("mirrors") {
                Some(values) => {
                    let values = values.as_array()?;
                    if values.len() >= MAX_LANES {
                        return None;
                    }
                    values
                        .iter()
                        .map(|v| endpoint(v.as_str()?))
                        .collect::<Option<Vec<_>>>()?
                }
                None => vec![endpoint(row["mirror"].as_str()?)?],
            };
            let mut unique = HashSet::from([&primary]);
            if mirrors.iter().any(|url| !unique.insert(url)) {
                return None;
            }
            let bytes = usize::try_from(row["bytes"].as_u64()?).ok()?;
            let hex = row["sha256"].as_str()?;
            if !(1..=MAX_BYTES).contains(&bytes)
                || hex.len() != 64
                || !hex.bytes().all(|v| v.is_ascii_hexdigit())
                || !(primary.path().ends_with(".ts") || primary.path().ends_with(".m4s"))
            {
                return None;
            }
            let mut digest = [0; 32];
            for (index, byte) in digest.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
            }
            segments.insert(
                primary.to_string(),
                Segment {
                    mirrors,
                    bytes,
                    digest,
                    hex: hex.to_ascii_lowercase(),
                },
            );
        }
        let has_replica = segments.values().any(|segment| !segment.mirrors.is_empty());
        Some(Arc::new(Self {
            playlists,
            segments,
            has_replica,
        }))
    }
    pub(super) fn configured(&self, address: &str) -> bool {
        self.playlists.contains(address)
    }
    pub(super) fn offers_mirror(&self, address: &str) -> bool {
        self.has_replica && self.configured(address)
    }
    pub(super) fn accepts_media(raw: &str) -> bool {
        raw.lines().any(|line| line.trim() == "#EXT-X-ENDLIST")
            && !raw.lines().any(|line| {
                let line = line.trim();
                [
                    "#EXT-X-STREAM-INF",
                    "#EXT-X-I-FRAME",
                    "#EXT-X-BYTERANGE",
                    "#EXT-X-KEY",
                    "#EXT-X-PART",
                    "#EXT-X-PRELOAD-HINT",
                    "#EXT-X-SKIP",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            })
    }
    pub(super) fn scope(&self, playlist: &str, url: &Url) -> Option<Scope> {
        let segment = self.segments.get(url.as_str())?;
        Some(Scope::Segment {
            playlist: playlist.to_string(),
            sha256: segment.hex.clone(),
        })
    }
    fn segment(&self, playlist: &str, target: &Url, digest: &str) -> Option<&Segment> {
        self.segments
            .get(target.as_str())
            .filter(|_| self.configured(playlist))
            .filter(|plan| plan.hex == digest)
    }
    pub(super) fn segment_length(
        &self,
        playlist: &str,
        target: &Url,
        digest: &str,
    ) -> Option<usize> {
        self.segment(playlist, target, digest)
            .map(|plan| plan.bytes)
    }
}

struct VerifiedBody {
    bytes: Bytes,
    _slot: OwnedSemaphorePermit,
}
impl AsRef<[u8]> for VerifiedBody {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Copy)]
struct Lane<'a> {
    allowed: &'a Url,
    address: &'a Url,
    ua: &'a str,
}

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}

async fn read(relay: &Relay, lane: Lane<'_>, total: usize, span: Option<Span>) -> Result<Vec<u8>> {
    let range = span.map(|s| format!("bytes={}-{}", s.start, s.end - 1));
    let mut response = relay
        .segment_response(lane.allowed, lane.address, lane.ua, range)
        .await?;
    if response
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(UPSTREAM);
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim();
    if ["text/html", "application/xhtml+xml", "application/json"]
        .iter()
        .any(|value| content_type.eq_ignore_ascii_case(value))
    {
        return Err(UPSTREAM);
    }
    let size = match span {
        Some(span) => {
            let expected = format!("bytes {}-{}/{total}", span.start, span.end - 1);
            let mut ranges = response.headers().get_all(header::CONTENT_RANGE).iter();
            if response.status() != StatusCode::PARTIAL_CONTENT
                || ranges.next().map(|v| v.as_bytes()) != Some(expected.as_bytes())
                || ranges.next().is_some()
            {
                return Err(UPSTREAM);
            }
            span.end - span.start
        }
        None => {
            if response.status() != StatusCode::OK
                || response.headers().contains_key(header::CONTENT_RANGE)
            {
                return Err(UPSTREAM);
            }
            total
        }
    };
    if response
        .content_length()
        .is_some_and(|len| len != size as u64)
    {
        return Err(UPSTREAM);
    }
    let mut bytes = Vec::with_capacity(size);
    while let Some(chunk) = response.chunk().await.map_err(super::http_failure)? {
        if chunk.len() > size - bytes.len() {
            return Err(UPSTREAM);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != size {
        return Err(UPSTREAM);
    }
    Ok(bytes)
}
impl Segment {
    fn verify(&self, bytes: Vec<u8>) -> Result<Vec<u8>> {
        if Sha256::digest(&bytes)[..] == self.digest {
            Ok(bytes)
        } else {
            Err(UPSTREAM)
        }
    }
    async fn complete(&self, relay: &Relay, lane: Lane<'_>) -> Result<Vec<u8>> {
        self.verify(read(relay, lane, self.bytes, None).await?)
    }
    async fn striped(&self, relay: &Relay, lanes: &[Lane<'_>]) -> Result<Vec<u8>> {
        let count = lanes.len();
        let span = |i: usize| Span {
            start: i * self.bytes / count,
            end: (i + 1) * self.bytes / count,
        };
        let mut pending = FuturesUnordered::new();
        for (i, lane) in lanes.iter().copied().enumerate() {
            pending.push(async move { (i, read(relay, lane, self.bytes, Some(span(i))).await) });
        }
        // The handler alone assembles the stripes. No task survives its request.
        let mut result = vec![0; self.bytes];
        let mut seen = vec![false; count];
        let mut fastest = None;
        let mut failed = None;
        while pending.len() > 1 {
            let (i, attempt) = pending.next().await.ok_or(UPSTREAM)?;
            seen[i] = true;
            match attempt {
                Ok(bytes) => {
                    fastest.get_or_insert(i);
                    let slice = span(i);
                    result[slice.start..slice.end].copy_from_slice(&bytes);
                }
                Err(_) if failed.is_none() => failed = Some(i),
                Err(error) => return Err(error),
            }
        }
        let last = seen.iter().position(|&done| !done).ok_or(UPSTREAM)?;
        let slice = span(last);
        let original = async { pending.next().await.ok_or(UPSTREAM)?.1 };
        if let Some(i) = failed {
            let bytes = original.await?;
            result[slice.start..slice.end].copy_from_slice(&bytes);
            let missing = span(i);
            let healthy = lanes[fastest.unwrap_or(last)];
            let bytes = read(relay, healthy, self.bytes, Some(missing)).await?;
            result[missing.start..missing.end].copy_from_slice(&bytes);
        } else {
            let backup = read(
                relay,
                lanes[fastest.ok_or(UPSTREAM)?],
                self.bytes,
                Some(slice),
            );
            let bytes = hedge(original, backup).await?;
            result[slice.start..slice.end].copy_from_slice(&bytes);
        }
        self.verify(result)
    }
    async fn transfer(&self, relay: &Relay, primary: Lane<'_>, save_data: bool) -> Result<Vec<u8>> {
        if save_data || self.mirrors.is_empty() {
            return self.complete(relay, primary).await;
        }
        let count = (self.bytes / MIN_STRIPE).min(1 + self.mirrors.len());
        let backup = |url| Lane {
            allowed: url,
            address: url,
            ua: "",
        };
        if count < 2 {
            let alternate = &self.mirrors[usize::from(self.digest[0]) % self.mirrors.len()];
            return hedge(
                self.complete(relay, primary),
                self.complete(relay, backup(alternate)),
            )
            .await;
        }
        let lanes: Vec<_> = std::iter::once(primary)
            .chain(self.mirrors.iter().take(count - 1).map(backup))
            .collect();
        match self.striped(relay, &lanes).await {
            Ok(bytes) => Ok(bytes),
            Err(_) => self.complete(relay, primary).await,
        }
    }
}

async fn hedge<T>(
    primary: impl Future<Output = Result<T>>,
    backup: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::pin!(primary, backup);
    tokio::select! { biased;
        result = &mut primary => return match result { Ok(bytes) => Ok(bytes), Err(_) => backup.await },
        () = tokio::time::sleep(HEDGE) => {}
    }
    tokio::select! { biased;
        result = &mut primary => match result { Ok(bytes) => Ok(bytes), Err(_) => backup.await },
        result = &mut backup => match result { Ok(bytes) => Ok(bytes), Err(_) => primary.await },
    }
}

fn conservative(headers: &HeaderMap) -> bool {
    headers
        .get("save-data")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"on"))
        || headers
            .get("ect")
            .is_some_and(|v| matches!(v.as_bytes(), b"slow-2g" | b"2g"))
}

pub(super) async fn serve(
    relay: &Relay,
    source: &Source,
    scope: (&str, &str),
    configured: &Url,
    target: &Url,
    headers: &HeaderMap,
    fill_profile: FillProfile,
) -> Result<Response> {
    let (playlist, sha256) = scope;
    let plan = source
        .mirrors
        .as_deref()
        .and_then(|policy| policy.segment(playlist, target, sha256))
        .ok_or(Failure(
            StatusCode::GONE,
            "Verified segment configuration changed",
        ))?;
    let reader = relay
        .segment_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| BUSY)?;
    let primary = Lane {
        allowed: configured,
        address: target,
        ua: &source.ua,
    };
    let key = SegmentKey {
        source: source.key.clone(),
        revision: relay::fingerprint(source),
        playlist: playlist.to_owned(),
        target: target.clone(),
        digest: plan.digest,
        length: plan.bytes,
    };
    let fetch = async {
        // Only the initializer uses a fill slot. Hits and coalesced waiters can still progress.
        let _slot = relay.segment_fills.acquire(fill_profile, plan.bytes)?;
        plan.transfer(relay, primary, conservative(headers))
            .await
            .map(Bytes::from)
    };
    // This also bounds the wait if the first reader disconnects and another takes over.
    let bytes = tokio::time::timeout(DEADLINE, relay.verified_segments.try_get_with(key, fetch))
        .await
        .map_err(|_| TIMED_OUT)?
        .map_err(|error| *error)?;
    let mime = if target.path().ends_with(".ts") {
        "video/mp2t"
    } else {
        "video/iso.segment"
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .body(Body::from(Bytes::from_owner(VerifiedBody {
            bytes,
            _slot: reader,
        })))
        .map_err(|_| UPSTREAM)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::to_bytes, routing::get};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn policy_limits_distinct_endpoints_and_accepts_only_complete_vod_media() {
        let root = "https://cdn.example/a.m3u8";
        let part = "https://cdn.example/a.ts";
        let row =
            json!({"bytes":1024,"sha256":"ab".repeat(32),"mirrors":["https://b.example/a.ts"]});
        let mut config = json!({"enabled":true,"playlists":[root],"segments":{part:row}});
        assert!(Policy::load(&config).unwrap().configured(root));
        let media = "#EXTM3U\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST";
        assert!(Policy::accepts_media(media));
        assert!(!Policy::accepts_media("#EXTM3U\n#EXTINF:1,\na.ts"));
        for tag in [
            "#EXT-X-BYTERANGE:5@2",
            "#EXT-X-KEY:METHOD=AES-128",
            "#EXT-X-STREAM-INF:BANDWIDTH=1000",
            "#EXT-X-PART:URI=\"part.ts\"",
        ] {
            assert!(!Policy::accepts_media(&format!("{media}\n{tag}")));
        }
        for invalid in [
            json!([part]),
            json!(["https://b.example/a.ts", "https://b.example/a.ts"]),
            json!(["file:///tmp/segment.ts"]),
            json!(
                (0..8)
                    .map(|i| format!("https://{i}.example/a.ts"))
                    .collect::<Vec<_>>()
            ),
        ] {
            config["segments"][part]["mirrors"] = invalid;
            assert!(Policy::load(&config).is_none());
        }
    }

    #[tokio::test]
    async fn response_bytes_hold_only_the_reader_permit_until_dropped() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let router = Router::new().route(
            "/s.ts",
            get(move || {
                count.fetch_add(1, Ordering::SeqCst);
                async { "verified payload" }
            }),
        );
        let upstream = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let root = format!("{base}/film.m3u8");
        let target = Url::parse(&format!("{base}/s.ts")).unwrap();
        let hex = format!("{:x}", Sha256::digest(b"verified payload"));
        let config = json!({"enabled":true,"playlists":[root],"segments":{target.as_str():{"bytes":16,"sha256":hex,"mirrors":[]}}});
        let source = Source {
            mirrors: Policy::load(&config),
            ..Source::default()
        };
        let relay = Relay::default();
        let headers = HeaderMap::new();
        let get = || {
            serve(
                &relay,
                &source,
                (&root, &hex),
                &target,
                &target,
                &headers,
                FillProfile::Balanced,
            )
        };
        let mut held = Vec::new();
        for _ in 0..READER_SLOTS {
            held.push(
                to_bytes(get().await.unwrap().into_body(), 1024)
                    .await
                    .unwrap(),
            );
        }
        assert_eq!(get().await.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(*relay.segment_fills.0.lock().unwrap(), (0, 0));
        let retained = held[0].clone();
        drop(held);
        assert_eq!(relay.segment_readers.available_permits(), READER_SLOTS - 1);
        drop(retained);
        assert_eq!(relay.segment_readers.available_permits(), READER_SLOTS);
        assert_eq!(
            to_bytes(get().await.unwrap().into_body(), 1024)
                .await
                .unwrap()
                .as_ref(),
            b"verified payload"
        );
        upstream.abort();
    }

    #[test]
    fn fill_limit_counts_cold_transfers_and_bounds_working_bytes() {
        let capacity = FillCapacity::default();
        let small = (0..8)
            .map(|_| capacity.acquire(FillProfile::High, MAX_BYTES / 4).unwrap())
            .collect::<Vec<_>>();
        assert!(capacity.acquire(FillProfile::High, 1).is_err());
        assert!(capacity.acquire(FillProfile::Low, 1).is_err());
        drop(small);
        let large = (0..4)
            .map(|_| capacity.acquire(FillProfile::High, MAX_BYTES).unwrap())
            .collect::<Vec<_>>();
        assert!(capacity.acquire(FillProfile::High, 1).is_err());
        drop(large);
        let _small = capacity.acquire(FillProfile::Low, MAX_BYTES).unwrap();
        let _second = capacity.acquire(FillProfile::Low, MAX_BYTES).unwrap();
        assert!(capacity.acquire(FillProfile::Low, 1).is_err());
    }
}
