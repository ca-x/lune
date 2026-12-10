//! Only a route ID crosses the user/server boundary. Custom locations come from owner settings.
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
    time::Duration,
};

use axum::{
    Extension,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    AppState, Error, Provider, Result,
    catalogues::{self, DoubanList},
    invalid_response, upstream_error, web_url,
};
mod cache;
pub(super) use cache::DoubanCache;
use cache::{CacheKey, ListKey, Poster};
mod douban_data;
pub(crate) use douban_data::{
    douban_suggestion_subject, douban_suggestions, douban_title_search, read_suggestions,
};
mod fetch;
pub(crate) use fetch::RouteFailure as DoubanFailure;
use fetch::{FetchResult, ResolvedRoute, RouteFailure, Routes, Selection};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Channel {
    DoubanData,
    DoubanImage,
    BangumiData,
    BangumiImage,
}
use Channel::*;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Route {
    Direct,
    Server,
    CorsProxyZwei,
    CmliussssCdnTencent,
    CmliussssCdnAli,
    CmliussssUnified,
    CorsAnywhere,
    Img3,
    Baidu,
    Cmliussss,
    Corsapi,
    Sakura,
    Custom,
    Site,
    Auto,
}
use Route::*;

struct Keys(&'static str, &'static str, &'static str, &'static str);
impl Channel {
    fn plugin_id(self) -> &'static str {
        match self {
            DoubanData => "douban-data",
            DoubanImage => "douban-image",
            BangumiData => "bangumi-data",
            BangumiImage => "bangumi-image",
        }
    }
    fn official_only(self, requested: Option<Route>, official: Url) -> Result<ResolvedRoute> {
        match (self, requested) {
            (DoubanData, None | Some(Site | Direct)) => Ok((Direct, official)),
            (BangumiData, None | Some(Site | Direct | Server)) => Ok((Server, official)),
            _ => Err(Error::forbidden()),
        }
    }
    fn keys(self) -> Keys {
        match self {
            DoubanData => Keys(
                "DoubanProxyType",
                "DOUBAN_PROXY_TYPE",
                "DoubanProxy",
                "DOUBAN_PROXY",
            ),
            DoubanImage => Keys(
                "DoubanImageProxyType",
                "DOUBAN_IMAGE_PROXY_TYPE",
                "DoubanImageProxy",
                "DOUBAN_IMAGE_PROXY",
            ),
            BangumiData => Keys(
                "BangumiApiType",
                "BANGUMI_API_TYPE",
                "BangumiApiProxy",
                "BANGUMI_API_PROXY",
            ),
            BangumiImage => Keys(
                "BangumiImageProxyType",
                "BANGUMI_IMAGE_PROXY_TYPE",
                "BangumiImageProxy",
                "BANGUMI_IMAGE_PROXY",
            ),
        }
    }
    fn default(self) -> Route {
        match self {
            DoubanData => Direct,
            BangumiData => Cmliussss,
            DoubanImage | BangumiImage => Server,
        }
    }
    fn automatic(self, official: &Url) -> [Route; 3] {
        match self {
            DoubanData => [Direct, CmliussssCdnTencent, CorsProxyZwei],
            DoubanImage if official.host_str() == Some(IMG3_HOST) => {
                [Server, CmliussssCdnTencent, CmliussssCdnAli]
            }
            DoubanImage => [Server, Img3, CmliussssCdnTencent],
            BangumiData | BangumiImage => [Server, Cmliussss, Sakura],
        }
    }
    fn permits(self, route: Route) -> bool {
        match self {
            DoubanData => matches!(
                route,
                Direct
                    | CorsProxyZwei
                    | CmliussssCdnTencent
                    | CmliussssCdnAli
                    | CmliussssUnified
                    | CorsAnywhere
                    | Custom
            ),
            DoubanImage => matches!(
                route,
                Direct | Server | Img3 | CmliussssCdnTencent | CmliussssCdnAli | Baidu | Custom
            ),
            BangumiData | BangumiImage => matches!(
                route,
                Server | Direct | Cmliussss | Corsapi | Sakura | Custom
            ),
        }
    }
    fn site(self, config: &Value) -> Route {
        let Keys(key, env, _, _) = self.keys();
        let raw = setting(config, key, env);
        Route::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&raw))
            .ok()
            .filter(|r| self.permits(*r))
            .unwrap_or(self.default())
    }
    fn select(self, config: &Value, requested: Option<Route>) -> Result<Route> {
        match requested {
            None | Some(Site) => Ok(self.site(config)),
            Some(route) if route != Custom && self.permits(route) => Ok(route),
            _ => Err(Error::bad("Invalid provider route")),
        }
    }
    fn address<'a>(self, config: &'a Value) -> Cow<'a, str> {
        let Keys(_, _, key, env) = self.keys();
        setting(config, key, env)
    }
    fn provider(self) -> Provider {
        match self {
            DoubanImage | DoubanData => Provider::Douban,
            BangumiData | BangumiImage => Provider::Bangumi,
        }
    }
}
fn setting<'a>(config: &'a Value, key: &str, env_key: &str) -> Cow<'a, str> {
    config["SiteConfig"][key]
        .as_str()
        .map(|s| Cow::Borrowed(s.trim()))
        .unwrap_or_else(|| {
            Cow::Owned(
                std::env::var(format!("NEXT_PUBLIC_{env_key}"))
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            )
        })
}
pub(crate) fn public_defaults(config: &Value) -> Value {
    json!({"doubanData":DoubanData.site(config),"doubanImage":DoubanImage.site(config),"bangumiData":BangumiData.site(config),"bangumiImage":BangumiImage.site(config)})
}

