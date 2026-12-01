//! Session-bound media grants. Only the server can mint a URL for a stream or manifest child.
use super::{
    AppState, Failure, Result, Source, Sources, StatusCode, UPSTREAM, Url, http_failure, url,
};
use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use regex::Regex;
use reqwest::{
    Client,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    sync::{Arc, LazyLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Signature = Hmac<Sha256>;
const EXPIRED: Failure = Failure(StatusCode::GONE, "播放地址已过期，请重新打开影片");
const DENIED: Failure = Failure(StatusCode::FORBIDDEN, "该媒体地址不可访问");
const MAX_GRANT_URL: usize = 4096;
const MAX_MANIFEST: usize = 1024 * 1024;
const MAX_RENDERED_MANIFEST: usize = 8 * 1024 * 1024;
static URI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(\bURI=")([^"]+)(")"#).expect("HLS attribute pattern"));
#[derive(Serialize, Deserialize, Clone, Copy)]
pub(super) enum Feed {
    Vod,
    Live,
}
#[derive(Serialize, Deserialize, Clone)]
struct Grant {
    u: String,
    s: String,
    v: String,
    f: Feed,
    a: String,
    e: u64,
}
fn fingerprint(source: &Source) -> String {
    let mut digest = Sha256::new();
    for field in [&source.address, &source.detail, &source.ua] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    URL_SAFE_NO_PAD.encode(&digest.finalize()[..12])
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
struct PublicDns;
impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|addr| internet(addr.ip()))
                .collect::<Vec<_>>();
            if addresses.is_empty() {
                return Err("No public address".into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}
fn internet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || v.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..=127).contains(&b))
                || (a == 198 && matches!(b, 18 | 19))
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 88 && c == 99))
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
pub(super) struct Relay {
    key: [u8; 32],
    clients: std::sync::OnceLock<std::result::Result<(Client, Client), String>>,
}
impl Default for Relay {
    fn default() -> Self {
        Self {
            key: rand::random(),
            clients: Default::default(),
        }
    }
}
impl Relay {
    fn clients(&self) -> Result<&(Client, Client)> {
        self.clients
            .get_or_init(|| {
                let builder = || {
                    Client::builder()
                        .no_proxy()
                        .redirect(Policy::none())
                        .no_gzip()
                        .no_brotli()
                        .connect_timeout(Duration::from_secs(5))
                        .read_timeout(Duration::from_secs(20))
                        .pool_idle_timeout(Duration::from_secs(45))
                };
                Ok((
                    builder()
                        .dns_resolver(Arc::new(PublicDns))
                        .build()
                        .map_err(|e| e.to_string())?,
                    builder().build().map_err(|e| e.to_string())?,
                ))
            })
            .as_ref()
            .map_err(|_| UPSTREAM)
    }
    fn sign(&self, grant: &Grant) -> Result<String> {
        let target = url(&grant.a)?;
        if grant.a.len() > MAX_GRANT_URL
            || !target.username().is_empty()
            || target.password().is_some()
        {
            return Err(DENIED);
        }
        let payload = serde_json::to_vec(grant).map_err(|_| UPSTREAM)?;
        let mut mac = Signature::new_from_slice(&self.key).map_err(|_| UPSTREAM)?;
        mac.update(&payload);
        let suffix = target
            .path()
            .rsplit('.')
            .next()
            .filter(|s| s.len() <= 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("bin");
        Ok(format!(
            "/api/media/relay/{}.{}/stream.{suffix}",
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        ))
    }
    fn verify(&self, token: &str) -> Result<Vec<u8>> {
        if token.len() > 12 * 1024 {
            return Err(DENIED);
        }
        let (payload, tag) = token.split_once('.').ok_or(DENIED)?;
        let payload = URL_SAFE_NO_PAD.decode(payload).map_err(|_| DENIED)?;
        let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| DENIED)?;
        let mut mac = Signature::new_from_slice(&self.key).map_err(|_| UPSTREAM)?;
        mac.update(&payload);
        mac.verify_slice(&tag).map_err(|_| DENIED)?;
        Ok(payload)
    }
    fn mint(&self, cfg: &Sources, source: &Source, f: Feed, address: &str) -> String {
        self.sign(&Grant {
            u: cfg.username.clone(),
            s: source.key.clone(),
            v: fingerprint(source),
            f,
            a: address.to_owned(),
            e: now() + 12 * 60 * 60,
        })
        .unwrap_or_default()
    }
    pub(super) fn vod(&self, cfg: &Sources, site: &Source, mut video: Value) -> Value {
        video["playback_urls"] = json!(
            video["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| self.mint(cfg, site, Feed::Vod, v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
        );
        video
    }
    pub(super) fn live(&self, cfg: &Sources, site: &Source, address: &str) -> String {
        self.mint(cfg, site, Feed::Live, address)
    }
    pub(super) async fn response(
        &self,
        configured: &Url,
        ua: &str,
        mut target: Url,
        headers: &HeaderMap,
    ) -> Result<(Url, reqwest::Response)> {
        let clients = self.clients()?;

        for _ in 0..=4 {
            if target.password().is_some()
                || !target.username().is_empty()
                || !matches!(target.scheme(), "http" | "https")
            {
                return Err(DENIED);
            }
            let client = if configured.origin() == target.origin() {
                &clients.1
            } else {
                match target.host() {
                    Some(url::Host::Ipv4(v)) if !internet(v.into()) => return Err(DENIED),
                    Some(url::Host::Ipv6(v)) if !internet(v.into()) => return Err(DENIED),
                    None => return Err(DENIED),
                    _ => {}
                }
                &clients.0
            };
            let mut request = client
                .get(target.clone())
                .header(header::ACCEPT_ENCODING, "identity");
            if !ua.is_empty() {
                request = request.header(header::USER_AGENT, ua);
            }
            for key in [header::RANGE, header::IF_RANGE] {
                if let Some(value) = headers.get(&key) {
                    request = request.header(key, value);
                }
            }
            let response = request.send().await.map_err(http_failure)?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .ok_or(UPSTREAM)?;
                target = target.join(location).map_err(|_| UPSTREAM)?;
                continue;
            }
            return Ok((target, response));
        }
        Err(UPSTREAM)
    }
    fn manifest(&self, raw: &str, base: &Url, grant: &Grant) -> Result<String> {
        let raw = raw.trim_start_matches('\u{feff}');
        if !raw.starts_with("#EXTM3U") {
            return Err(UPSTREAM);
        }
        let link = |relative: &str| -> Result<String> {
            let resolved = base.join(relative).map_err(|_| UPSTREAM)?;
            self.sign(&Grant {
                a: resolved.into(),
                ..grant.clone()
            })
        };
        let mut out = String::with_capacity(raw.len());
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                let mut pos = 0;
                for capture in URI.captures_iter(line) {
                    let matched = capture.get(2).ok_or(UPSTREAM)?;
                    out.push_str(&line[pos..matched.start()]);
                    out.push_str(&link(matched.as_str())?);
                    pos = matched.end();
                }
                out.push_str(&line[pos..]);
            } else if !trimmed.is_empty() {
                out.push_str(&link(trimmed)?)
            }
            out.push('\n');
            if out.len() > MAX_RENDERED_MANIFEST {
                return Err(UPSTREAM);
            }
        }
        Ok(out)
    }
}
pub(super) async fn serve(
    State(state): State<AppState>,
    cfg: Sources,
    Path((token, _)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    let relay = &state.catalog.relay;
    let bytes = relay.verify(&token)?;
    let grant: Grant = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if grant.u != cfg.username {
        return Err(DENIED);
    }
    if grant.e <= now() {
        return Err(EXPIRED);
    }
    let source = match grant.f {
        Feed::Vod => cfg.site(&grant.s)?,
        Feed::Live => cfg.live(&grant.s)?,
    };
    if grant.v != fingerprint(source) {
        return Err(EXPIRED);
    }
    let (target, mut origin) = relay
        .response(&url(&source.address)?, &source.ua, url(&grant.a)?, &headers)
        .await?;
    let status = origin.status();
    if !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(Failure(status, "媒体源请求失败"));
    }
    let content_type = origin
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let manifest = status.is_success()
        && (target.path().to_lowercase().ends_with(".m3u8")
            || matches!(
                &*content_type,
                "application/vnd.apple.mpegurl"
                    | "application/x-mpegurl"
                    | "audio/mpegurl"
                    | "audio/x-mpegurl"
            ));
    let mut response = if manifest {
        if status == StatusCode::PARTIAL_CONTENT {
            return Err(Failure(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "播放列表不支持分段读取",
            ));
        }
        let mut data = Vec::new();
        while let Some(chunk) = origin.chunk().await.map_err(http_failure)? {
            if data.len() + chunk.len() > MAX_MANIFEST {
                return Err(UPSTREAM);
            }
            data.extend_from_slice(&chunk);
        }
        let manifest = relay.manifest(
            std::str::from_utf8(&data).map_err(|_| UPSTREAM)?,
            &target,
            &grant,
        )?;
        Response::builder()
            .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
            .body(Body::from(manifest))
            .map_err(|_| UPSTREAM)?
    } else {
        let allowed = if content_type.starts_with("video/")
            || content_type.starts_with("audio/")
            || matches!(&*content_type, "text/vtt" | "application/mp4")
        {
            content_type.as_str()
        } else {
            "application/octet-stream"
        };
        let mut response = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, allowed);
        for key in [
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::ETAG,
            header::LAST_MODIFIED,
        ] {
            if let Some(v) = origin.headers().get(&key) {
                response = response.header(key, v);
            }
        }
        response
            .body(Body::from_stream(origin.bytes_stream()))
            .map_err(|_| UPSTREAM)?
    };
    response.headers_mut().insert(
        header::CONTENT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::User;
    use axum::{Json, Router, body::to_bytes, extract::Query, http::Request, routing::get};
    use std::collections::HashMap;
    use tower::ServiceExt;
    fn viewer(name: &str) -> User {
        User {
            username: name.into(),
            admin: false,
            role: "user",
        }
    }
    async fn fetch(router: &Router, uri: &str, user: &str, range: Option<&str>) -> Response {
        let mut req = Request::builder().uri(uri).extension(viewer(user));
        if let Some(range) = range {
            req = req.header(header::RANGE, range);
        }
        router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }
    async fn text(response: Response) -> String {
        String::from_utf8(
            to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }
    #[test]
    fn public_resolver_excludes_private_and_special_addresses() {
        for addr in [
            "127.0.0.1",
            "10.1.2.3",
            "100.64.1.2",
            "169.254.169.254",
            "172.17.0.1",
            "192.168.1.2",
            "198.19.2.3",
            "::1",
            "::ffff:10.0.0.1",
            "fd00::1",
            "fe80::1",
            "2002:7f00:1::",
        ] {
            assert!(!internet(addr.parse().unwrap()), "{addr}");
        }
        assert!(internet("2606:4700:4700::1111".parse().unwrap()));
    }
    #[tokio::test]
    async fn relay_rewrites_nested_hls_and_keys_preserves_ranges_and_honors_revocation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let media = base.clone();
        let upstream=Router::new().route("/cms",get(move||{let base=media.clone();async move {Json(json!({"list":[{"vod_id":1,"vod_name":"Fixture","vod_play_url":format!("HD${base}/master.m3u8")}]}))}}))
          .route("/master.m3u8",get(||async{"\u{feff}#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\ntracks/lower.m3u8?variant=low\n"}))
          .route("/tracks/lower.m3u8",get(|Query(query):Query<HashMap<String,String>>|async move{assert_eq!(query["variant"],"low");"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"../key.bin\"\n#EXTINF:5,\nseg.ts?sig=a%2Fb\n#EXT-X-ENDLIST\n"}))
          .route("/key.bin",get(||async{"key material"}))
          .route("/tracks/seg.ts",get(|h:HeaderMap,Query(q):Query<HashMap<String,String>>|async move{assert_eq!(h[header::RANGE],"bytes=2-4");assert_eq!(q["sig"],"a/b");(StatusCode::PARTIAL_CONTENT,[(header::CONTENT_RANGE,"bytes 2-4/10"),(header::CONTENT_TYPE,"video/mp2t")],"234")}))
          .route("/bad",get(||async{axum::response::Redirect::temporary("http://127.0.0.1:1/elsewhere")}));
        let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let db = crate::storage::connect("sqlite::memory:").await.unwrap();
        let config = json!({"api_site":{"a":{"api":format!("{base}/cms")}}});
        crate::storage::save_config(&db, &config).await.unwrap();
        let state = AppState {
            db,
            http: Client::new(),
            owner: "root".into(),
            rooms: Default::default(),
            catalog: Default::default(),
        };
        let router = super::super::routes().with_state(state.clone());
        let detail: Value = serde_json::from_str(
            &text(fetch(&router, "/api/detail?source=a&id=1", "viewer", None).await).await,
        )
        .unwrap();
        let master = detail["playback_urls"][0]
            .as_str()
            .expect("media grant minted for episode");
        assert_eq!(
            fetch(&router, master, "another", None).await.status(),
            StatusCode::FORBIDDEN
        );
        let master_doc = text(fetch(&router, master, "viewer", None).await).await;
        assert_eq!(master_doc.lines().next(), Some("#EXTM3U"));
        let variant = master_doc.lines().find(|s| s.starts_with('/')).unwrap();
        let variant_doc = text(fetch(&router, variant, "viewer", None).await).await;
        let key = URI.captures(&variant_doc).unwrap().get(2).unwrap().as_str();
        assert_eq!(
            text(fetch(&router, key, "viewer", None).await).await,
            "key material"
        );
        let segment = variant_doc.lines().find(|s| s.starts_with('/')).unwrap();
        let range = fetch(&router, segment, "viewer", Some("bytes=2-4")).await;
        assert_eq!(range.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(range.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(text(range).await, "234");
        let cfg = Sources::new(&config, "viewer");
        let source = cfg.site("a").unwrap();
        let grant = Grant {
            u: "viewer".into(),
            s: "a".into(),
            v: fingerprint(source),
            f: Feed::Vod,
            a: format!("{base}/bad"),
            e: now() - 1,
        };
        let expired = state.catalog.relay.sign(&grant).unwrap();
        assert_eq!(
            fetch(&router, &expired, "viewer", None).await.status(),
            StatusCode::GONE
        );
        let redirects = state
            .catalog
            .relay
            .sign(&Grant {
                e: now() + 60,
                ..grant
            })
            .unwrap();
        assert_eq!(
            fetch(&router, &redirects, "viewer", None).await.status(),
            StatusCode::FORBIDDEN
        );
        let mut new_headers = config.clone();
        new_headers["api_site"]["a"]["ua"] = json!("new-client");
        crate::storage::save_config(&state.db, &new_headers)
            .await
            .unwrap();
        assert_eq!(
            fetch(&router, segment, "viewer", None).await.status(),
            StatusCode::GONE
        );
        let mut restricted = config.clone();
        restricted["UserConfig"] = json!({"Users":[{"username":"viewer","enabledApis":["other"]}]});
        crate::storage::save_config(&state.db, &restricted)
            .await
            .unwrap();
        assert_eq!(
            fetch(&router, segment, "viewer", None).await.status(),
            StatusCode::FORBIDDEN
        );
        task.abort();
    }
}
