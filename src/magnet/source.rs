use crate::Error;
use librqbit::Magnet;
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use url::Url;

pub(super) struct Source {
    hash: String,
    trackers: Vec<Url>,
    peers: Vec<SocketAddr>,
}

impl Source {
    pub(super) fn parse(input: &str) -> Result<Self, Error> {
        let bad = || Error::bad("Expected a BitTorrent v1 magnet link");
        if input.len() > 8192 || !input.starts_with("magnet:?") {
            return Err(bad());
        }
        let url = Url::parse(input).map_err(|_| bad())?;
        let mut hash = None;
        let mut trackers = Vec::new();
        let mut peers = Vec::new();
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "xt" if value.starts_with("urn:btih:") => {
                    let digest = &value[9..];
                    if hash.is_some()
                        || !matches!(digest.len(), 32 | 40)
                        || !digest.bytes().all(|c| c.is_ascii_alphanumeric())
                    {
                        return Err(bad());
                    }
                    // Parse only the digest. In particular don't expand untrusted `so` ranges.
                    hash = Magnet::parse(&format!("magnet:?xt={value}"))
                        .ok()
                        .and_then(|m| m.as_id20())
                        .map(|id| id.as_string());
                    if hash.is_none() {
                        return Err(bad());
                    }
                }
                "tr" if trackers.len() < 12 => {
                    if let Ok(tracker) = Url::parse(&value)
                        && tracker.scheme() == "udp"
                        && tracker.port().is_some_and(|p| p != 0)
                    {
                        trackers.push(tracker);
                    }
                }
                "x.pe" if peers.len() < 12 => {
                    if let Ok(peer) = value.parse::<SocketAddr>()
                        && public(peer.ip())
                        && peer.port() != 0
                    {
                        peers.push(peer);
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            hash: hash.ok_or_else(bad)?,
            trackers,
            peers,
        })
    }

    pub(super) async fn resolve(self, only_peer: Option<SocketAddr>) -> (String, Vec<SocketAddr>) {
        let mut magnet =
            Url::parse(&format!("magnet:?xt=urn:btih:{}", self.hash)).expect("hex digest");
        if let Some(peer) = only_peer {
            return (magnet.into(), vec![peer]);
        }
        // Peer-supplied tracker URLs must never become arbitrary HTTP requests from the server.
        // Resolve public UDP trackers once and give the engine the numeric endpoint.
        let results =
            futures_util::future::join_all(self.trackers.into_iter().map(|url| async move {
                let host = url.host_str()?;
                let port = url.port()?;
                let endpoint = tokio::time::timeout(
                    Duration::from_secs(3),
                    tokio::net::lookup_host((host.trim_matches(['[', ']']), port)),
                )
                .await
                .ok()?
                .ok()?
                .find(|addr| public(addr.ip()))?;
                Some(format!("udp://{endpoint}/announce"))
            }))
            .await;
        for tracker in results.into_iter().flatten() {
            magnet.query_pairs_mut().append_pair("tr", &tracker);
        }
        (magnet.into(), self.peers)
    }
}

pub(crate) fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && (1..224).contains(&a)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && matches!(b, 18 | 19))
                && !(a == 192 && (b == 0 && c == 0 || b == 88 && c == 99))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && a != 0x2002
                && !(a == 0x3fff && b < 0x1000)
        }
    }
}