const UNIFIED: &str = "img.doubanio.cmliussss.net";
const IMG3_HOST: &str = "img3.doubanio.com";
const WORKER: &str = "https://corsapi.smone.workers.dev";
fn invalid_config() -> Error {
    Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Invalid site provider route configuration".into(),
    )
}
fn trusted_url(raw: &str) -> Result<Url> {
    web_url(raw)
        .filter(|url| url.fragment().is_none())
        .ok_or_else(invalid_config)
}
fn with_prefix(base: &str, original: &Url, encoded: bool) -> Result<Url> {
    let base_url = trusted_url(base)?;
    let suffix = if encoded {
        url::form_urlencoded::byte_serialize(original.as_str().as_bytes()).collect::<String>()
    } else {
        original.to_string()
    };
    let url = trusted_url(&format!("{base}{suffix}"))?;
    (url.origin() == base_url.origin())
        .then_some(url)
        .ok_or_else(invalid_config)
}
fn with_base(base: &str, original: &Url) -> Result<Url> {
    let mut url = trusted_url(base)?;
    if url.query().is_some() {
        return Err(invalid_config());
    }
    url.set_path(&format!(
        "{}{}",
        url.path().trim_end_matches('/'),
        original.path()
    ));
    url.set_query(original.query());
    Ok(url)
}
fn destination(channel: Channel, route: Route, config: &Value, mut official: Url) -> Result<Url> {
    let host = match route {
        Direct | Server => return Ok(official),
        Cmliussss | CmliussssUnified => UNIFIED,
        CmliussssCdnTencent | CmliussssCdnAli => match (official.host_str(), route) {
            (Some("movie.douban.com"), CmliussssCdnTencent) => "movie.douban.cmliussss.net",
            (Some("movie.douban.com"), _) => "movie.douban.cmliussss.com",
            (Some("m.douban.com"), CmliussssCdnTencent) => "m.douban.cmliussss.net",
            (Some("m.douban.com"), _) => "m.douban.cmliussss.com",
            (_, CmliussssCdnTencent) => UNIFIED,
            _ => "img.doubanio.cmliussss.com",
        },
        Img3 => IMG3_HOST,
        Sakura if channel == BangumiData => "api.bangumi.lol",
        Sakura => "lain.bangumi.lol",
        CorsAnywhere => return with_prefix("https://cors-anywhere.com/", &official, false),
        CorsProxyZwei => return with_prefix("https://ciao-cors.is-an.org/", &official, true),
        Baidu => return with_prefix("https://image.baidu.com/search/down?url=", &official, true),
        Corsapi => {
            let custom = if channel == BangumiImage {
                channel.address(config)
            } else {
                config["VideoProxyConfig"]["proxyUrl"]
                    .as_str()
                    .map(Cow::Borrowed)
                    .unwrap_or_else(|| {
                        Cow::Owned(std::env::var("NEXT_PUBLIC_CORSAPI_URL").unwrap_or_default())
                    })
            };
            let base = if custom.trim().is_empty() {
                WORKER
            } else {
                custom.trim()
            };
            return with_prefix(
                &format!("{}/?url=", base.trim_end_matches('/')),
                &official,
                true,
            );
        }
        Custom => {
            let base = channel.address(config);
            return if channel == BangumiData && !base.ends_with('=') {
                with_base(&base, &official)
            } else {
                with_prefix(&base, &official, true)
            };
        }
        Site | Auto => return Err(invalid_config()),
    };
    official
        .set_host(Some(host))
        .map_err(|_| invalid_config())?;
    Ok(official)
}

