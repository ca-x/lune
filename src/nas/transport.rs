//! Read-only transports. Indexed paths never come from a media HTTP request.
use super::{Result, index::Source};
use crate::Error;
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, Method, StatusCode, header},
    response::Response,
};
use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use reqwest::Client;
use std::{
    io,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use url::Url;

mod smb;

const IO_WAIT: Duration = Duration::from_secs(20);
const MAX_ENTRIES: usize = 10_000;
const XML_LIMIT: usize = 4 * 1024 * 1024;
const PROPS: &str = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>"#;
static CLIENT: LazyLock<std::result::Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(IO_WAIT)
        .build()
});

pub(super) struct Entry {
    pub path: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: String,
}
fn upstream() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "NAS did not return a usable response".into(),
    )
}
fn timeout() -> Error {
    Error(StatusCode::GATEWAY_TIMEOUT, "NAS request timed out".into())
}
fn missing() -> Error {
    Error(
        StatusCode::NOT_FOUND,
        "NAS file or directory not found".into(),
    )
}
fn overflow() -> Error {
    Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "NAS directory exceeds the scan limit".into(),
    )
}
fn remote_error(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        timeout()
    } else {
        upstream()
    }
}
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 255
        && !s.contains(['/', '\\'])
        && !s.chars().any(char::is_control)
}
fn relative(s: &str) -> bool {
    s.len() <= 4096 && s.split('/').all(valid_name)
}
// URL parsers normalize dot segments before exposing the path. Check the original
// spelling first, then percent-decode each remaining segment exactly once in parts().
fn safe_reference(raw: &str) -> bool {
    !raw.contains('\\')
        && !raw.chars().any(char::is_control)
        && !raw.split('/').any(|s| {
            [".", "..", "%2e", ".%2e", "%2e.", "%2e%2e"]
                .iter()
                .any(|dot| s.eq_ignore_ascii_case(dot))
        })
}
fn parts(url: &Url) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for raw in url
        .path()
        .strip_prefix('/')?
        .trim_end_matches('/')
        .split('/')
    {
        if raw.is_empty() && url.path() == "/" {
            continue;
        }
        let part = percent_decode_str(raw).decode_utf8().ok()?;
        if !valid_name(&part) {
            return None;
        }
        out.push(part.into_owned());
    }
    Some(out)
}
pub(super) fn dav_base(address: &str) -> Result<Url> {
    let invalid = || Error::bad("Invalid NAS WebDAV address");
    if !safe_reference(address) {
        return Err(invalid());
    }
    let mut url = Url::parse(address).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || address.contains('\\')
        || address.chars().any(char::is_control)
        || parts(&url).is_none()
    {
        return Err(invalid());
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut().map_err(|_| invalid())?.push("");
    }
    Ok(url)
}
pub(super) fn same_credentials(old: &Source, new: &Source) -> Result<bool> {
    if old.kind != new.kind || old.username != new.username {
        return Ok(false);
    }
    match new.kind.as_str() {
        "webdav" => Ok(dav_base(&old.address)?.origin() == dav_base(&new.address)?.origin()),
        "smb" => {
            Ok(smb::Target::parse(&old.address)?.same_share(&smb::Target::parse(&new.address)?))
        }
        _ => Ok(false),
    }
}
pub(super) fn validate(src: &Source) -> Result<()> {
    if src.name.trim().is_empty()
        || src.name.chars().count() > 128
        || src.name.chars().any(char::is_control)
        || src.address.len() > 4096
        || src.username.len() > 512
        || src.password.len() > 4096
    {
        return Err(Error::bad("Invalid NAS source"));
    }
    match src.kind.as_str() {
        "mount"
            if (src.address == "." || relative(&src.address))
                && src.username.is_empty()
                && src.password.is_empty() =>
        {
            Ok(())
        }
        "smb" if src.username.trim().is_empty() => {
            Err(Error::bad("Enter a NAS username for SMB access"))
        }
        "smb" if !src.username.chars().any(char::is_control) => {
            smb::Target::parse(&src.address).map(|_| ())
        }
        "webdav"
            if !src.username.contains(':')
                && !src.username.chars().any(char::is_control)
                && (!src.username.is_empty() || src.password.is_empty()) =>
        {
            dav_base(&src.address).map(|_| ())
        }
        _ => Err(Error::bad(
            "Invalid NAS source type, relative directory or credentials",
        )),
    }
}
fn dav_url(src: &Source, path: &str, dir: bool) -> Result<Url> {
    let mut url = dav_base(&src.address)?;
    if !path.is_empty() {
        if !relative(path) {
            return Err(missing());
        }
        let mut segments = url.path_segments_mut().map_err(|_| missing())?;
        segments.pop_if_empty().extend(path.split('/'));
        if dir {
            segments.push("");
        }
    }
    Ok(url)
}
fn dav_request(src: &Source, method: Method, url: Url) -> Result<reqwest::RequestBuilder> {
    let mut request = CLIENT
        .as_ref()
        .map_err(|_| upstream())?
        .request(method, url)
        .header(header::ACCEPT_ENCODING, "identity");
    if !src.username.is_empty() {
        request = request.basic_auth(&src.username, Some(&src.password));
    }
    Ok(request)
}
fn check_status(status: StatusCode) -> Error {
    match status {
        StatusCode::NOT_FOUND => missing(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error(
            StatusCode::BAD_GATEWAY,
            "NAS rejected the configured credentials or directory".into(),
        ),
        _ => upstream(),
    }
}
async fn dav_dir(src: &Source, parent: &str, depth: &str) -> Result<Vec<Entry>> {
    let url = dav_url(src, parent, true)?;
    let mut response = dav_request(
        src,
        Method::from_bytes(b"PROPFIND").expect("DAV method"),
        url.clone(),
    )?
    .header("Depth", depth)
    .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
    .body(PROPS)
    .timeout(IO_WAIT)
    .send()
    .await
    .map_err(remote_error)?;
    if response.status() != StatusCode::MULTI_STATUS {
        return Err(check_status(response.status()));
    }
    if response
        .content_length()
        .is_some_and(|size| size > XML_LIMIT as u64)
    {
        return Err(overflow());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(remote_error)? {
        if chunk.len() > XML_LIMIT - bytes.len() {
            return Err(overflow());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_dir(&url, parent, &bytes)
}
fn dav_child<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<roxmltree::Node<'a, 'a>> {
    node.children()
        .find(|node| node.has_tag_name(("DAV:", name)))
}
fn dav_text<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    dav_child(node, name)?.text().map(str::trim)
}
fn ok_status(line: &str) -> bool {
    line.split_ascii_whitespace()
        .nth(1)
        .is_some_and(|code| code.starts_with('2'))
}
fn parse_dir(url: &Url, parent: &str, bytes: &[u8]) -> Result<Vec<Entry>> {
    let doc = roxmltree::Document::parse_with_options(
        std::str::from_utf8(bytes).map_err(|_| upstream())?,
        roxmltree::ParsingOptions {
            nodes_limit: 180_000,
            ..Default::default()
        },
    )
    .map_err(|_| upstream())?;
    if !doc.root_element().has_tag_name(("DAV:", "multistatus")) {
        return Err(upstream());
    }
    let prefix = parts(url).ok_or_else(upstream)?;
    let mut own_dir = false;
    let mut entries = Vec::new();
    for row in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name(("DAV:", "response")))
    {
        let href = dav_text(row, "href").ok_or_else(upstream)?;
        if !safe_reference(href) {
            continue;
        }
        let member = url.join(href).map_err(|_| upstream())?;
        if member.origin() != url.origin()
            || !member.username().is_empty()
            || member.password().is_some()
            || member.query().is_some()
            || member.fragment().is_some()
        {
            continue;
        }
        let Some(path) = parts(&member) else {
            continue;
        };
        let Some(tail) = path.strip_prefix(prefix.as_slice()) else {
            continue;
        };
        if tail.len() > 1 {
            continue;
        }
        if dav_text(row, "status").is_some_and(|line| !ok_status(line)) {
            return Err(upstream());
        }
        let prop = row
            .children()
            .filter(|n| {
                n.has_tag_name(("DAV:", "propstat"))
                    && dav_text(*n, "status").is_some_and(ok_status)
            })
            .filter_map(|n| dav_child(n, "prop"))
            .find(|n| dav_child(*n, "resourcetype").is_some())
            .ok_or_else(upstream)?;
        let ty = dav_child(prop, "resourcetype").ok_or_else(upstream)?;
        let is_dir = dav_child(ty, "collection").is_some();
        if tail.is_empty() {
            own_dir = is_dir;
            continue;
        }
        if entries.len() >= MAX_ENTRIES {
            return Err(overflow());
        }
        if dav_child(ty, "redirectref").is_some() {
            continue;
        }
        let name = &tail[0];
        entries.push(Entry {
            path: if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            },
            is_dir,
            size: dav_text(prop, "getcontentlength")
                .and_then(|n| n.parse::<i64>().ok())
                .unwrap_or(-1)
                .max(-1),
            modified: dav_text(prop, "getetag")
                .or_else(|| dav_text(prop, "getlastmodified"))
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        });
    }
    if !own_dir {
        return Err(upstream());
    }
    Ok(entries)
}

#[cfg(unix)]
mod mount {
    use super::*;
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
    use std::{
        fs::File,
        os::fd::OwnedFd,
        path::{Component, Path},
        sync::Arc,
    };
    use tokio::sync::Semaphore;
    static WORK: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(12)));
    pub(super) async fn blocking<T: Send + 'static>(
        job: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = WORK.clone().try_acquire_owned().map_err(|_| {
            Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "NAS storage is busy".into(),
            )
        })?;
        tokio::time::timeout(
            IO_WAIT,
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                job()
            }),
        )
        .await
        .map_err(|_| timeout())?
        .map_err(|_| upstream())?
    }
    fn flags() -> OFlags {
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK
    }
    fn dir_at(fd: &OwnedFd, name: &std::ffi::OsStr) -> Result<OwnedFd> {
        openat(fd, name, flags() | OFlags::DIRECTORY, Mode::empty()).map_err(|_| missing())
    }
    fn open_path(src_dir: &str, relative_path: &str, dir: bool) -> Result<OwnedFd> {
        let root = std::env::var_os("LUNE_NAS_ROOT")
            .filter(|p| !p.is_empty())
            .ok_or_else(|| {
                Error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "NAS mount root is not configured".into(),
                )
            })?;
        let root = Path::new(&root);
        if !root.is_absolute() || root.parent().is_none() {
            return Err(Error::bad("Set an absolute NAS share directory"));
        }
        let mut fd =
            open("/", flags() | OFlags::DIRECTORY, Mode::empty()).map_err(|_| missing())?;
        for c in root.components() {
            match c {
                Component::RootDir => {}
                Component::Normal(p) => fd = dir_at(&fd, p)?,
                _ => return Err(Error::bad("Invalid NAS mount root")),
            }
        }
        if src_dir != "." {
            if !relative(src_dir) {
                return Err(missing());
            }
            for p in src_dir.split('/') {
                fd = dir_at(&fd, p.as_ref())?;
            }
        }
        if relative_path.is_empty() {
            return if dir { Ok(fd) } else { Err(missing()) };
        }
        if !relative(relative_path) {
            return Err(missing());
        }
        let mut components = relative_path.split('/').peekable();
        while let Some(p) = components.next() {
            fd = if components.peek().is_some() || dir {
                dir_at(&fd, p.as_ref())?
            } else {
                openat(&fd, p, flags(), Mode::empty()).map_err(|_| missing())?
            };
        }
        Ok(fd)
    }
    pub(super) async fn dir(src: &Source, parent: &str, inspect: bool) -> Result<Vec<Entry>> {
        let address = src.address.clone();
        let parent = parent.to_owned();
        blocking(move || {
            let fd = open_path(&address, &parent, true)?;
            let rows = Dir::read_from(&fd).map_err(|_| upstream())?;
            if !inspect {
                return Ok(Vec::new());
            }
            let mut entries = Vec::new();
            for (n, row) in rows.enumerate() {
                if n >= MAX_ENTRIES + 2 {
                    return Err(overflow());
                }
                let row = row.map_err(|_| upstream())?;
                let Ok(name) = row.file_name().to_str() else {
                    continue;
                };
                if !valid_name(name) {
                    continue;
                }
                let stat = statat(&fd, row.file_name(), AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|_| upstream())?;
                let ty = FileType::from_raw_mode(stat.st_mode);
                if !matches!(ty, FileType::RegularFile | FileType::Directory) {
                    continue;
                }
                entries.push(Entry {
                    path: if parent.is_empty() {
                        name.into()
                    } else {
                        format!("{parent}/{name}")
                    },
                    is_dir: ty == FileType::Directory,
                    size: stat.st_size.max(0),
                    modified: format!("{}:{}", stat.st_mtime, stat.st_mtime_nsec),
                });
            }
            Ok(entries)
        })
        .await
    }
    pub(super) async fn file(src: &Source, path: &str) -> Result<(tokio::fs::File, u64)> {
        let addr = src.address.clone();
        let path = path.to_string();
        let (file, size) = blocking(move || {
            let file = File::from(open_path(&addr, &path, false)?);
            let metadata = file.metadata().map_err(|_| missing())?;
            if !metadata.is_file() {
                return Err(missing());
            }
            Ok((file, metadata.len()))
        })
        .await?;
        Ok((tokio::fs::File::from_std(file), size))
    }
}
#[cfg(not(unix))]
mod mount {
    use super::*;
    fn unavailable() -> Error {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mounted NAS directories require a Unix server".into(),
        )
    }
    pub(super) async fn dir(_: &Source, _: &str, _: bool) -> Result<Vec<Entry>> {
        Err(unavailable())
    }
    pub(super) async fn file(_: &Source, _: &str) -> Result<(tokio::fs::File, u64)> {
        Err(unavailable())
    }
}
pub(super) async fn list(src: &Source, parent: &str) -> Result<Vec<Entry>> {
    validate(src)?;
    match src.kind.as_str() {
        "mount" => mount::dir(src, parent, true).await,
        "smb" => smb::dir(src, parent, true).await,
        _ => dav_dir(src, parent, "1").await,
    }
}
pub(super) async fn test(src: &Source) -> Result<()> {
    validate(src)?;
    match src.kind.as_str() {
        "mount" => mount::dir(src, "", false).await?,
        "smb" => smb::dir(src, "", false).await?,
        _ => dav_dir(src, "", "0").await?,
    };
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum ByteRange {
    From(u64, Option<u64>),
    Suffix(u64),
}
impl ByteRange {
    fn parse(raw: &str) -> Option<Self> {
        let (left, right) = raw.strip_prefix("bytes=")?.split_once('-')?;
        let number = |s: &str| {
            (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse::<u64>().ok())
                .flatten()
        };
        if left.is_empty() {
            let len = number(right)?;
            return (len > 0).then_some(Self::Suffix(len));
        }
        let start = number(left)?;
        if right.is_empty() {
            return Some(Self::From(start, None));
        }
        let end = number(right)?;
        (end >= start).then_some(Self::From(start, Some(end)))
    }
    fn bounds(self, size: u64) -> Option<(u64, u64)> {
        let last = size.checked_sub(1)?;
        match self {
            Self::From(start, end) if start < size => Some((start, end.unwrap_or(last).min(last))),
            Self::Suffix(n) => Some((size.saturating_sub(n), last)),
            _ => None,
        }
    }
}
pub(crate) fn range_header(headers: &HeaderMap) -> std::result::Result<Option<ByteRange>, ()> {
    let mut values = headers.get_all(header::RANGE).iter();
    let Some(raw) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    ByteRange::parse(raw.to_str().map_err(|_| ())?)
        .map(Some)
        .ok_or(())
}
fn media_type(path: &str) -> Result<String> {
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "mkv" => "video/x-matroska",
        "ts" | "mts" | "m2ts" => "video/mp2t",
        "m4v" => "video/mp4",
        "m4a" => "audio/mp4",
        "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "rmvb" => "video/vnd.rn-realvideo",
        "mka" => "audio/x-matroska",
        "vob" => "video/mpeg",
        "alac" => "audio/alac",
        "iso" => "application/x-iso9660-image",
        _ => mime_guess::from_path(path).first_raw().unwrap_or(""),
    };
    if !mime.starts_with("video/")
        && !mime.starts_with("audio/")
        && mime != "application/x-iso9660-image"
    {
        return Err(Error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported NAS media type".into(),
        ));
    }
    Ok(mime.into())
}
fn reply(status: StatusCode, mime: &str) -> axum::http::response::Builder {
    Response::builder()
        .status(status)
        // Keep HEAD, full responses and byte ranges on the same on-disk representation.
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "private, no-store, no-transform")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
}
pub(crate) fn unsatisfiable(size: Option<u64>) -> Result<Response> {
    let mut builder = reply(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "application/octet-stream",
    );
    if let Some(size) = size {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes */{size}"));
    }
    builder
        .header(header::CONTENT_LENGTH, 0)
        .body(Body::empty())
        .map_err(Error::internal)
}
enum OpenFile {
    Mount(tokio::fs::File),
    Smb(Arc<smb::Opened>, usize),
}
async fn seekable_media(
    file: OpenFile,
    size: u64,
    method: Method,
    headers: &HeaderMap,
    mime: &str,
) -> Result<Response> {
    let range = if headers.contains_key(header::IF_RANGE) {
        None
    } else {
        match range_header(headers) {
            Ok(range) => range,
            Err(()) => return unsatisfiable(Some(size)),
        }
    };
    let (builder, start, len) = if let Some(range) = range {
        let Some((start, end)) = range.bounds(size) else {
            return unsatisfiable(Some(size));
        };
        (
            reply(StatusCode::PARTIAL_CONTENT, mime)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}")),
            start,
            end - start + 1,
        )
    } else {
        (reply(StatusCode::OK, mime), 0, size)
    };
    let builder = builder
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len);
    if method == Method::HEAD || len == 0 {
        return builder.body(Body::empty()).map_err(Error::internal);
    }
    let mut file = match file {
        OpenFile::Smb(file, prefetch) => {
            return builder
                .body(Body::from_stream(file.read_range(start, len, prefetch)))
                .map_err(Error::internal);
        }
        OpenFile::Mount(file) => file,
    };
    if start > 0 {
        tokio::time::timeout(IO_WAIT, file.seek(io::SeekFrom::Start(start)))
            .await
            .map_err(|_| timeout())?
            .map_err(|_| upstream())?;
    }
    let stream = async_stream::try_stream! {
        let mut remaining = len;
        while remaining > 0 {
            let mut buffer = vec![0; remaining.min(64 * 1024) as usize];
            let count = tokio::time::timeout(IO_WAIT, file.read(&mut buffer)).await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            if count == 0 { Err(io::Error::from(io::ErrorKind::UnexpectedEof))?; }
            remaining -= count as u64;
            buffer.truncate(count);
            yield Bytes::from(buffer);
        }
    };
    builder
        .body(Body::from_stream(stream.map(|r: io::Result<Bytes>| r)))
        .map_err(Error::internal)
}
async fn dav_media(
    src: &Source,
    path: &str,
    method: Method,
    headers: &HeaderMap,
    mime: &str,
) -> Result<Response> {
    let Ok(range) = range_header(headers) else {
        return unsatisfiable(None);
    };
    let request = dav_request(src, method.clone(), dav_url(src, path, false)?)?;
    let response = with_range_headers(request, headers)
        .send()
        .await
        .map_err(remote_error)?;
    if !matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
    ) {
        return Err(check_status(response.status()));
    }
    remote_media_response(response, method, headers, range, mime, upstream)
}

