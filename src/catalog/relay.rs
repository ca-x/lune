//! Session-bound media grants. Only the server can mint a URL for a stream or manifest child.
use super::{
    AppState, Failure, Result, Source, Sources, StatusCode, UPSTREAM, Url, http_failure, url,
};
use super::{DEFAULT_USER_AGENT, mirrors, user_agent};
use crate::account::parental::{MediaType, SearchRules};
use axum::{
    body::{Body, HttpBody},
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce, aead::Aead};
use futures_util::StreamExt;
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
    collections::HashMap,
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
    Poster,
    Content,
}
#[derive(Serialize, Deserialize, Clone)]
struct Grant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<ContentScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live_headers: Option<StreamHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mirror: Option<mirrors::Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    child: Option<ChildGrant>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    personal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    episode: Option<crate::plugin_market::hls::Episode>,
    u: String,
    s: String,
    v: String,
    f: Feed,
    a: String,
    e: u64,
}
#[derive(Serialize, Deserialize, Clone)]
struct ContentScope {
    mature: bool,
    session: String,
    #[serde(flatten)]
    headers: StreamHeaders,
    #[serde(default)]
    playlist: bool,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub(super) struct StreamHeaders {
    pub(super) referer: Option<String>,
    origin: Option<String>,
    pub(super) user_agent: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct ChildGrant {
    session: String,
    title: String,
    media_type: Option<MediaType>,
}
impl ChildGrant {
    fn permitted(&self, rules: &SearchRules) -> bool {
        self.media_type.is_some_and(|kind| rules.permits(kind)) && !rules.blocks(&self.title)
    }
}
pub(super) fn fingerprint(source: &Source) -> String {
    let mut digest = Sha256::new();
    for field in [&source.address, &source.detail, &source.ua] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    if let Some(revision) = &source.personal_revision {
        digest.update(revision.as_bytes());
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

fn public_host(target: &Url) -> bool {
    match target.host() {
        Some(url::Host::Ipv4(ip)) => internet(ip.into()),
        Some(url::Host::Ipv6(ip)) => internet(ip.into()),
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name.contains('.')
                && ![".localhost", ".local", ".lan", ".internal", ".home.arpa"]
                    .into_iter()
                    .any(|suffix| name.ends_with(suffix))
                && name != "home.arpa"
        }
        None => false,
    }
}

pub(super) fn public_http(target: &Url) -> bool {
    matches!(target.scheme(), "http" | "https")
        && target.username().is_empty()
        && target.password().is_none()
        && public_host(target)
}

/// Serve a ready episode cache in place of the upstream manifest. The grant keeps
/// authorizing the original upstream address, so the cache only applies while the
/// current source configuration still produces the same fingerprint.
async fn cached_vod(
    state: &AppState,
    grant: &Grant,
    headers: &HeaderMap,
    method: &axum::http::Method,
) -> Result<Option<Response>> {
    if !matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD) {
        return Ok(None);
    }
    if grant.personal || grant.child.is_some() || grant.mirror.is_some() {
        return Ok(None);
    }
    let session = match crate::account::session_digest(headers) {
        Ok(session) => session,
        Err(_) => return Ok(None),
    };
    let Ok(current) = crate::account::session_user(state, &session).await else {
        return Ok(None);
    };
    if current.username != grant.u || current.role == "child" {
        return Ok(None);
    }
    let Ok(cache) = state.plugins.service::<crate::player_tools::Cache>() else {
        return Ok(None);
    };
    let Ok(Some(cached)) = cache
        .playback_manifest(state, &current.username, &grant.s, &grant.v, &grant.a)
        .await
    else {
        return Ok(None);
    };
    let route = if cached.live { "live" } else { "asset" };
    let rendered = rewrite_cache_manifest(
        &cached.manifest,
        &cached.assets,
        &cached.id,
        route,
        &current.username,
    );
    let id = cached.id;
    let body = if *method == axum::http::Method::HEAD {
        Body::empty()
    } else {
        Body::from(rendered)
    };
    Ok(Some(
        crate::plugin_market::ad_skip_headers(Response::builder(), cached.ad_skipped)
            .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
            .header(
                header::CONTENT_LENGTH,
                body.size_hint().exact().unwrap_or(0),
            )
            .header(header::CONTENT_ENCODING, "identity")
            .header(header::CACHE_CONTROL, "private, no-store")
            .header("x-lune-cache", id)
            .body(body)
            .map_err(|_| UPSTREAM)?,
    ))
}

/// Rewrite the cached manifest once per unique asset name instead of doing
/// recursive substring replacement. Names like `1.ts` and `21.ts` are not
/// unique substrings of each other, so a global `str::replace` corrupts both
/// segment lines and already-rewritten URLs.
pub(crate) fn rewrite_cache_manifest(
    manifest: &str,
    assets: &[String],
    id: &str,
    route: &str,
    username: &str,
) -> String {
    let base = format!("/api/video-cache/{id}/{route}/");
    let user = urlencoding(username);
    let targets: HashMap<&str, String> = assets
        .iter()
        .map(|asset| (asset.as_str(), format!("{base}{asset}?expectedUser={user}")))
        .collect();

    let mut rendered = String::with_capacity(manifest.len());
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "#EXTM3U" {
            rendered.push_str(line);
        } else if !trimmed.starts_with('#') {
            // Plain segment URI: the cached manifest stores the bare asset name.
            match targets.get(trimmed) {
                Some(target) => rendered.push_str(target),
                None => rendered.push_str(line),
            }
        } else if (trimmed.starts_with("#EXT-X-KEY:") || trimmed.starts_with("#EXT-X-MAP:"))
            && let Some(start) = trimmed.find("URI=\"")
        {
            let value = &trimmed[start + 5..];
            match value.find('"') {
                Some(end) => {
                    let name = &value[..end];
                    match targets.get(name) {
                        Some(target) => {
                            rendered.push_str(&trimmed[..start + 5]);
                            rendered.push_str(target);
                            rendered.push_str(&value[end..]);
                        }
                        None => rendered.push_str(line),
                    }
                }
                None => rendered.push_str(line),
            }
        } else {
            rendered.push_str(line);
        }
        rendered.push('\n');
    }
    rendered
}

fn urlencoding(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
// Only an operator-configured origin may delegate destination DNS to an egress proxy.
// Each redirect is classified again before any connection or request headers are sent.
struct OriginClients {
    configured: Client,
    local: Client,
    public: Client,
}
impl OriginClients {
    fn new(media: bool) -> reqwest::Result<Self> {
        let builder = || {
            let builder = Client::builder()
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .read_timeout(Duration::from_secs(20))
                .pool_idle_timeout(Duration::from_secs(45));
            if media {
                builder.no_gzip().no_brotli().no_zstd().no_deflate()
            } else {
                builder
            }
        };
        Ok(Self {
            configured: builder().build()?,
            local: builder().no_proxy().build()?,
            public: builder()
                .no_proxy()
                .dns_resolver(Arc::new(PublicDns))
                .build()?,
        })
    }
    fn for_hop(&self, configured: Option<&Url>, target: &Url) -> Result<&Client> {
        let local = !public_host(target);
        if configured.is_some_and(|origin| origin.origin() == target.origin()) {
            return Ok(if local { &self.local } else { &self.configured });
        }
        if local {
            return Err(DENIED);
        }
        Ok(&self.public)
    }
}
struct Clients {
    documents: OriginClients,
    media: OriginClients,
}
pub(super) struct Relay {
    pub(super) segment_fills: mirrors::FillCapacity,
    pub(super) segment_readers: Arc<tokio::sync::Semaphore>,
    pub(super) verified_segments: mirrors::SegmentCache,
    key: [u8; 32],
    sealed_key: [u8; 32],
    clients: std::sync::OnceLock<reqwest::Result<Clients>>,
}
impl Default for Relay {
    fn default() -> Self {
        Self {
            segment_fills: mirrors::FillCapacity::default(),
            segment_readers: Arc::new(tokio::sync::Semaphore::new(mirrors::READER_SLOTS)),
            verified_segments: mirrors::segment_cache(),
            key: rand::random(),
            sealed_key: rand::random(),
            clients: Default::default(),
        }
    }
}
impl Relay {
    fn clients(&self) -> Result<&Clients> {
        self.clients
            .get_or_init(|| {
                Ok(Clients {
                    documents: OriginClients::new(false)?,
                    media: OriginClients::new(true)?,
                })
            })
            .as_ref()
            .map_err(|_| UPSTREAM)
    }
    fn sign(&self, grant: &Grant) -> Result<String> {
        let target = url(&grant.a)?;
        if grant.a.len() > MAX_GRANT_URL
            || !target.username().is_empty()
            || target.password().is_some()
            || (grant.personal && !public_http(&target))
        {
            return Err(DENIED);
        }
        let payload = serde_json::to_vec(grant).map_err(|_| UPSTREAM)?;
        let token = if grant.child.is_some() || grant.personal {
            let nonce: [u8; 24] = rand::random();
            let cipher = XChaCha20Poly1305::new((&self.sealed_key).into());
            let data = cipher
                .encrypt(XNonce::from_slice(&nonce), payload.as_slice())
                .map_err(|_| UPSTREAM)?;
            format!(
                "c.{}",
                URL_SAFE_NO_PAD.encode([nonce.as_slice(), &data].concat())
            )
        } else {
            let mut mac = <Signature as Mac>::new_from_slice(&self.key).map_err(|_| UPSTREAM)?;
            mac.update(&payload);
            format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(payload),
                URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
            )
        };
        let suffix = if grant.content.as_ref().is_some_and(|scope| scope.playlist) {
            "m3u8"
        } else {
            target
                .path()
                .rsplit('.')
                .next()
                .filter(|s| s.len() <= 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                .unwrap_or("bin")
        };
        Ok(format!("/api/media/relay/{token}/stream.{suffix}"))
    }
    fn verify(&self, token: &str) -> Result<Vec<u8>> {
        if token.len() > 12 * 1024 {
            return Err(DENIED);
        }
        if let Some(encoded) = token.strip_prefix("c.") {
            let data = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| DENIED)?;
            let (nonce, payload) = data.split_at_checked(24).ok_or(DENIED)?;
            let cipher = XChaCha20Poly1305::new((&self.sealed_key).into());
            return cipher
                .decrypt(XNonce::from_slice(nonce), payload)
                .map_err(|_| DENIED);
        }
        let (payload, tag) = token.split_once('.').ok_or(DENIED)?;
        let payload = URL_SAFE_NO_PAD.decode(payload).map_err(|_| DENIED)?;
        let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| DENIED)?;
        let mut mac = <Signature as Mac>::new_from_slice(&self.key).map_err(|_| UPSTREAM)?;
        mac.update(&payload);
        mac.verify_slice(&tag).map_err(|_| DENIED)?;
        Ok(payload)
    }
    fn grant(&self, cfg: &Sources, source: &Source, f: Feed, address: &str) -> Grant {
        Grant {
            content: None,
            live_headers: None,
            mirror: None,
            child: None,
            personal: source.personal_revision.is_some(),
            episode: None,
            u: cfg.username.clone(),
            s: source.key.clone(),
            v: fingerprint(source),
            f,
            a: address.to_owned(),
            e: now() + 12 * 60 * 60,
        }
    }
    fn mint(&self, cfg: &Sources, source: &Source, f: Feed, address: &str) -> String {
        self.sign(&self.grant(cfg, source, f, address))
            .unwrap_or_default()
    }
    pub(super) fn vod(&self, cfg: &Sources, site: &Source, mut video: Value) -> Value {
        if site.content.is_some() {
            return video;
        }
        let work = video["id"].as_str().map(str::to_owned);
        let vod_grant = |index, address: &str| {
            let mut grant = self.grant(cfg, site, Feed::Vod, address);
            grant.episode = work
                .as_ref()
                .map(|work| crate::plugin_market::hls::Episode {
                    work: work.clone(),
                    number: index + 1,
                });
            grant
        };
        if let Some(child) = &cfg.child {
            let scope = ChildGrant {
                session: child.session.clone(),
                media_type: super::cms::media_type(site, &video),
                title: video["title"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(500)
                    .collect(),
            };
            let urls: Vec<_> = video["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, episode)| {
                    let mut grant = vod_grant(index, episode.as_str().unwrap_or_default());
                    grant.child = Some(scope.clone());
                    self.sign(&grant).unwrap_or_default()
                })
                .collect();
            video["playback_urls"] = json!(urls);
            video["episodes"] = json!(urls);
            if let Some(fields) = video.as_object_mut() {
                fields.remove("desc");
            }
            return video;
        }
        if site.personal_revision.is_some() {
            self.personal_poster(cfg, site, &mut video);
            let playable: Vec<_> = video["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, address)| {
                    let signed = self.sign(&vod_grant(index, address.as_str()?)).ok()?;
                    let title = video["episodes_titles"][index]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| (index + 1).to_string());
                    Some((signed, title))
                })
                .collect();
            let (urls, titles): (Vec<_>, Vec<_>) = playable.into_iter().unzip();
            video["playback_urls"] = json!(urls);
            video["episodes"] = json!(urls);
            video["episodes_titles"] = json!(titles);
            return video;
        }
        if let Some(policy) = &site.mirrors {
            let urls: Vec<_> = video["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, episode)| {
                    let address = episode.as_str()?;
                    if !policy.offers_mirror(address) {
                        return None;
                    }
                    let mut grant = vod_grant(index, address);
                    grant.mirror = Some(mirrors::Scope::Playlist(address.to_owned()));
                    self.sign(&grant).ok()
                })
                .collect();
            if urls.iter().any(Option::is_some) {
                video["verified_mirror_urls"] = json!(urls);
            }
        }
        video["playback_urls"] = json!(
            video["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, v)| self
                    .sign(&vod_grant(index, v.as_str().unwrap_or_default()))
                    .unwrap_or_default())
                .collect::<Vec<_>>()
        );
        video
    }
    pub(super) fn live(
        &self,
        cfg: &Sources,
        site: &Source,
        address: &str,
        headers: &StreamHeaders,
    ) -> String {
        let mut grant = self.grant(cfg, site, Feed::Live, address);
        if headers != &StreamHeaders::default() {
            grant.live_headers = Some(headers.clone());
        }
        self.sign(&grant).unwrap_or_default()
    }

    pub(super) fn personal_poster(&self, cfg: &Sources, site: &Source, row: &mut Value) {
        if site.content.is_none() && site.personal_revision.is_some() {
            row["poster"] = self
                .mint(
                    cfg,
                    site,
                    Feed::Poster,
                    row["poster"].as_str().unwrap_or_default(),
                )
                .into();
        }
    }

    pub(super) async fn document(
        &self,
        configured: Option<&Url>,
        ua: &str,
        target: Url,
    ) -> Result<(Url, reqwest::Response)> {
        self.response(configured, ua, target, None).await
    }
    pub(super) async fn response(
        &self,
        configured: Option<&Url>,
        ua: &str,
        target: Url,
        media_headers: Option<&HeaderMap>,
    ) -> Result<(Url, reqwest::Response)> {
        self.request(configured, ua, target, media_headers, None, false)
            .await
    }
    async fn request(
        &self,
        configured: Option<&Url>,
        ua: &str,
        mut target: Url,
        media_headers: Option<&HeaderMap>,
        content: Option<&StreamHeaders>,
        require_https: bool,
    ) -> Result<(Url, reqwest::Response)> {
        let clients = self.clients()?;
        let origins = if media_headers.is_some() {
            &clients.media
        } else {
            &clients.documents
        };

        for _ in 0..=4 {
            if target.password().is_some()
                || !target.username().is_empty()
                || (require_https && target.scheme() != "https")
                || !matches!(target.scheme(), "http" | "https")
            {
                return Err(DENIED);
            }
            let mut request = origins.for_hop(configured, &target)?.get(target.clone());
            request = request.header(
                header::USER_AGENT,
                user_agent(content.and_then(|s| s.user_agent.as_deref()).unwrap_or(ua)),
            );
            if let Some(scope) = content {
                if let Some(referer) = &scope.referer {
                    request = request.header(header::REFERER, referer);
                }
                if let Some(origin) = &scope.origin {
                    request = request.header(header::ORIGIN, origin);
                }
            }
            if let Some(headers) = media_headers {
                request = request.header(header::ACCEPT_ENCODING, "identity");
                // Rewriting playlist links changes the byte offsets. Ranges only apply to
                // the selected representation; the upstream playlist is read in full.
                if !playlist_path(&target) {
                    for key in [header::RANGE, header::IF_RANGE] {
                        if let Some(value) = headers.get(&key) {
                            request = request.header(key, value);
                        }
                    }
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
    // A verified segment attempt is exactly one GET, including failures and redirects.
    pub(super) async fn segment_response(
        &self,
        configured: &Url,
        target: &Url,
        ua: &str,
        range: Option<String>,
    ) -> Result<reqwest::Response> {
        let mut request = self
            .clients()?
            .media
            .for_hop(Some(configured), target)?
            .get(target.clone())
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        request = request.header(header::USER_AGENT, user_agent(ua));
        request.send().await.map_err(http_failure)
    }
    fn manifest(
        &self,
        raw: &str,
        base: &Url,
        grant: &Grant,
        policy: Option<&mirrors::Policy>,
    ) -> Result<String> {
        let raw = raw.trim_start_matches('\u{feff}');
        if !raw.starts_with("#EXTM3U") {
            return Err(UPSTREAM);
        }
        let active = match (&grant.mirror, policy) {
            (Some(mirrors::Scope::Playlist(root)), Some(policy)) if policy.configured(root) => {
                Some((root, policy))
            }
            _ => None,
        };
        let complete_media = active.is_some() && mirrors::Policy::accepts_media(raw);
        let link = |relative: &str, playlist: bool, segment: bool| -> Result<String> {
            let resolved = base.join(relative).map_err(|_| UPSTREAM)?;
            self.sign(&Grant {
                mirror: active.and_then(|(root, policy)| {
                    if playlist {
                        Some(mirrors::Scope::Playlist(root.clone()))
                    } else if segment && complete_media {
                        policy.scope(root, &resolved)
                    } else {
                        None
                    }
                }),
                content: grant.content.clone().map(|mut scope| {
                    scope.playlist = playlist;
                    scope
                }),
                a: resolved.into(),
                episode: playlist.then(|| grant.episode.clone()).flatten(),
                ..grant.clone()
            })
        };
        let mut out = String::with_capacity(raw.len());
        let mut segment = false;
        let mut variant = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                if trimmed.starts_with("#EXTINF:") {
                    segment = true;
                }
                if trimmed.starts_with("#EXT-X-STREAM-INF:") {
                    variant = true;
                }
                let rendition = trimmed.starts_with("#EXT-X-MEDIA:")
                    || trimmed.starts_with("#EXT-X-I-FRAME-STREAM-INF:");
                let mut pos = 0;
                for capture in URI.captures_iter(line) {
                    let matched = capture.get(2).ok_or(UPSTREAM)?;
                    out.push_str(&line[pos..matched.start()]);
                    out.push_str(&link(matched.as_str(), rendition, false)?);
                    pos = matched.end();
                }
                out.push_str(&line[pos..]);
            } else if !trimmed.is_empty() {
                out.push_str(&link(trimmed, variant, segment)?);
                variant = false;
                segment = false;
            }
            out.push('\n');
            if out.len() > MAX_RENDERED_MANIFEST {
                return Err(UPSTREAM);
            }
        }
        Ok(out)
    }
}
pub(crate) async fn public_document(
    state: &AppState,
    address: &str,
) -> std::result::Result<(Url, String), crate::Error> {
    tokio::time::timeout(Duration::from_secs(18), async {
        let address =
            Url::parse(address).map_err(|_| crate::Error::bad("Invalid subscription address"))?;
        if address.scheme() != "https" || !public_http(&address) {
            return Err(crate::Error::bad("A public HTTPS address is required"));
        }
        let (resolved, response) = state
            .catalog
            .relay
            .request(None, "", address, None, None, true)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(crate::Error(
                StatusCode::NOT_FOUND,
                "Source document missing".into(),
            ));
        }
        if resolved.scheme() != "https" || !response.status().is_success() {
            return Err(crate::Error::upstream("Content source download failed"));
        }
        let mut chunks = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = chunks.next().await {
            let chunk =
                chunk.map_err(|_| crate::Error::upstream("Content source download failed"))?;
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(crate::Error::bad("Content source document too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((
            resolved,
            String::from_utf8(bytes)
                .map_err(|_| crate::Error::bad("Invalid content source document"))?,
        ))
    })
    .await
    .map_err(|_| crate::Error::upstream("Content source timed out"))?
}

pub(crate) fn content_grant(
    state: &AppState,
    user: &str,
    session: String,
    provider: &str,
    revision: &str,
    (stream, mature): (&Value, bool),
) -> std::result::Result<String, crate::Error> {
    let field = |name: &str| {
        stream["headers"]
            .as_object()
            .and_then(|h| h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
            .and_then(|(_, v)| v.as_str())
            .filter(|v| v.len() <= 1024 && HeaderValue::from_str(v).is_ok())
            .map(str::to_owned)
    };
    let address = stream["url"]
        .as_str()
        .ok_or_else(|| crate::Error::upstream("Missing playback URL"))?;
    Ok(state.catalog.relay.sign(&Grant {
        live_headers: None,
        content: Some(ContentScope {
            mature,
            session,
            headers: StreamHeaders {
                referer: field("referer"),
                origin: field("origin"),
                user_agent: field("user-agent"),
            },
            playlist: stream["format"] == "hls",
        }),
        mirror: None,
        child: None,
        personal: true,
        episode: None,
        u: user.into(),
        s: provider.into(),
        v: revision.into(),
        f: Feed::Content,
        a: address.into(),
        e: now() + 12 * 60 * 60,
    })?)
}
fn playlist_path(target: &Url) -> bool {
    target
        .path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8"))
}
fn media_type(origin: &reqwest::Response) -> String {
    origin
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}
fn is_playlist(target: &Url, media_type: &str) -> bool {
    playlist_path(target)
        || matches!(
            media_type,
            "application/vnd.apple.mpegurl"
                | "application/x-mpegurl"
                | "audio/mpegurl"
                | "audio/x-mpegurl"
        )
}
pub(super) async fn serve(
    State(state): State<AppState>,
    cfg: Sources,
    Path((token, _)): Path<(String, String)>,
    method: axum::http::Method,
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
    match (&cfg.child, &grant.child) {
        (Some(child), Some(lock))
            if child.session == lock.session && lock.permitted(&child.rules) =>
        {
            check_quota(&state, &cfg.username, &headers).await?;
        }
        (None, None) => {}
        _ => return Err(DENIED),
    }
    let content_source;
    let source = match grant.f {
        Feed::Content => {
            let scope = grant.content.as_ref().ok_or(DENIED)?;
            if cfg.child.is_some()
                || crate::account::session_digest(&headers).map_err(|_| DENIED)? != scope.session
                || !crate::plugin_market::content::permits_grant(
                    &state,
                    &cfg.username,
                    &grant.s,
                    &grant.v,
                    scope.mature,
                )
                .await
                .map_err(|_| DENIED)?
            {
                return Err(DENIED);
            }
            content_source = Source {
                address: grant.a.clone(),
                ua: scope.headers.user_agent.clone().unwrap_or_default(),
                personal_revision: Some(grant.v.clone().into()),
                ..Default::default()
            };
            &content_source
        }
        Feed::Vod | Feed::Poster => cfg.site(&grant.s)?,
        Feed::Live => cfg.live(&grant.s)?,
    };
    if !matches!(grant.f, Feed::Content)
        && (grant.v != fingerprint(source) || grant.personal != source.personal_revision.is_some())
    {
        return Err(EXPIRED);
    }
    if matches!(grant.f, Feed::Poster) {
        return poster(relay, url(&grant.a)?).await;
    }
    if matches!(grant.f, Feed::Vod)
        && let Some(cached) = cached_vod(&state, &grant, &headers, &method).await?
    {
        return Ok(cached);
    }
    let configured = url(&source.address)?;
    let allowed_origin = source.personal_revision.is_none().then_some(&configured);
    if method == axum::http::Method::GET
        && !headers.contains_key(header::RANGE)
        && !headers.contains_key(header::IF_RANGE)
        && let Some(mirrors::Scope::Segment { playlist, sha256 }) = &grant.mirror
    {
        let target = url(&grant.a)?;
        let response = mirrors::serve(
            relay,
            source,
            (playlist, sha256),
            &configured,
            &target,
            &headers,
            cfg.verified_fill_profile,
        )
        .await?;
        // A shared fill may finish after a waiting viewer signs out or an operator revokes access.
        let session = crate::account::session_digest(&headers)
            .map_err(|err| Failure(err.0, "Unauthorized"))?;
        let current = crate::account::session_user(&state, &session)
            .await
            .map_err(|err| Failure(err.0, "Unauthorized"))?;
        if current.username != grant.u || current.role == "child" {
            return Err(DENIED);
        }
        if grant.e <= now() {
            return Err(EXPIRED);
        }
        let fresh = state
            .config()
            .await
            .map_err(|err| Failure(err.0, "读取配置失败"))?;
        let fresh_scope = Sources::for_user(&state, &fresh, &current.username)
            .await
            .map_err(|err| Failure(err.0, "读取片源设置失败"))?;
        let fresh_source = fresh_scope.site(&grant.s)?;
        let length = |site: &Source| {
            site.mirrors
                .as_ref()?
                .segment_length(playlist, &target, sha256)
        };
        if fingerprint(fresh_source) != grant.v || length(fresh_source) != length(source) {
            return Err(EXPIRED);
        }
        return Ok(response);
    }
    let stream_headers = grant
        .live_headers
        .as_ref()
        .or_else(|| grant.content.as_ref().map(|s| &s.headers));
    let (mut target, mut origin) = relay
        .request(
            allowed_origin,
            &source.ua,
            url(&grant.a)?,
            Some(&headers),
            stream_headers,
            false,
        )
        .await?;
    let mut content_type = media_type(&origin);
    if headers.contains_key(header::RANGE)
        && matches!(
            origin.status(),
            StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
        )
        && (grant.content.as_ref().is_some_and(|s| s.playlist)
            || is_playlist(&target, &content_type))
    {
        // Extensionless endpoints disclose their type only after the first response.
        // Reclassify every redirect on the retry and never parse a fragment of a playlist.
        drop(origin);
        (target, origin) = relay
            .request(
                allowed_origin,
                &source.ua,
                target,
                Some(&HeaderMap::new()),
                stream_headers,
                false,
            )
            .await?;
        content_type = media_type(&origin);
    }
    let status = origin.status();
    if !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(Failure(status, "媒体源请求失败"));
    }
    let mut response = if status.is_success()
        && (grant.content.as_ref().is_some_and(|s| s.playlist)
            || is_playlist(&target, &content_type))
    {
        if status == StatusCode::PARTIAL_CONTENT {
            return Err(UPSTREAM);
        }
        let mut data = Vec::new();
        while let Some(chunk) = origin.chunk().await.map_err(http_failure)? {
            if data.len() + chunk.len() > MAX_MANIFEST {
                return Err(UPSTREAM);
            }
            data.extend_from_slice(&chunk);
        }
        cfg.recheck_child(&state).await?;
        let raw = std::str::from_utf8(&data).map_err(|_| UPSTREAM)?;
        let filtered = if matches!(grant.f, Feed::Vod) {
            let filter = crate::plugin_market::hls::Filter::load(&state, &cfg.username)
                .await
                .map_err(|_| UPSTREAM)?;
            filter
                .clean(
                    &state,
                    crate::plugin_market::hls::Media {
                        user: &cfg.username,
                        source,
                        source_revision: &grant.v,
                        episode: grant.episode.as_ref(),
                    },
                    raw,
                    &target,
                )
                .await
                .0
        } else {
            None
        };
        let manifest = relay.manifest(
            filtered.as_deref().unwrap_or(raw),
            &target,
            &grant,
            source.mirrors.as_deref(),
        )?;
        let response =
            crate::plugin_market::ad_skip_headers(Response::builder(), filtered.is_some())
                .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
                .header(header::CONTENT_LENGTH, manifest.len());
        response.body(Body::from(manifest)).map_err(|_| UPSTREAM)?
    } else {
        cfg.recheck_child(&state).await?;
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
        for encoding in origin.headers().get_all(header::CONTENT_ENCODING) {
            response = response.header(header::CONTENT_ENCODING, encoding);
        }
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
        let body = if let Some(lock) = grant.child {
            let chunks = origin.bytes_stream();
            Body::from_stream(async_stream::stream! {
                futures_util::pin_mut!(chunks);
                let interval = Duration::from_secs(3);
                let start = tokio::time::Instant::now() + interval;
                let mut check = tokio::time::interval_at(start, interval);
                loop {
                    tokio::select! {
                        biased;
                        _ = check.tick() => {
                            let allowed = check_quota(&state, &cfg.username, &headers).await.is_ok()
                                && SearchRules::load(&state, &cfg.username)
                                    .await.is_ok_and(|rules| lock.permitted(&rules));
                            if !allowed {
                                yield Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                                break;
                            }
                        }
                        chunk = chunks.next() => {
                            let Some(chunk) = chunk else { break; };
                            yield chunk.map_err(std::io::Error::other);
                        }
                    }
                }
            })
        } else {
            Body::from_stream(origin.bytes_stream())
        };
        response.body(body).map_err(|_| UPSTREAM)?
    };
    response
        .headers_mut()
        .entry(header::CONTENT_ENCODING)
        .or_insert(HeaderValue::from_static("identity"));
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

async fn poster(relay: &Relay, target: Url) -> Result<Response> {
    const MAX_POSTER: usize = 2 * 1024 * 1024;
    let (_, mut origin) = relay.document(None, DEFAULT_USER_AGENT, target).await?;
    let kind = media_type(&origin);
    if !origin.status().is_success()
        || !matches!(
            kind.as_str(),
            "image/jpeg" | "image/png" | "image/avif" | "image/webp" | "image/gif"
        )
        || origin
            .content_length()
            .is_some_and(|len| len > MAX_POSTER as u64)
    {
        return Err(UPSTREAM);
    }
    let mut data = Vec::new();
    while let Some(chunk) = origin.chunk().await.map_err(http_failure)? {
        if data.len() + chunk.len() > MAX_POSTER {
            return Err(UPSTREAM);
        }
        data.extend_from_slice(&chunk);
    }
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(data))
        .map_err(|_| UPSTREAM)
}

async fn check_quota(state: &AppState, user: &str, headers: &HeaderMap) -> Result<()> {
    let time = crate::account::parental::viewing_time(state, user, headers)
        .await
        .map_err(|error| Failure(error.0, "无法验证观看时长"))?;
    if time.blocked_by_schedule {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            crate::account::parental::VIEWING_BLACKOUT,
        ));
    }
    if time.remaining_seconds == 0 {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            crate::account::parental::QUOTA_EXHAUSTED,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod transport_tests;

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
    #[test]
    fn cache_manifest_rewrite_keeps_each_asset_uri_flat() {
        let manifest = "#EXTM3U\n#EXT-X-TARGETDURATION:8\n#EXTINF:6.4,\n1.ts\n#EXTINF:4,\n8.ts\n#EXT-X-ENDLIST\n";
        let assets = vec!["1.ts".to_string(), "8.ts".to_string()];
        let rendered = rewrite_cache_manifest(
            manifest,
            &assets,
            "9dcd124fb16c1095cd4d15313327cbb7",
            "asset",
            "admin",
        );
        assert_eq!(
            rendered,
            "#EXTM3U\n#EXT-X-TARGETDURATION:8\n#EXTINF:6.4,\n/api/video-cache/9dcd124fb16c1095cd4d15313327cbb7/asset/1.ts?expectedUser=admin\n#EXTINF:4,\n/api/video-cache/9dcd124fb16c1095cd4d15313327cbb7/asset/8.ts?expectedUser=admin\n#EXT-X-ENDLIST\n"
        );
    }
    #[test]
    fn cache_manifest_rewrite_handles_key_uris_and_ambiguous_names() {
        let manifest = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"1.key\"\n#EXTINF:4,\n1.ts\n#EXTINF:4,\n21.ts\n#EXT-X-ENDLIST\n";
        let assets = vec!["1.key".to_string(), "1.ts".to_string(), "21.ts".to_string()];
        let rendered = rewrite_cache_manifest(
            manifest,
            &assets,
            "id12345678901234567890123456789012",
            "asset",
            "admin",
        );
        assert!(rendered.contains("#EXT-X-KEY:METHOD=AES-128,URI=\"/api/video-cache/id12345678901234567890123456789012/asset/1.key?expectedUser=admin\""));
        assert!(rendered.contains(
            "\n/api/video-cache/id12345678901234567890123456789012/asset/1.ts?expectedUser=admin\n"
        ));
        assert!(rendered.contains(
            "\n/api/video-cache/id12345678901234567890123456789012/asset/21.ts?expectedUser=admin\n"
        ));
        assert!(!rendered.contains("asset/1.ts?expectedUser=admin/asset"));
        let partial = rewrite_cache_manifest(manifest, &assets, "id", "live", "admin");
        assert!(partial.contains("\n/api/video-cache/id/live/21.ts?expectedUser=admin\n"));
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
            licenses: Default::default(),
            plugins: crate::plugins::Runtime::start().await.unwrap(),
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
            content: None,
            live_headers: None,
            mirror: None,
            child: None,
            personal: false,
            episode: None,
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