/// Rutis registers a distinct typed service for each independently configurable channel.
#[derive(Default, Clone)]
pub(crate) struct Acceleration<const N: u8>;
impl<const N: u8> Acceleration<N> {
    fn resolve(
        &self,
        config: &Value,
        requested: Option<Route>,
        official: Url,
    ) -> Result<ResolvedRoute> {
        let channel = match N {
            0 => DoubanData,
            1 => DoubanImage,
            2 => BangumiData,
            3 => BangumiImage,
            _ => return Err(Error::internal("Unregistered provider channel")),
        };
        let route = channel.select(config, requested)?;
        Ok((route, destination(channel, route, config, official)?))
    }
}
async fn acceleration_enabled(
    state: &AppState,
    username: &str,
    channel: Channel,
    config: &Value,
) -> Result<bool> {
    if matches!(channel, DoubanData | DoubanImage) {
        state
            .plugins
            .service::<super::DoubanCatalog>()?
            .require(state, username, config)
            .await?;
    }
    crate::plugins::enabled(state, username, channel.plugin_id()).await
}

async fn plan(
    state: &AppState,
    username: &str,
    channel: Channel,
    config: &Value,
    requested: Option<Route>,
    official: Url,
) -> Result<Routes> {
    if !acceleration_enabled(state, username, channel, config).await? {
        return channel
            .official_only(requested, official)
            .map(Routes::Fixed);
    }
    // Resolve the native service only after checking this account's preference, before network or cache access.
    let resolve = |requested, official| match channel {
        DoubanData => state
            .plugins
            .service::<Acceleration<0>>()?
            .resolve(config, requested, official),
        DoubanImage => state
            .plugins
            .service::<Acceleration<1>>()?
            .resolve(config, requested, official),
        BangumiData => state
            .plugins
            .service::<Acceleration<2>>()?
            .resolve(config, requested, official),
        BangumiImage => state
            .plugins
            .service::<Acceleration<3>>()?
            .resolve(config, requested, official),
    };
    if requested != Some(Auto) {
        return resolve(requested, official).map(Routes::Fixed);
    }
    let [primary, second, third] = channel
        .automatic(&official)
        .map(|route| resolve(Some(route), official.clone()));
    Ok(Routes::Automatic([primary?, second?, third?]))
}

const PROVIDER_TIMEOUT: Duration = Duration::from_secs(18);
static HTTP: LazyLock<std::result::Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(PROVIDER_TIMEOUT)
        .user_agent(concat!("Lune/", env!("CARGO_PKG_VERSION")))
        .build()
});

fn douban_referer((route, url): &(Route, Url)) -> Option<&'static str> {
    if *route != Direct || url.scheme() != "https" || url.port().is_some() {
        return None;
    }
    match url.host_str() {
        Some("movie.douban.com") => Some("https://movie.douban.com/"),
        Some("m.douban.com") => Some("https://m.douban.com/"),
        _ => None,
    }
}

