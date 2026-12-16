use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header, request::Parts, uri::Authority},
};
use std::{convert::Infallible, net::IpAddr};
use url::{Host, Url};

const LAZYCAT: &str = "heiyu.space";

pub(super) fn parse_host(value: &str) -> Option<Host<String>> {
    let value = value.strip_suffix('.').unwrap_or(value);
    if value.is_empty() || value.len() > 253 || !value.is_ascii() {
        return None;
    }
    if let Ok(addr) = value.parse::<IpAddr>() {
        return Some(match addr {
            IpAddr::V4(addr) => Host::Ipv4(addr),
            IpAddr::V6(addr) => Host::Ipv6(addr),
        });
    }
    // The input is one hostname, not a URL, authority with a port or wildcard.
    if !value.starts_with('[')
        && !value.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Host::parse(value).ok()
}

fn domain_or_subdomain(value: &str, suffix: &str) -> bool {
    value == suffix
        || value
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn whitelisted(host: &Host<String>, bound: &str) -> bool {
    match host {
        Host::Domain(name) => {
            name == bound
                || [LAZYCAT, "localhost", "local", "home.arpa"]
                    .into_iter()
                    .any(|suffix| domain_or_subdomain(name, suffix))
        }
        Host::Ipv4(addr) => {
            addr.to_string() == bound
                || addr.is_loopback()
                || addr.is_private()
                || addr.is_link_local()
        }
        Host::Ipv6(addr) => {
            addr.is_loopback()
                || addr.is_unique_local()
                || addr.is_unicast_link_local()
                || addr
                    .to_ipv4_mapped()
                    .is_some_and(|ip| whitelisted(&Host::Ipv4(ip), bound))
        }
    }
}

#[derive(Default, Clone)]
pub(super) enum HostState {
    #[default]
    Missing,
    Invalid,
    Present(Host<String>),
}

impl HostState {
    fn parse(value: Option<&str>, parse: impl FnOnce(&str) -> Option<Host<String>>) -> Self {
        match value {
            Some(value) => parse(value).map_or(Self::Invalid, Self::Present),
            None => Self::Missing,
        }
    }

    fn from_authority(value: Option<&str>) -> Self {
        Self::parse(value, |value| {
            if value.contains('@') {
                return None;
            }
            parse_host(value.parse::<Authority>().ok()?.host())
        })
    }

    pub(super) fn from_url(value: Option<&str>) -> Self {
        Self::parse(value, |value| {
            let url = Url::parse(value).ok()?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return None;
            }
            parse_host(url.host_str()?)
        })
    }

    fn header(
        headers: &HeaderMap,
        name: header::HeaderName,
        parse: impl FnOnce(Option<&str>) -> Self,
    ) -> Self {
        let values = headers.get_all(name);
        let mut values = values.iter();
        match (values.next(), values.next()) {
            (Some(value), None) => value
                .to_str()
                .map_or(Self::Invalid, |value| parse(Some(value))),
            (None, _) => Self::Missing,
            _ => Self::Invalid,
        }
    }

    fn label(&self) -> Option<String> {
        match self {
            Self::Present(host) => Some(host.to_string()),
            _ => None,
        }
    }

    fn allowed(&self, bound: &str) -> bool {
        match self {
            Self::Present(host) => whitelisted(host, bound),
            Self::Missing => true,
            Self::Invalid => false,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct RequestSite {
    host: HostState,
    authority: HostState,
    origin: HostState,
    referer: HostState,
    browser: HostState,
}

impl<S: Send + Sync> FromRequestParts<S> for RequestSite {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        // The OIDC provider may supply a cross-site Referer on its callback navigation.
        let referer = if parts.uri.path().starts_with("/api/auth/oidc/callback") {
            HostState::Missing
        } else {
            HostState::header(&parts.headers, header::REFERER, HostState::from_url)
        };
        Ok(Self {
            host: HostState::header(&parts.headers, header::HOST, HostState::from_authority),
            authority: HostState::from_authority(parts.uri.authority().map(Authority::as_str)),
            origin: HostState::header(&parts.headers, header::ORIGIN, HostState::from_url),
            referer,
            browser: HostState::Missing,
        })
    }
}

impl RequestSite {
    pub(super) fn for_browser(mut self, hostname: Option<&str>) -> Self {
        self.browser = HostState::parse(hostname, parse_host);
        self
    }

    pub(super) fn label(&self, configured: &HostState) -> Option<String> {
        [&self.browser, &self.host, &self.authority, configured]
            .into_iter()
            .find_map(HostState::label)
    }

    pub(super) fn permitted(&self, configured: &HostState, bound: &str) -> bool {
        // A paid site needs an allowed destination. Browser metadata may narrow access but
        // never substitute for the actual HTTP authority or the configured site origin.
        [&self.host, &self.authority, configured]
            .into_iter()
            .any(|state| matches!(state, HostState::Present(_)))
            && [
                &self.host,
                &self.authority,
                configured,
                &self.origin,
                &self.referer,
                &self.browser,
            ]
            .into_iter()
            .all(|state| state.allowed(bound))
    }
}