pub(crate) fn with_range_headers(
    mut request: reqwest::RequestBuilder,
    headers: &HeaderMap,
) -> reqwest::RequestBuilder {
    for key in [header::RANGE, header::IF_RANGE] {
        if let Some(v) = headers.get(&key) {
            request = request.header(key, v);
        }
    }
    request
}

// The HTTP transport supplies the upstream status policy and maintains authorization.
pub(crate) fn remote_media_response(
    response: reqwest::Response,
    method: Method,
    headers: &HeaderMap,
    range: Option<ByteRange>,
    mime: &str,
    unavailable: fn() -> Error,
) -> Result<Response> {
    let status = response.status();
    let h = response.headers();
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return unsatisfiable(
            h.get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("bytes */"))
                .and_then(|s| s.parse().ok()),
        );
    }
    if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
        return Err(unavailable());
    }
    if h.get(header::CONTENT_ENCODING)
        .is_some_and(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(unavailable());
    }
    let mut builder = reply(status, mime);
    let mut limit = h
        .get(header::CONTENT_LENGTH)
        .map(|v| {
            v.to_str()
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(unavailable)
        })
        .transpose()?;
    if status == StatusCode::PARTIAL_CONTENT {
        let raw = h
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(unavailable)?;
        let (span, total) = raw
            .strip_prefix("bytes ")
            .and_then(|s| s.split_once('/'))
            .ok_or_else(unavailable)?;
        let (start, end) = span
            .split_once('-')
            .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)))
            .ok_or_else(unavailable)?;
        let size = total.parse::<u64>().map_err(|_| unavailable())?;
        if range.and_then(|r| r.bounds(size)) != Some((start, end))
            || limit.is_some_and(|n| n != end - start + 1)
        {
            return Err(unavailable());
        }
        limit = Some(end - start + 1);
        builder = builder
            .header(header::CONTENT_RANGE, raw)
            .header(header::ACCEPT_RANGES, "bytes");
    } else if let Some(range) = range
        && !headers.contains_key(header::IF_RANGE)
    {
        // Handle a prefix from a sequential server without downloading the remainder. Seeking
        // far into a NAS that ignores Range must not silently read through an entire movie.
        let size = limit.ok_or_else(unavailable)?;
        let Some((start, end)) = range.bounds(size) else {
            return unsatisfiable(Some(size));
        };
        if start != 0 {
            return Err(Error(
                StatusCode::BAD_GATEWAY,
                "Media server does not support seeking".into(),
            ));
        }
        limit = Some(end + 1);
        builder = builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes 0-{end}/{size}"));
    } else if h.get(header::ACCEPT_RANGES).is_some_and(|v| v == "bytes") {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }
    if let Some(n) = limit {
        builder = builder.header(header::CONTENT_LENGTH, n);
    }
    for key in [header::ETAG, header::LAST_MODIFIED] {
        if let Some(v) = h.get(&key) {
            builder = builder.header(key, v);
        }
    }
    if method == Method::HEAD {
        return builder.body(Body::empty()).map_err(Error::internal);
    }
    let mut chunks = response.bytes_stream();
    let body = async_stream::try_stream! {
        let mut remaining=limit;
        while remaining!=Some(0){
            let Some(chunk)=chunks.next().await else{if remaining.is_some(){Err(io::Error::from(io::ErrorKind::UnexpectedEof))?;}break;};
            let chunk=chunk.map_err(|_|io::Error::other("Media read interrupted"))?;
            if let Some(n)=remaining.as_mut(){let count=(*n).min(chunk.len() as u64) as usize;*n-=count as u64;yield chunk.slice(..count);}else{yield chunk;}
        }
    };
    builder
        .body(Body::from_stream(body.map(|r: io::Result<Bytes>| r)))
        .map_err(Error::internal)
}
fn validate_media(src: &Source, path: &str) -> Result<String> {
    validate(src)?;
    if !relative(path) {
        return Err(missing());
    }
    media_type(path)
}