fn request(channel: Channel, config: &Value, resolved: (Route, Url)) -> Result<RequestBuilder> {
    // Check the credential boundary against the resolved target, before opening a connection.
    let referer = douban_referer(&resolved);
    let cookie = douban_cookie(config, &resolved);
    let (route, url) = resolved;
    #[cfg(test)]
    let url = tests::fixture_destination(url);
    let mut request = HTTP.as_ref().map_err(Error::internal)?.get(url);
    // Only the fixed official Douban data requests receive the site owner's cookie.
    if channel == DoubanData
        && let Some(referer) = referer
    {
        request = request.header(header::REFERER, referer);
        if referer == "https://m.douban.com/" {
            request = request.header(header::USER_AGENT, MOBILE_DOUBAN_USER_AGENT);
        }
        if !cookie.is_empty() {
            request = request.header(header::COOKIE, cookie);
        }
    }
    if channel == DoubanImage && matches!(route, Direct | Server | Img3) {
        request = request.header(header::REFERER, "https://movie.douban.com/");
    }
    Ok(request)
}
const MOBILE_DOUBAN_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36";
fn douban_cookie<'a>(config: &'a Value, resolved: &(Route, Url)) -> &'a str {
    if douban_referer(resolved).is_some() {
        super::settings::string(&config["DoubanConfig"], "cookies")
    } else {
        ""
    }
}
fn timeout_error() -> Error {
    Error(StatusCode::GATEWAY_TIMEOUT, "Provider timed out".into())
}

fn transport(err: reqwest::Error) -> Error {
    if err.is_timeout() {
        timeout_error()
    } else {
        upstream_error("Provider unavailable")
    }
}
async fn body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(invalid_response());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > limit - bytes.len() {
            return Err(invalid_response());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
pub(super) async fn data<T>(
    state: &AppState,
    username: &str,
    channel: Channel,
    config: &Value,
    requested: Option<Route>,
    official: Url,
    decode: impl Fn(&Value) -> Result<T>,
) -> Result<T> {
    let routes = plan(state, username, channel, config, requested, official).await?;
    routes
        .load(|resolved, selection| {
            let decode = &decode;
            async move {
                let route = resolved.0;
                let request = fetch::json_request(
                    channel,
                    config,
                    resolved,
                    selection.timeout(PROVIDER_TIMEOUT),
                )
                .map_err(RouteFailure::from)?;
                let response = fetch::send(request, route).await?;
                let data = fetch::json_body(response, fetch::JSON_LIMIT).await?;
                Ok(decode(&data).map_err(RouteFailure::unavailable)?)
            }
        })
        .await
}

#[derive(Clone, Debug, Default)]
struct UpstreamValidators {
    etag: Option<HeaderValue>,
    last_modified: Option<HeaderValue>,
}

impl UpstreamValidators {
    fn from_headers(headers: &HeaderMap) -> Self {
        let etag = headers.get(header::ETAG).filter(|value| {
            without_weak_prefix(value.as_bytes())
                .strip_prefix(b"\"")
                .and_then(|value| value.strip_suffix(b"\""))
                .is_some_and(|value| {
                    value
                        .iter()
                        .all(|byte| matches!(byte, b'!' | b'#'..=b'~' | 0x80..=0xff))
                })
        });
        let last_modified = headers.get(header::LAST_MODIFIED).filter(|value| {
            value
                .to_str()
                .is_ok_and(|value| chrono::DateTime::parse_from_rfc2822(value).is_ok())
        });
        Self {
            etag: etag.cloned(),
            last_modified: last_modified.cloned(),
        }
    }

    fn apply(self, mut request: RequestBuilder) -> RequestBuilder {
        if let Some(etag) = self.etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = self.last_modified {
            request = request.header(header::IF_MODIFIED_SINCE, last_modified);
        }
        request
    }

    fn is_empty(&self) -> bool {
        self.etag.is_none() && self.last_modified.is_none()
    }

    fn weight(&self) -> u32 {
        [self.etag.as_ref(), self.last_modified.as_ref()]
            .into_iter()
            .flatten()
            .map(|value| value.as_bytes().len() as u32)
            .sum()
    }

    fn updated(self, headers: Self) -> Self {
        Self {
            etag: headers.etag.or(self.etag),
            last_modified: headers.last_modified.or(self.last_modified),
        }
    }
}

enum ListRefresh {
    Updated {
        bytes: Bytes,
        validators: UpstreamValidators,
    },
    NotModified(UpstreamValidators),
}

#[derive(Clone, Debug)]
pub(super) struct ListRepresentation {
    pub(super) bytes: Bytes,
    etag: HeaderValue,
}

impl ListRepresentation {
    fn new(bytes: Bytes, partition: [u8; 32]) -> Self {
        // Compression can change the wire bytes while the normalized JSON stays the same.
        let mut hash = Sha256::new();
        hash.update(partition);
        hash.update(&bytes);
        let etag = format!("W/\"{:x}\"", hash.finalize())
            .parse()
            .expect("a SHA-256 entity tag is a valid header value");
        Self { bytes, etag }
    }

    pub(super) fn conditional_response(self, headers: &HeaderMap) -> Response {
        let mut response = if list_etag_matches(headers, &self.etag) {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            ([(header::CONTENT_TYPE, "application/json")], self.bytes).into_response()
        };
        response.headers_mut().extend([
            (header::ETAG, self.etag),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-cache"),
            ),
            (
                header::VARY,
                HeaderValue::from_static("Cookie, Accept-Encoding"),
            ),
        ]);
        response
    }
}

