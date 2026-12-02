use super::*;
use axum::extract::Query;
use futures_util::future::join_all;
use moka::future::Cache;
use std::net::{IpAddr, SocketAddr};
use tokio::{net::UdpSocket, time::timeout};

const BUDGET: Duration = Duration::from_secs(3);
const PROTOCOL_ID: u64 = 0x0000_0417_2710_1980;

#[derive(Clone)]
pub(super) struct TrackerHealth {
    trackers: Arc<[Url]>,
    visits: Arc<Semaphore>,
    cache: Cache<String, Health>,
}

impl Default for TrackerHealth {
    fn default() -> Self {
        let configured = env::var("LUNE_MAGNET_SCRAPE_TRACKERS").unwrap_or_else(|_| {
            "udp://tracker.opentrackr.org:1337/announce,udp://open.stealth.si:80/announce".into()
        });
        let trackers: Vec<_> = configured
            .split(',')
            .filter_map(|row| Url::parse(row.trim()).ok())
            .filter(|url| {
                url.scheme() == "udp"
                    && url.host().is_some()
                    && url.port().is_some_and(|p| p != 0)
                    && !url.authority().contains('@')
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .take(4)
            .collect();
        Self {
            trackers: trackers.into(),
            visits: Arc::new(Semaphore::new(4)),
            cache: Cache::builder()
                .max_capacity(512)
                .time_to_live(Duration::from_secs(90))
                .build(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Health {
    trackers_tried: usize,
    trackers_reporting: usize,
    seeds: Option<u32>,
    peers: Option<u32>,
}

async fn endpoint(tracker: &Url) -> Option<SocketAddr> {
    let host = tracker.host_str()?.trim_matches(['[', ']']);
    let port = tracker.port()?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        // Operator-configured numeric loopback is also useful for local tracker fixtures.
        return (ip.is_loopback() || crate::magnet::public_torrent_peer(ip))
            .then(|| SocketAddr::new(ip, port));
    }
    tokio::net::lookup_host((host, port))
        .await
        .ok()?
        .find(|addr| crate::magnet::public_torrent_peer(addr.ip()))
}

fn field(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

async fn scrape(tracker: &Url, hash: [u8; 20]) -> Option<(u32, u32)> {
    let addr = endpoint(tracker).await?;
    let socket = UdpSocket::bind(if addr.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .await
    .ok()?;
    socket.connect(addr).await.ok()?;
    let mut reply = [0; 1024];
    let transaction: u32 = rand::random();
    let mut connect = [0; 16];
    connect[..8].copy_from_slice(&PROTOCOL_ID.to_be_bytes());
    connect[12..].copy_from_slice(&transaction.to_be_bytes());
    socket.send(&connect).await.ok()?;
    let size = socket.recv(&mut reply).await.ok()?;
    if size < 16 || field(&reply, 0) != Some(0) || field(&reply, 4) != Some(transaction) {
        return None;
    }

    let scrape_id: u32 = rand::random();
    let mut scrape = [0; 36];
    scrape[..8].copy_from_slice(&reply[8..16]);
    scrape[8..12].copy_from_slice(&2u32.to_be_bytes());
    scrape[12..16].copy_from_slice(&scrape_id.to_be_bytes());
    scrape[16..].copy_from_slice(&hash);
    socket.send(&scrape).await.ok()?;
    let size = socket.recv(&mut reply).await.ok()?;
    if size != 20 || field(&reply, 0) != Some(2) || field(&reply, 4) != Some(scrape_id) {
        return None;
    }
    Some((field(&reply, 8)?, field(&reply, 16)?))
}

fn digest(hash: &str) -> [u8; 20] {
    let mut output = [0; 20];
    for (slot, digits) in output.iter_mut().zip(hash.as_bytes().as_chunks::<2>().0) {
        *slot = u8::from_str_radix(std::str::from_utf8(digits).expect("hex characters"), 16)
            .expect("canonical info hash");
    }
    output
}

impl TrackerHealth {
    async fn check(&self, hash: String) -> Result<Health, Error> {
        let bytes = digest(&hash);
        self.cache
            .try_get_with(hash, async move {
                let _slot = self
                    .visits
                    .try_acquire()
                    .map_err(|_| "Torrent health checker is busy")?;
                let reports: Vec<_> = join_all(
                    self.trackers
                        .iter()
                        .map(|tracker| timeout(BUDGET, scrape(tracker, bytes))),
                )
                .await
                .into_iter()
                .filter_map(|result| result.ok().flatten())
                .collect();
                Ok::<_, &'static str>(Health {
                    trackers_tried: self.trackers.len(),
                    trackers_reporting: reports.len(),
                    seeds: reports.iter().map(|(seeds, _)| *seeds).max(),
                    peers: reports.iter().map(|(_, peers)| *peers).max(),
                })
            })
            .await
            .map_err(|error| Error(StatusCode::TOO_MANY_REQUESTS, (*error).into()))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Scope {
    expected_user: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    magnet: String,
}

pub(super) async fn check(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Query(scope): Query<Scope>,
    Json(body): Json<Request>,
) -> Result<Json<Health>, Error> {
    if scope.expected_user != user.username {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    let session = account::session_digest(&headers)?;
    authorize(&state, &user.username, &session).await?;
    let hash =
        magnet::hash_from_uri(&body.magnet).ok_or_else(|| Error::bad("Invalid torrent hash"))?;
    let result = state
        .plugins
        .service::<ResourceSearch>()?
        .health
        .check(hash)
        .await;
    authorize(&state, &user.username, &session).await?;
    result.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_keeps_zero_seed_reports_distinct_from_no_reply() {
        let tracker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("udp://{}/announce", tracker.local_addr().unwrap())).unwrap();
        let fixture = tokio::spawn(async move {
            let mut request = [0; 64];
            let (len, client) = tracker.recv_from(&mut request).await.unwrap();
            assert_eq!(len, 16);
            let mut handshake = [0; 16];
            handshake[4..8].copy_from_slice(&request[12..16]);
            handshake[8..].copy_from_slice(&17u64.to_be_bytes());
            tracker.send_to(&handshake, client).await.unwrap();
            let (len, client) = tracker.recv_from(&mut request).await.unwrap();
            assert_eq!(len, 36);
            let mut report = [0; 20];
            report[..4].copy_from_slice(&2u32.to_be_bytes());
            report[4..8].copy_from_slice(&request[12..16]);
            report[16..20].copy_from_slice(&3u32.to_be_bytes());
            tracker.send_to(&report, client).await.unwrap();
        });
        assert_eq!(
            timeout(BUDGET, scrape(&url, [1; 20])).await.unwrap(),
            Some((0, 3))
        );
        fixture.await.unwrap();
        let health = TrackerHealth {
            trackers: Arc::new([]),
            ..Default::default()
        };
        let state = health.check("01".repeat(20)).await.unwrap();
        assert_eq!(
            (state.trackers_reporting, state.seeds, state.peers),
            (0, None, None)
        );
    }
}