pub(super) async fn stream(
    src: &Source,
    path: &str,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response> {
    let mime = validate_media(src, path)?;
    stream_validated(src, path, method, headers, &mime).await
}

pub(super) async fn read_poster(src: &Source, path: &str, limit: usize) -> Result<Bytes> {
    validate(src)?;
    if !relative(path) {
        return Err(missing());
    }
    let response =
        stream_validated(src, path, Method::GET, &HeaderMap::new(), "image/jpeg").await?;
    if response.status() != StatusCode::OK {
        return Err(upstream());
    }
    let image = axum::body::to_bytes(response.into_body(), limit)
        .await
        .map_err(|_| upstream())?;
    if !image.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(upstream());
    }
    Ok(image)
}

async fn stream_validated(
    src: &Source,
    path: &str,
    method: Method,
    headers: &HeaderMap,
    mime: &str,
) -> Result<Response> {
    match src.kind.as_str() {
        "smb" => {
            let (file, size) = smb::file(src, path).await?;
            seekable_media(
                OpenFile::Smb(Arc::new(file), 1),
                size,
                method,
                headers,
                mime,
            )
            .await
        }
        "mount" => {
            let (file, size) = mount::file(src, path).await?;
            seekable_media(OpenFile::Mount(file), size, method, headers, mime).await
        }
        _ => dav_media(src, path, method, headers, mime).await,
    }
}

