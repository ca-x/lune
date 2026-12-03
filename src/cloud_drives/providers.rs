//! Fixed provider API endpoints and a separate credential-free client for signed downloads.
use super::{Credentials, Provider, rejected, unavailable, upstream, valid_secret};
use crate::{Error, nas::transport};
use axum::http::{HeaderMap, Method, StatusCode, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    Client, RequestBuilder, Response,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use url::Url;

const DROPBOX_API: &str = "https://api.dropboxapi.com";
const DROPBOX_CONTENT: &str = "https://content.dropboxapi.com";
const PAN_API: &str = "https://open-api.123pan.com";
const PAGE: u16 = 100;
const MAX_JSON: usize = 1024 * 1024;
const NET_TIMEOUT: Duration = Duration::from_secs(10);
static REQUESTS: Semaphore = Semaphore::const_new(24);

fn http() -> reqwest::ClientBuilder {
    Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .read_timeout(NET_TIMEOUT)
        .retry(reqwest::retry::never())
        .no_proxy()
        .referer(false)
        .no_gzip()
        .no_brotli()
}

fn endpoint(origin: &str, path: &str) -> Result<Url, Error> {
    Url::parse(&format!("{origin}{path}")).map_err(|_| upstream())
}

fn request(method: Method, origin: &str, path: &str) -> Result<RequestBuilder, Error> {
    #[cfg(test)]
    if let Ok(test_origin) = FIXTURE.try_with(Clone::clone) {
        let host = match origin {
            DROPBOX_API => "dropbox",
            DROPBOX_CONTENT => "dropbox-content",
            PAN_API => "pan123",
            _ => return Err(upstream()),
        };
        let url = test_origin
            .join(&format!("/{host}{path}"))
            .map_err(|_| upstream())?;
        return Ok(fixture_client()?.request(method, url));
    }
    static FIXED: LazyLock<reqwest::Result<Client>> =
        LazyLock::new(|| http().https_only(true).redirect(Policy::none()).build());
    Ok(FIXED
        .as_ref()
        .map_err(|_| upstream())?
        .request(method, endpoint(origin, path)?))
}

#[cfg(test)]
tokio::task_local! { pub(super) static FIXTURE: Url; }

#[cfg(test)]
fn fixture_client() -> Result<&'static Client, Error> {
    static LOCAL: LazyLock<reqwest::Result<Client>> =
        LazyLock::new(|| http().redirect(Policy::none()).build());
    LOCAL.as_ref().map_err(|_| upstream())
}

fn request_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error(
            StatusCode::GATEWAY_TIMEOUT,
            "Cloud drive request timed out".into(),
        )
    } else {
        upstream()
    }
}

fn status_error(status: StatusCode) -> Error {
    match status {
        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => rejected(),
        StatusCode::NOT_FOUND | StatusCode::CONFLICT => unavailable(),
        StatusCode::TOO_MANY_REQUESTS => Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Cloud drive is busy. Try again later.".into(),
        ),
        _ => upstream(),
    }
}