fn without_weak_prefix(tag: &[u8]) -> &[u8] {
    tag.strip_prefix(b"W/").unwrap_or(tag)
}

fn list_etag_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let etag = without_weak_prefix(etag.as_bytes());
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        let value = value.as_bytes().trim_ascii();
        let mut quoted = false;
        value == b"*"
            || value
                .split(|byte| {
                    if *byte == b'"' {
                        quoted = !quoted;
                    }
                    *byte == b',' && !quoted
                })
                .any(|candidate| without_weak_prefix(candidate.trim_ascii()) == etag)
    })
}

pub(super) async fn douban_listing(
    state: &AppState,
    username: &str,
    config: &Value,
    requested: Option<Route>,
    official: Url,
    page: u32,
    list: DoubanList,
) -> Result<ListRepresentation> {
    let routes = plan(state, username, DoubanData, config, requested, official).await?;
    let cache = &state.plugins.service::<super::DoubanCatalog>()?.cache;
    routes
        .load(|resolved, selection| {
            let key = ListKey::new(&resolved, douban_cookie(config, &resolved), list);
            async move {
                cache
                    .list(key, selection, |validators| {
                        refresh_douban_listing(config, resolved, page, list, validators, selection)
                    })
                    .await
            }
        })
        .await
}

pub(super) async fn douban_person_listing(
    state: &AppState,
    username: &str,
    config: &Value,
    requested: Option<Route>,
    official: Url,
    page: u32,
    person: catalogues::PersonQuery,
) -> Result<ListRepresentation> {
    let routes = plan(state, username, DoubanData, config, requested, official).await?;
    let person_name = Arc::new(person.name);
    let person_role = person.role;
    routes
        .load(|resolved, selection| {
            let resolved = resolved.clone();
            let person_name = Arc::clone(&person_name);
            let response = fetch::json_request(
                DoubanData,
                config,
                resolved.clone(),
                selection.timeout(PROVIDER_TIMEOUT),
            )
            .map_err(RouteFailure::unavailable);
            async move {
                let response = fetch::send(response?, resolved.0).await?;
                let data = fetch::json_body(response, fetch::JSON_LIMIT).await?;
                let listing = catalogues::person_listing(&data, page, &person_name, person_role)
                    .map_err(RouteFailure::unavailable)?;
                let bytes = serde_json::to_vec(&listing)
                    .map_err(|error| RouteFailure::unavailable(Error::internal(error)))?;
                Ok(ListRepresentation::new(Bytes::from(bytes), [0; 32]))
            }
        })
        .await
}

async fn refresh_douban_listing(
    config: &Value,
    resolved: ResolvedRoute,
    page: u32,
    list: DoubanList,
    validators: UpstreamValidators,
    selection: Selection,
) -> FetchResult<ListRefresh> {
    let route = resolved.0;
    let request = fetch::json_request(
        DoubanData,
        config,
        resolved,
        selection.timeout(PROVIDER_TIMEOUT),
    )?;
    let response = validators
        .apply(request)
        .send()
        .await
        .map_err(RouteFailure::send)?;
    let validators = UpstreamValidators::from_headers(response.headers());
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(ListRefresh::NotModified(validators));
    }
    let response = fetch::successful(response, route)?;
    if response.status() != StatusCode::OK {
        return Err(RouteFailure::unavailable(invalid_response()));
    }
    let data = fetch::json_body(response, fetch::JSON_LIMIT).await?;
    let listing = catalogues::douban_page(&data, page, list).map_err(RouteFailure::unavailable)?;
    let bytes = serde_json::to_vec(&listing).map_err(Error::internal)?;
    Ok(ListRefresh::Updated {
        bytes: Bytes::from(bytes),
        validators,
    })
}

