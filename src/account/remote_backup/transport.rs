use super::{
    store::{Config, Kind},
    *,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use reqwest::{
    Client, Method, Response,
    header::{HeaderMap, HeaderValue},
};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::LazyLock};
use url::Url;

const SAFE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
static CLIENT: LazyLock<std::result::Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(40))
        .no_gzip()
        .no_brotli()
        .build()
});
fn failure(category: &'static str) -> Error {
    Error(
        if category == "timeout" {
            StatusCode::GATEWAY_TIMEOUT
        } else {
            StatusCode::BAD_GATEWAY
        },
        category.into(),
    )
}
fn io(e: reqwest::Error) -> Error {
    failure(if e.is_timeout() { "timeout" } else { "network" })
}
fn encode(input: &str) -> String {
    utf8_percent_encode(input, SAFE).to_string()
}
fn mac(key: &[u8], s: &str) -> Vec<u8> {
    let mut h = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts arbitrary key size");
    h.update(s.as_bytes());
    h.finalize().into_bytes().to_vec()
}
fn path(config: &Config, object: Option<&str>, bucket_only: bool) -> Result<Url> {
    let mut url = Url::parse(&config.endpoint).map_err(|_| failure("protocol"))?;
    {
        let mut p = url.path_segments_mut().map_err(|_| failure("protocol"))?;
        p.pop_if_empty();
        if config.kind == Kind::S3 {
            p.push(&config.bucket);
        }
        if !bucket_only {
            for bit in config.path.split('/').filter(|x| !x.is_empty()) {
                p.push(bit);
            }
            p.push(object.unwrap_or(""));
        }
    }
    Ok(url)
}
fn header(headers: &mut HeaderMap, name: &'static str, value: &str) -> Result<()> {
    headers.insert(
        name,
        HeaderValue::from_str(value).map_err(|_| failure("protocol"))?,
    );
    Ok(())
}
fn sign(
    cfg: &Config,
    url: &Url,
    method: &Method,
    body: &[u8],
    headers: &mut HeaderMap,
) -> Result<()> {
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let date = &stamp[..8];
    let hash = format!("{:x}", Sha256::digest(body));
    header(
        headers,
        "host",
        &url[url::Position::BeforeHost..url::Position::AfterPort],
    )?;
    header(headers, "x-amz-date", &stamp)?;
    header(headers, "x-amz-content-sha256", &hash)?;
    let mut names: Vec<_> = headers.keys().map(|h| h.as_str()).collect();
    names.sort_unstable();
    let signed = names.join(";");
    let mut lines = String::new();
    for n in names {
        lines.push_str(n);
        lines.push(':');
        lines.push_str(headers[n].to_str().map_err(|_| failure("protocol"))?.trim());
        lines.push('\n');
    }
    let uri = url
        .path()
        .split('/')
        .map(|part| {
            percent_decode_str(part)
                .decode_utf8()
                .map(|s| encode(&s))
                .map_err(|_| failure("protocol"))
        })
        .collect::<Result<Vec<_>>>()?
        .join("/");
    let mut query = url
        .query_pairs()
        .map(|(k, v)| (encode(&k), encode(&v)))
        .collect::<Vec<_>>();
    query.sort();
    let query = query
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical = format!("{method}\n{uri}\n{query}\n{lines}\n{signed}\n{hash}");
    let scope = format!("{date}/{}/s3/aws4_request", cfg.region);
    let string = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{:x}",
        Sha256::digest(canonical)
    );
    let day = mac(format!("AWS4{}", cfg.secret_access_key).as_bytes(), date);
    let region = mac(&day, &cfg.region);
    let service = mac(&region, "s3");
    let key = mac(&service, "aws4_request");
    let signature = mac(&key, &string)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    header(
        headers,
        "authorization",
        &format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
            cfg.access_key_id
        ),
    )
}
async fn request(
    s: &AppState,
    cfg: &Config,
    method: Method,
    url: Url,
    mut headers: HeaderMap,
    body: Vec<u8>,
) -> Result<Response> {
    access(s).await?;
    if cfg.kind == Kind::S3 {
        sign(cfg, &url, &method, &body, &mut headers)?;
    }
    let mut req = CLIENT
        .as_ref()
        .map_err(|_| failure("network"))?
        .request(method, url)
        .headers(headers);
    if cfg.kind == Kind::Webdav && !cfg.username.is_empty() {
        req = req.basic_auth(&cfg.username, Some(&cfg.password));
    }
    if !body.is_empty() {
        req = req.body(body);
    }
    let response = req.send().await.map_err(io)?;
    match response.status().as_u16() {
        200..=299 => Ok(response),
        401 | 403 => Err(failure("authentication")),
        404 | 409 => Err(failure("directory")),
        412 => Err(conflict()),
        408 | 504 => Err(failure("timeout")),
        500..=599 => Err(failure("network")),
        _ => Err(failure("protocol")),
    }
}
async fn read_body(mut r: Response, limit: usize) -> Result<Vec<u8>> {
    if r.content_length().is_some_and(|n| n > limit as u64) {
        return Err(failure("protocol"));
    }
    let mut data = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(io)? {
        if chunk.len() > limit - data.len() {
            return Err(failure("protocol"));
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Object {
    pub name: String,
    pub size: u64,
    pub etag: String,
    #[serde(default)]
    pub modified: String,
}
fn valid_name(s: &str) -> bool {
    let Some(stem) = s.strip_prefix("lune-").and_then(|v| v.strip_suffix(".dat")) else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 140
        && stem
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|v| v.is_ascii_hexdigit()))
}
fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}
fn text<'a>(node: roxmltree::Node<'a, '_>, key: &str) -> &'a str {
    child(node, key).and_then(|v| v.text()).unwrap_or("")
}
fn object(name: &str, size: &str, tag: &str, modified: &str) -> Option<Object> {
    let size = size.parse().ok()?;
    if !valid_name(name) || tag.len() > 512 || modified.len() > 128 {
        return None;
    }
    Some(Object {
        name: name.into(),
        size,
        etag: tag.to_owned(),
        modified: modified.to_owned(),
    })
}
fn doc(b: &[u8]) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        std::str::from_utf8(b).map_err(|_| failure("protocol"))?,
        roxmltree::ParsingOptions {
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .map_err(|_| failure("protocol"))
}
fn verb(name: &'static [u8]) -> Method {
    Method::from_bytes(name).expect("fixed HTTP method")
}
async fn dav_list(s: &AppState, c: &Config, probe: bool) -> Result<Vec<Object>> {
    let base = path(c, None, false)?;
    let mut h = HeaderMap::new();
    header(&mut h, "depth", if probe { "0" } else { "1" })?;
    header(&mut h, "content-type", "application/xml")?;
    let xml=b"<D:propfind xmlns:D=\"DAV:\"><D:prop><D:resourcetype/><D:getcontentlength/><D:getetag/><D:getlastmodified/></D:prop></D:propfind>";
    let resp = request(s, c, verb(b"PROPFIND"), base.clone(), h, xml.to_vec()).await?;
    if resp.status().as_u16() != 207 {
        return Err(failure("protocol"));
    }
    let body = read_body(resp, 4 * 1024 * 1024).await?;
    let xml = doc(&body)?;
    let root = xml.root_element();
    if !root.has_tag_name(("DAV:", "multistatus")) {
        return Err(failure("protocol"));
    }
    let mut output = Vec::new();
    let mut collection = false;
    for row in root
        .children()
        .filter(|n| n.has_tag_name(("DAV:", "response")))
    {
        let raw = text(row, "href");
        if raw.is_empty() {
            continue;
        }
        let Ok(u) = base.join(raw) else { continue };
        if base.origin() != u.origin() || u.query().is_some() || u.fragment().is_some() {
            continue;
        }
        for propstat in row.children().filter(|n| {
            n.has_tag_name(("DAV:", "propstat"))
                && text(*n, "status").split_whitespace().nth(1) == Some("200")
        }) {
            let Some(p) = child(propstat, "prop") else {
                continue;
            };
            let dir = child(p, "resourcetype")
                .and_then(|n| child(n, "collection"))
                .is_some();
            if u.path().trim_end_matches('/') == base.path().trim_end_matches('/') {
                collection |= dir;
                continue;
            }
            if !dir
                && let Some(name) = u.path().strip_prefix(base.path())
                && let Some(row) = object(
                    name,
                    text(p, "getcontentlength"),
                    text(p, "getetag"),
                    text(p, "getlastmodified"),
                )
            {
                output.push(row);
            }
        }
    }
    if !collection {
        return Err(failure("directory"));
    }
    Ok(output)
}
async fn s3_list(s: &AppState, c: &Config, probe: bool) -> Result<Vec<Object>> {
    let prefix = if c.path.is_empty() {
        String::new()
    } else {
        format!("{}/", c.path)
    };
    let mut token = String::new();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for _ in 0..16 {
        let mut url = path(c, None, true)?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("list-type", "2")
                .append_pair("delimiter", "/")
                .append_pair("max-keys", if probe { "1" } else { "250" })
                .append_pair("prefix", &prefix);
            if !token.is_empty() {
                q.append_pair("continuation-token", &token);
            }
        }
        let body = read_body(
            request(s, c, Method::GET, url, HeaderMap::new(), Vec::new()).await?,
            2 * 1024 * 1024,
        )
        .await?;
        let xml = doc(&body)?;
        let root = xml.root_element();
        if root.tag_name().name() != "ListBucketResult" {
            return Err(failure("protocol"));
        }
        for row in root.children().filter(|n| n.has_tag_name("Contents")) {
            if let Some(name) = text(row, "Key").strip_prefix(&prefix)
                && let Some(mut obj) = object(
                    name,
                    text(row, "Size"),
                    text(row, "ETag"),
                    text(row, "LastModified"),
                )
            {
                // Some compatible servers return the opaque ETag without its HTTP quotes in XML.
                if !obj.etag.is_empty()
                    && obj
                        .etag
                        .bytes()
                        .all(|b| (0x21..=0x7e).contains(&b) && b != b'"')
                    && !obj.etag.starts_with("W/")
                {
                    obj.etag = format!("\"{}\"", obj.etag);
                }
                out.push(obj);
            }
        }
        if probe || text(root, "IsTruncated") == "false" {
            return Ok(out);
        }
        token = text(root, "NextContinuationToken").to_owned();
        if token.is_empty() || token.len() > 8192 || !seen.insert(token.clone()) {
            return Err(failure("protocol"));
        }
    }
    Err(failure("protocol"))
}
pub(super) async fn list(s: &AppState, c: &Config, probe: bool) -> Result<Vec<Object>> {
    let mut objects = match c.kind {
        Kind::Webdav => dav_list(s, c, probe).await?,
        Kind::S3 => s3_list(s, c, probe).await?,
    };
    if objects.len() > 4096 {
        return Err(failure("protocol"));
    }
    objects.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(objects)
}
pub(super) async fn upload(s: &AppState, job: &Target, name: &str, body: Vec<u8>) -> Result<()> {
    let c = &job.config;
    authorize_upload(s, job).await?;
    let url = path(c, Some(name), false)?;
    let mut h = HeaderMap::new();
    header(&mut h, "if-none-match", "*")?;
    header(&mut h, "content-type", "application/octet-stream")?;
    match c.kind {
        Kind::S3 => {
            request(s, c, Method::PUT, url, h, body).await?;
        }
        Kind::Webdav => {
            let stage = path(c, Some(&format!(".{name}.part")), false)?;
            request(s, c, Method::PUT, stage.clone(), h, body).await?;
            let mut h = HeaderMap::new();
            header(&mut h, "destination", url.as_str())?;
            header(&mut h, "overwrite", "F")?;
            authorize_upload(s, job).await?;
            request(s, c, verb(b"MOVE"), stage, h, Vec::new()).await?;
        }
    }
    Ok(())
}
pub(super) async fn download(s: &AppState, c: &Config, chosen: &Object) -> Result<Vec<u8>> {
    if !valid_name(&chosen.name) || !(64..=super::backup::LIMIT as u64).contains(&chosen.size) {
        return Err(Error::bad("Invalid backup object"));
    }
    let listed = list(s, c, false).await?;
    let Some(obj) = listed
        .iter()
        .find(|o| o.name == chosen.name && o.size == chosen.size && o.etag == chosen.etag)
    else {
        return Err(conflict());
    };
    let digest = obj
        .name
        .strip_suffix(".dat")
        .and_then(|s| s.rsplit('-').next())
        .filter(|v| v.len() == 64);
    let mut h = HeaderMap::new();
    if obj.etag.starts_with('"') && obj.etag.ends_with('"') {
        header(&mut h, "if-match", &obj.etag)?;
    } else if digest.is_none() {
        return Err(Error::bad("Backup object has no strong version identifier"));
    }
    let response = request(
        s,
        c,
        Method::GET,
        path(c, Some(&obj.name), false)?,
        h,
        Vec::new(),
    )
    .await?;
    if response.status() != StatusCode::OK {
        return Err(failure("protocol"));
    }
    let returned_tag = response.headers().get("etag").and_then(|v| v.to_str().ok());
    if digest.is_none() && returned_tag != Some(obj.etag.as_str())
        || returned_tag.is_some_and(|etag| !obj.etag.is_empty() && etag != obj.etag)
    {
        return Err(conflict());
    }
    let bytes = read_body(response, obj.size as usize).await?;
    if bytes.len() != obj.size as usize {
        return Err(failure("protocol"));
    }
    if let Some(digest) = digest
        && format!("{:x}", Sha256::digest(&bytes)) != digest
    {
        return Err(Error::bad("Backup checksum mismatch"));
    }
    Ok(bytes)
}