/// FFmpeg reopens the HTTP input when seeking. Retain a single authenticated SMB file
/// handle per process so those requests can read their offsets without reconnecting.
pub(super) struct TranscodeInput {
    source: Source,
    path: String,
    mime: String,
    smb_file: Option<(Arc<smb::Opened>, u64)>,
}

impl TranscodeInput {
    pub(super) async fn open(source: Source, path: String) -> Result<Self> {
        let mime = validate_media(&source, &path)?;
        let smb_file = if source.kind == "smb" {
            let (file, size) = smb::file(&source, &path).await?;
            Some((Arc::new(file), size))
        } else {
            None
        };
        Ok(Self {
            source,
            path,
            mime,
            smb_file,
        })
    }

    pub(super) async fn stream(&self, method: Method, headers: &HeaderMap) -> Result<Response> {
        if let Some((file, size)) = &self.smb_file {
            seekable_media(
                // Keep several small, ordered reads in flight while FFmpeg reads container headers.
                OpenFile::Smb(file.clone(), 4),
                *size,
                method,
                headers,
                &self.mime,
            )
            .await
        } else {
            stream(&self.source, &self.path, method, headers).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn remote() -> Source {
        Source {
            id: "source".into(),
            name: "Library".into(),
            kind: "webdav".into(),
            address: "https://nas.example/media/".into(),
            username: String::new(),
            password: String::new(),
        }
    }
    fn row(href: &str, collection: bool) -> String {
        let ty = if collection { "<d:collection/>" } else { "" };
        format!(
            "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>{ty}</d:resourcetype><d:getcontentlength>42</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        )
    }
    #[test]
    fn dav_members_round_trip_unicode_spaces_literal_plus_and_literal_percent() {
        let src = remote();
        let base = dav_url(&src, "", true).unwrap();
        let mut rows = row("/media/", true);
        for href in [
            "/media/%E6%9C%88%E7%99%BD%20A+%2BB.mp4",
            "clip%252Fpart.mp4",
            "https://nas.example/media/C%23%3F.mp4",
        ] {
            rows += &row(href, false);
        }
        let xml = format!("<d:multistatus xmlns:d='DAV:'>{rows}</d:multistatus>");
        let entries = parse_dir(&base, "", xml.as_bytes()).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(names, ["月白 A++B.mp4", "clip%2Fpart.mp4", "C#?.mp4"]);
        for e in entries {
            let url = dav_url(&src, &e.path, false).unwrap();
            assert_eq!(parts(&url).unwrap(), ["media", e.path.as_str()]);
        }
        assert_eq!(
            dav_url(&src, "clip%2Fpart.mp4", false).unwrap().path(),
            "/media/clip%252Fpart.mp4"
        );
    }
    #[test]
    fn only_immediate_members_of_the_same_dav_origin_and_collection_are_indexed() {
        let base = dav_url(&remote(), "", true).unwrap();
        let mut rows = row("/media/", true);
        for href in [
            "/media/ok.mp4",
            "/media-old/sibling.mp4",
            "https://other.example/media/foreign.mp4",
            "/media/sub/nested.mp4",
            "/media/%2F.mp4",
            "/media/a%5Cb.mp4",
            "/media/a%00b.mp4",
            "/media/sub/%2e%2e/other.mp4",
        ] {
            rows += &row(href, false);
        }
        let xml = format!("<d:multistatus xmlns:d='DAV:'>{rows}</d:multistatus>");
        let entries = parse_dir(&base, "", xml.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "ok.mp4");
    }
    #[test]
    fn single_ranges_include_prefix_suffix_and_final_byte() {
        for (s, want) in [
            ("bytes=0-0", Some((0, 0))),
            ("bytes=7-", Some((7, 9))),
            ("bytes=-3", Some((7, 9))),
            ("bytes=2-99", Some((2, 9))),
            ("bytes=10-", None),
            ("bytes=-0", None),
            ("bytes=2-1", None),
            ("bytes=0-2,5-7", None),
        ] {
            assert_eq!(ByteRange::parse(s).and_then(|r| r.bounds(10)), want);
        }
        assert!(ByteRange::Suffix(1).bounds(0).is_none());
    }
}