pub(super) fn child_movie_image(input: &str) -> String {
    original_image(DoubanImage, input).map_or_else(|_| String::new(), Url::into)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImageQuery {
    url: String,
    route: Option<Route>,
}
fn original_image(channel: Channel, input: &str) -> Result<Url> {
    let invalid = || Error::bad("Invalid provider image URL");
    let mut url = web_url(input)
        .filter(|u| u.port().is_none() && u.fragment().is_none() && input.len() <= 4096)
        .ok_or_else(invalid)?;
    let host = url.host_str().unwrap_or_default();
    let allowed = match channel {
        DoubanImage => {
            let numbered = host
                .strip_prefix("img")
                .and_then(|s| s.strip_suffix(".doubanio.com"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            numbered || host == "qnmob3-sign.doubanio.com"
        }
        BangumiImage => matches!(host, "lain.bgm.tv" | "lain.bangumi.tv"),
        _ => false,
    };
    if !allowed {
        return Err(invalid());
    }
    url.set_scheme("https").map_err(|_| invalid())?;
    Ok(url)
}
pub(super) async fn image(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Query(q): Query<ImageQuery>,
    Extension(user): Extension<crate::account::User>,
    headers: HeaderMap,
) -> Result<Response> {
    let channel = match provider.as_str() {
        "douban" => DoubanImage,
        "bangumi" => BangumiImage,
        _ => return Err(Error::bad("Invalid image provider")),
    };
    let config = channel.provider().config(&state).await?;
    let original = original_image(channel, &q.url)?;
    let routes = plan(&state, &user.username, channel, &config, q.route, original).await?;
    let cache = if channel == DoubanImage {
        Some(&state.plugins.service::<super::DoubanCatalog>()?.cache)
    } else {
        None
    };
    let config = &config;
    let poster = routes
        .load(|resolved, selection| async move {
            if let Some(cache) = cache {
                let key = CacheKey::new(&resolved, "");
                let load = fetch_image(channel, config, resolved, selection);
                Ok(selection.bound(cache.poster(key, load)).await??)
            } else {
                Ok(fetch_image(channel, config, resolved, selection).await?)
            }
        })
        .await?;
    if cache.is_some() {
        // Check the validator only after resolving the live catalogue and route permissions.
        let matched = headers
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(str::trim)
            .any(|tag| tag == "*" || tag.trim_start_matches("W/") == poster.tag);
        let mut response = if matched {
            image_response(poster.mime, "private, no-cache", Body::empty())
        } else {
            image_response(poster.mime, "private, no-cache", Body::from(poster.bytes))
        };
        if matched {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
        }
        response
            .headers_mut()
            .insert(header::ETAG, poster.tag.parse().map_err(Error::internal)?);
        return Ok(response);
    }
    Ok(image_response(
        poster.mime,
        "private, no-store",
        Body::from(poster.bytes),
    ))
}

async fn fetch_image(
    channel: Channel,
    config: &Value,
    resolved: ResolvedRoute,
    selection: Selection,
) -> FetchResult<Poster> {
    let route = resolved.0;
    let request = request(channel, config, resolved)?
        .header(header::ACCEPT, "image/avif,image/webp,image/*")
        .timeout(selection.timeout(PROVIDER_TIMEOUT));
    let response = fetch::send(request, route).await?;
    let bytes = body(response, 8 * 1024 * 1024)
        .await
        .map_err(RouteFailure::unavailable)?;
    let mime = raster_type(&bytes).ok_or_else(|| RouteFailure::unavailable(invalid_response()))?;
    let tag = format!("\"{:x}\"", Sha256::digest(&bytes));
    Ok(Poster {
        mime,
        bytes: Bytes::from(bytes),
        tag,
    })
}

fn image_response(mime: &'static str, cache_control: &'static str, body: Body) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, cache_control),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'",
            ),
        ],
        body,
    )
        .into_response()
}

// Some image relays send an attachment as application/octet-stream. Emit only known raster types.
fn raster_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.get(4..8) == Some(b"ftyp")
        && bytes
            .get(8..12)
            .is_some_and(|brand| brand == b"avif" || brand == b"avis")
    {
        Some("image/avif")
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