async fn decode<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, Error> {
    let _slot = REQUESTS
        .try_acquire()
        .map_err(|_| status_error(StatusCode::TOO_MANY_REQUESTS))?;
    let mut response = req
        .timeout(NET_TIMEOUT)
        .send()
        .await
        .map_err(request_error)?;
    if !response.status().is_success() {
        return Err(status_error(response.status()));
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_JSON as u64)
    {
        return Err(upstream());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if chunk.len() > MAX_JSON - bytes.len() {
            return Err(upstream());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| upstream())
}

#[derive(Clone)]
pub(super) struct Access {
    token: String,
    until: Instant,
}

impl Access {
    fn new(token: String, expires_in: u64) -> Result<Self, Error> {
        if !valid_secret(&token) || expires_in == 0 {
            return Err(upstream());
        }
        Ok(Self {
            token,
            until: Instant::now() + Duration::from_secs(expires_in.saturating_sub(30).min(300)),
        })
    }

    pub(super) fn current(&self) -> bool {
        Instant::now() < self.until
    }
}

#[derive(Deserialize)]
struct DropboxToken {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

fn dropbox_token(input: &[(&str, &str)]) -> Result<RequestBuilder, Error> {
    Ok(request(Method::POST, DROPBOX_API, "/oauth2/token")?.form(input))
}

pub(super) fn dropbox_authorize(app_key: &str, verifier: &str) -> Result<Url, Error> {
    let mut url = endpoint("https://www.dropbox.com", "/oauth2/authorize")?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    url.query_pairs_mut().extend_pairs([
        ("client_id", app_key),
        ("response_type", "code"),
        ("token_access_type", "offline"),
        ("scope", "files.metadata.read files.content.read"),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    Ok(url)
}

pub(super) async fn dropbox_exchange(
    app_key: &str,
    verifier: &str,
    code: &str,
) -> Result<(Access, String), Error> {
    let result: DropboxToken = decode(dropbox_token(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", app_key),
        ("code_verifier", verifier),
    ])?)
    .await?;
    let refresh = result
        .refresh_token
        .filter(|s| valid_secret(s))
        .ok_or_else(rejected)?;
    Ok((
        Access::new(result.access_token, result.expires_in)?,
        refresh,
    ))
}

#[derive(Deserialize)]
struct PanEnvelope<T> {
    code: u64,
    data: Option<T>,
}

async fn pan_decode<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, Error> {
    let value: PanEnvelope<T> = decode(request).await?;
    if value.code != 0 {
        return Err(rejected());
    }
    value.data.ok_or_else(upstream)
}

fn pan(method: Method, path: &str) -> Result<RequestBuilder, Error> {
    Ok(request(method, PAN_API, path)?.header("Platform", "open_platform"))
}

pub(super) async fn token(credentials: &Credentials) -> Result<Access, Error> {
    match credentials {
        Credentials::Dropbox {
            app_key,
            refresh_token,
        } => {
            let result: DropboxToken = decode(dropbox_token(&[
                ("grant_type", "refresh_token"),
                ("client_id", app_key),
                ("refresh_token", refresh_token),
            ])?)
            .await?;
            Access::new(result.access_token, result.expires_in)
        }
        Credentials::Pan123 {
            client_id,
            client_secret,
        } => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Token {
                access_token: String,
                expired_at: Option<String>,
            }
            let value: Token =
                pan_decode(pan(Method::POST, "/api/v1/access_token")?.json(&json!({
                    "clientID": client_id, "clientSecret": client_secret,
                })))
                .await?;
            let ttl = value
                .expired_at
                .as_deref()
                .map(|timestamp| {
                    chrono::DateTime::parse_from_rfc3339(timestamp)
                        .map_err(|_| upstream())
                        .and_then(|expiry| {
                            u64::try_from((expiry.to_utc() - chrono::Utc::now()).num_seconds())
                                .map_err(|_| rejected())
                        })
                })
                .transpose()?
                // The client-credentials endpoint normally issues a token valid for multiple days.
                .unwrap_or(330);
            Access::new(value.access_token, ttl)
        }
    }
}

pub(super) struct Item {
    pub id: String,
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
}

pub(super) struct Page {
    pub items: Vec<Item>,
    pub next: Option<String>,
}

fn dropbox_id(id: &str) -> bool {
    id.strip_prefix("id:").is_some_and(|value| {
        !value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn pan_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok()
}

async fn dropbox_list(token: &Access, parent: &str, cursor: Option<&str>) -> Result<Page, Error> {
    #[derive(Deserialize)]
    struct Entry {
        #[serde(rename = ".tag")]
        kind: String,
        id: Option<String>,
        name: String,
        size: Option<u64>,
    }
    #[derive(Deserialize)]
    struct Entries {
        entries: Vec<Entry>,
        has_more: bool,
        cursor: String,
    }
    if !parent.is_empty() && !dropbox_id(parent) {
        return Err(unavailable());
    }
    let (path, body) = if let Some(cursor) = cursor {
        ("/2/files/list_folder/continue", json!({"cursor": cursor}))
    } else {
        (
            "/2/files/list_folder",
            json!({"path": parent, "limit": PAGE, "recursive": false, "include_deleted": false}),
        )
    };
    let rows: Entries = decode(
        request(Method::POST, DROPBOX_API, path)?
            .bearer_auth(&token.token)
            .json(&body),
    )
    .await?;
    let next = rows.has_more.then_some(rows.cursor);
    if rows.entries.len() > 2000
        || next
            .as_deref()
            .is_some_and(|next| next.len() > 3072 || !valid_secret(next) || cursor == Some(next))
    {
        return Err(upstream());
    }
    let items = rows
        .entries
        .into_iter()
        .filter_map(|row| {
            let id = row.id.filter(|id| dropbox_id(id))?;
            let folder = match row.kind.as_str() {
                "folder" => true,
                "file" => false,
                _ => return None,
            };
            Some(Item {
                id,
                name: row.name,
                folder,
                size: row.size,
            })
        })
        .collect();
    Ok(Page { items, next })
}

async fn pan_list(token: &Access, parent: &str, cursor: Option<&str>) -> Result<Page, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        file_id: u64,
        filename: String,
        #[serde(rename = "type")]
        kind: u8,
        size: Option<u64>,
        #[serde(default)]
        trashed: u8,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entries {
        file_list: Option<Vec<Entry>>,
        last_file_id: i64,
    }
    if !pan_id(parent) || cursor.is_some_and(|value| !pan_id(value)) {
        return Err(unavailable());
    }
    let mut request = pan(Method::GET, "/api/v2/file/list")?
        .bearer_auth(&token.token)
        .query(&[("parentFileId", parent), ("limit", "100"), ("trashed", "0")]);
    if let Some(cursor) = cursor {
        request = request.query(&[("lastFileId", cursor)]);
    }
    let rows: Entries = pan_decode(request).await?;
    let raw = rows.file_list.unwrap_or_default();
    let next = (rows.last_file_id >= 0).then(|| rows.last_file_id.to_string());
    if rows.last_file_id < -1
        || raw.len() > PAGE as usize
        || next
            .as_deref()
            .is_some_and(|next| raw.is_empty() || cursor == Some(next))
    {
        return Err(upstream());
    }
    let items = raw
        .into_iter()
        .filter_map(|row| {
            (row.trashed == 0 && row.kind <= 1 && row.file_id > 0).then(|| Item {
                id: row.file_id.to_string(),
                name: row.filename,
                folder: row.kind == 1,
                size: row.size,
            })
        })
        .collect();
    Ok(Page { items, next })
}

pub(super) async fn list(
    provider: Provider,
    token: &Access,
    parent: &str,
    cursor: Option<&str>,
) -> Result<Page, Error> {
    match provider {
        Provider::Dropbox => dropbox_list(token, parent, cursor).await,
        Provider::Pan123 => pan_list(token, parent, cursor).await,
    }
}

fn public_address(ip: IpAddr) -> bool {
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

struct PublicDns;
impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|address| public_address(address.ip()))
                .collect::<Vec<_>>();
            if addresses.is_empty() {
                return Err("No public cloud drive address".into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

fn public_download(url: &Url) -> bool {
    // Only the authenticated provider can supply a target. Validate each destination independently.
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && !url.authority().contains('@')
        && url.fragment().is_none()
        && url.as_str().len() <= 8192
        && url.domain().is_some_and(|domain| {
            let domain = domain.trim_end_matches('.');
            domain.contains('.')
                && ![".localhost", ".local", ".internal", ".lan", ".arpa"]
                    .iter()
                    .any(|suffix| domain.ends_with(suffix))
        })
}

fn pan_download(address: &str) -> Result<RequestBuilder, Error> {
    let url = Url::parse(address).map_err(|_| upstream())?;
    #[cfg(test)]
    if FIXTURE
        .try_with(|fixture| url.origin() == fixture.origin() && url.path() == "/pan-media")
        .unwrap_or(false)
    {
        return Ok(fixture_client()?.get(url));
    }
    if !public_download(&url) {
        return Err(upstream());
    }
    static MEDIA: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| {
        http()
            .https_only(true)
            .dns_resolver(Arc::new(PublicDns))
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 || !public_download(attempt.url()) {
                    attempt.error("Unsupported cloud drive redirect")
                } else {
                    attempt.follow()
                }
            }))
            .build()
    });
    Ok(MEDIA.as_ref().map_err(|_| upstream())?.get(url))
}

pub(super) async fn open(
    provider: Provider,
    token: &Access,
    id: &str,
    headers: &HeaderMap,
) -> Result<Response, Error> {
    let request = match provider {
        Provider::Dropbox => {
            if !dropbox_id(id) {
                return Err(unavailable());
            }
            request(Method::GET, DROPBOX_CONTENT, "/2/files/download")?
                .bearer_auth(&token.token)
                .header("Dropbox-API-Arg", json!({"path":id}).to_string())
        }
        Provider::Pan123 => {
            if !pan_id(id) {
                return Err(unavailable());
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Download {
                download_url: String,
            }
            let value: Download = pan_decode(
                pan(Method::GET, "/api/v1/file/download_info")?
                    .bearer_auth(&token.token)
                    .query(&[("fileId", id)]),
            )
            .await?;
            pan_download(&value.download_url)?
        }
    };
    let response =
        transport::with_range_headers(request.header(header::ACCEPT_ENCODING, "identity"), headers)
            .send()
            .await
            .map_err(request_error)?;
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        return Ok(response);
    }
    if !matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT
    ) {
        // Pan123 download URLs authorize a single file independently of the account token.
        return Err(match provider {
            Provider::Dropbox => status_error(response.status()),
            Provider::Pan123 => upstream(),
        });
    }
    if let Some(raw) = response.headers().get(header::CONTENT_TYPE) {
        let mime = raw
            .to_str()
            .map_err(|_| upstream())?
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if !mime.starts_with("video/")
            && !matches!(
                mime.as_str(),
                "application/octet-stream"
                    | "binary/octet-stream"
                    | "application/mp4"
                    | "application/x-matroska"
            )
        {
            return Err(upstream());
        }
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_local_and_non_https_downloads() {
        for address in [
            "http://media.example.com/film",
            "https://127.0.0.1/film",
            "https://[::ffff:127.0.0.1]/film",
            "https://user@media.example.com/film",
            "https://media.example.com:444/film",
            "https://local.lan/film",
        ] {
            assert!(!public_download(&Url::parse(address).unwrap()), "{address}");
        }
        assert!(public_download(
            &Url::parse("https://media.example.com/film?signature=example").unwrap()
        ));
        for address in [
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.168.1.1",
            "::ffff:127.0.0.1",
            "::1",
            "fc00::42",
        ] {
            assert!(!public_address(address.parse().unwrap()), "{address}");
        }
    }
}
