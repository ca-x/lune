//! Browser writes and WebSocket upgrades must originate at this installation.
use axum::{
    extract::Request,
    http::{HeaderMap, Method, header, uri::Authority},
    middleware::Next,
    response::Response,
};
use url::{Origin, Url};

use crate::Error;

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ()> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .map(|value| value.to_str())
        .transpose()
        .map_err(|_| ())?;
    if values.next().is_some() {
        return Err(());
    }
    Ok(value)
}

fn web_url(raw: &str) -> Result<Url, ()> {
    let url = Url::parse(raw).map_err(|_| ())?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() || url.authority().contains('@')
    {
        return Err(());
    }
    Ok(url)
}

fn destination(
    headers: &HeaderMap,
    authority: Option<&Authority>,
    configured: Option<&str>,
) -> Result<Origin, ()> {
    if let Some(base) = configured.filter(|s| !s.is_empty()) {
        return Ok(web_url(base)?.origin());
    }
    let host = single(headers, header::HOST.as_str())?
        .or_else(|| authority.map(Authority::as_str))
        .ok_or(())?;
    let host: Authority = host.parse().map_err(|_| ())?;
    let scheme = single(headers, "x-forwarded-proto")?.unwrap_or("http");
    if !matches!(scheme, "http" | "https") {
        return Err(());
    }
    Ok(web_url(&format!("{scheme}://{host}"))?.origin())
}

fn valid(
    headers: &HeaderMap,
    authority: Option<&Authority>,
    configured: Option<&str>,
    websocket: bool,
) -> Result<bool, ()> {
    let site = single(headers, "sec-fetch-site")?;
    if site.is_some_and(|s| s != "same-origin") {
        return Ok(false);
    }
    if let Some(raw) = single(headers, header::ORIGIN.as_str())? {
        let origin = web_url(raw)?.origin();
        return Ok(origin.ascii_serialization() == raw
            && origin == destination(headers, authority, configured)?);
    }
    if websocket {
        return Ok(false);
    }
    if let Some(referer) = single(headers, header::REFERER.as_str())? {
        return Ok(web_url(referer)?.origin() == destination(headers, authority, configured)?);
    }
    // Fetch Metadata can assert same-origin even if a browser omits its Origin header.
    // Native device clients, CLI clients and webhook deliveries do not send browser headers.
    Ok(site == Some("same-origin")
        || !headers
            .keys()
            .any(|key| key.as_str().starts_with("sec-fetch-")))
}

pub(crate) fn websocket(headers: &HeaderMap, configured: Option<&str>) -> bool {
    valid(headers, None, configured, true).unwrap_or(false)
}

pub(crate) async fn protect(request: Request, next: Next) -> Result<Response, Error> {
    if !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        let site = std::env::var("SITE_BASE").ok();
        if !valid(
            request.headers(),
            request.uri().authority(),
            site.as_deref(),
            false,
        )
        .unwrap_or(false)
        {
            return Err(Error::forbidden());
        }
    }
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_writes_and_non_browser_clients_use_the_same_api() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "test.example".parse().unwrap());
        let allowed =
            |h: &HeaderMap| valid(h, None, Some("https://test.example"), false) == Ok(true);
        assert!(allowed(&headers));
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(allowed(&headers));
        headers.insert(
            header::REFERER,
            "https://test.example/library".parse().unwrap(),
        );
        assert!(allowed(&headers));
        headers.insert(header::ORIGIN, "https://test.example".parse().unwrap());
        assert!(allowed(&headers));
        headers.insert("sec-fetch-site", "same-site".parse().unwrap());
        assert!(!allowed(&headers));
        headers.remove("sec-fetch-site");
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!allowed(&headers));
        headers.remove(header::ORIGIN);
        headers.insert(
            header::REFERER,
            "https://elsewhere.example/library".parse().unwrap(),
        );
        assert!(!allowed(&headers));
        headers.remove(header::REFERER);
        headers.insert("sec-fetch-mode", "navigate".parse().unwrap());
        assert!(!allowed(&headers));
    }
}
