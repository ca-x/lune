//! Browser writes and WebSocket upgrades must originate at this installation.
use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, header, uri::Authority},
    middleware::Next,
    response::Response,
};
use url::{Origin, Url};

use crate::{AppState, Error};

#[derive(Clone, Copy)]
pub(crate) enum SiteOrigin<'a> {
    Configured(Option<&'a str>),
    WithAliases(Option<&'a str>),
}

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
    policy: SiteOrigin<'_>,
) -> Result<Origin, ()> {
    if let SiteOrigin::Configured(Some(base)) = policy
        && !base.is_empty()
    {
        return Ok(web_url(base)?.origin());
    }
    let host = single(headers, header::HOST.as_str())?
        .or_else(|| authority.map(Authority::as_str))
        .ok_or(())?;
    let host: Authority = host.parse().map_err(|_| ())?;
    let forwarded = single(headers, "x-forwarded-proto")?;
    if forwarded.is_none()
        && let SiteOrigin::WithAliases(Some(base)) = policy
        && !base.is_empty()
    {
        let base = web_url(base)?;
        let request = web_url(&format!("{}://{host}", base.scheme()))?;
        if request.origin() == base.origin() {
            return Ok(request.origin());
        }
    }
    let scheme = forwarded.unwrap_or("http");
    if !matches!(scheme, "http" | "https") {
        return Err(());
    }
    Ok(web_url(&format!("{scheme}://{host}"))?.origin())
}

fn valid(
    headers: &HeaderMap,
    authority: Option<&Authority>,
    policy: SiteOrigin<'_>,
    websocket: bool,
) -> Result<bool, ()> {
    let site = single(headers, "sec-fetch-site")?;
    if site.is_some_and(|s| s != "same-origin") {
        return Ok(false);
    }
    if let Some(raw) = single(headers, header::ORIGIN.as_str())? {
        let origin = web_url(raw)?.origin();
        return Ok(origin.ascii_serialization() == raw
            && origin == destination(headers, authority, policy)?);
    }
    if websocket {
        return Ok(false);
    }
    if let Some(referer) = single(headers, header::REFERER.as_str())? {
        return Ok(web_url(referer)?.origin() == destination(headers, authority, policy)?);
    }
    // Fetch Metadata can assert same-origin even if a browser omits its Origin header.
    // Native device clients, CLI clients and webhook deliveries do not send browser headers.
    Ok(site == Some("same-origin")
        || !headers
            .keys()
            .any(|key| key.as_str().starts_with("sec-fetch-")))
}

pub(crate) fn websocket(headers: &HeaderMap, policy: SiteOrigin<'_>) -> bool {
    valid(headers, None, policy, true).unwrap_or(false)
}

pub(crate) async fn protect(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, Error> {
    if !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        let site = std::env::var("SITE_BASE").ok();
        let policy = state.licenses.origin_policy(site.as_deref());
        if !valid(request.headers(), request.uri().authority(), policy, false).unwrap_or(false) {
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
        let policy = SiteOrigin::Configured(Some("https://test.example"));
        let allowed = |h: &HeaderMap| valid(h, None, policy, false) == Ok(true);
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

    #[test]
    fn aliases_use_the_visitor_origin_for_writes_and_websockets() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "alternate.example:8443".parse().unwrap());
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert(
            header::ORIGIN,
            "https://alternate.example:8443".parse().unwrap(),
        );
        let policy = SiteOrigin::WithAliases(Some("https://primary.example"));
        assert_eq!(valid(&headers, None, policy, false), Ok(true));
        assert!(websocket(&headers, policy));

        headers.insert(header::ORIGIN, "https://primary.example".parse().unwrap());
        assert_eq!(valid(&headers, None, policy, false), Ok(false));
        assert!(!websocket(&headers, policy));

        headers.insert(header::HOST, "primary.example".parse().unwrap());
        headers.remove("x-forwarded-proto");
        assert!(websocket(&headers, policy));
    }
}
