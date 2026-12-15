//! Apple CMS and IPTV catalogs backed by site and personal subscriptions.

mod cache;
mod cms;
mod content;
mod diagnostics;
mod directories;
mod live;
mod mirrors;
pub(crate) mod personal;
mod plugins;
mod relay;
pub(crate) use relay::{content_grant, public_document, rewrite_cache_manifest};
mod search;
#[cfg(test)]
mod tests;

pub(crate) use self::cache::RedisCache;
use self::cache::{CacheKind, CatalogCache};
pub(crate) use self::cms::adult_item;
pub(crate) use self::diagnostics::playback_options;
pub(crate) use self::plugins::{
    CmsProviders, IptvProviders, cms_for_user, device_sites, plugin_entries, smart_weights,
};
use crate::{AppState, account::parental};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use regex::Regex;
#[cfg(test)]
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};
use unicode_normalization::UnicodeNormalization;
use url::Url;

type Params = HashMap<String, String>;
type Result<T> = std::result::Result<T, Failure>;

pub(crate) const DEFAULT_USER_AGENT: &str = concat!("Lune/", env!("CARGO_PKG_VERSION"));

fn decode_text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => encoding_rs::GBK.decode_without_bom_handling(bytes).0,
    }
}

pub(crate) fn user_agent(configured: &str) -> &str {
    let configured = configured.trim();
    if configured.is_empty() {
        DEFAULT_USER_AGENT
    } else {
        configured
    }
}

#[derive(Debug, Clone, Copy)]
struct Failure(StatusCode, &'static str);
impl From<Failure> for crate::Error {
    fn from(error: Failure) -> Self {
        Self(error.0, error.1.into())
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
const BAD_SOURCE: Failure = Failure(StatusCode::FORBIDDEN, "未启用该资源站");
const UPSTREAM: Failure = Failure(StatusCode::BAD_GATEWAY, "上游返回了无效数据");
const TIMEOUT: Failure = Failure(StatusCode::REQUEST_TIMEOUT, "资源站请求超时");
fn field<'a>(query: &'a Params, key: &str) -> Result<&'a str> {
    query
        .get(key)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or(Failure(StatusCode::BAD_REQUEST, "缺少必要参数"))
}
fn url(value: &str) -> Result<Url> {
    Url::parse(value)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
        .ok_or(Failure(StatusCode::BAD_GATEWAY, "资源站地址无效"))
}

#[derive(Default, Clone)]
pub(crate) struct Source {
    content: Option<content::Binding>,
    mirrors: Option<Arc<mirrors::Policy>>,
    pub(crate) personal_revision: Option<Arc<str>>,
    pub(crate) key: String,
    disabled: bool,
    pub(crate) adult: bool,
    pub(crate) short_drama: bool,
    weight: u64,
    pub(crate) name: String,
    pub(crate) address: String,
    detail: String,
    epg: String,
    pub(crate) ua: String,
}
impl Source {
    pub(crate) fn provider_plugin(&self) -> Option<&'static str> {
        self.content.as_ref().map(|_| crate::plugin_market::CONTENT)
    }
    fn load(value: &Value, names: &[&str], address: &str) -> Vec<Self> {
        let mut sources = Vec::new();
        let Some(entries) = names.iter().find_map(|key| value.get(key)) else {
            return sources;
        };
        let mut add = |key: &str, v: &Value| {
            if key.is_empty() {
                return;
            }
            let Some(endpoint) = v
                .get(address)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            let attr = |k: &str| v[k].as_str().unwrap_or_default().trim().to_owned();
            let name = v["name"].as_str().unwrap_or(key);
            sources.push(Source {
                content: None,
                mirrors: None,
                personal_revision: None,
                key: key.into(),
                disabled: v["disabled"] == true,
                // CMS subscriptions can label whole sources in their names without a flag.
                adult: v["is_adult"] == true || (address == "api" && name.contains('🔞')),
                short_drama: v["type"] == "shortdrama",
                weight: v["weight"].as_u64().unwrap_or(50).min(100),
                name: name.to_owned(),
                address: endpoint.trim().into(),
                detail: attr("detail"),
                epg: attr("epg"),
                ua: attr("ua"),
            });
        };
        if let Some(map) = entries.as_object() {
            for (key, v) in map {
                add(key, v);
            }
        }
        if let Some(list) = entries.as_array() {
            for v in list {
                if let Some(key) = v["key"].as_str() {
                    add(key, v);
                }
            }
        }
        sources
    }
    fn summary(&self) -> Value {
        json!({"key":self.key,"name":self.name})
    }
    fn child_allowed(&self) -> bool {
        !self.adult && !adult_category(&self.name) && !adult_category(&self.key)
    }
    fn endpoint(&self, params: &[(&str, &str)]) -> Result<Url> {
        let mut endpoint = url(&self.address)?;
        if endpoint
            .query_pairs()
            .any(|(key, _)| params.iter().any(|(name, _)| *name == key))
        {
            let retained: Vec<_> = endpoint
                .query_pairs()
                .into_owned()
                .filter(|(key, _)| !params.iter().any(|(name, _)| *name == key))
                .collect();
            endpoint.query_pairs_mut().clear().extend_pairs(retained);
        }
        endpoint
            .query_pairs_mut()
            .extend_pairs(params.iter().copied());
        Ok(endpoint)
    }
}
/// Classify explicit upstream category labels. Titles and summaries are not category labels.
pub(crate) fn adult_category(name: &str) -> bool {
    const EXPLICIT_PHRASES: &[&str] = &[
        "伦理片",
        "日本伦理",
        "韩国伦理",
        "国产伦理",
        "港台伦理",
        "福利视频",
        "福利片",
        "午夜福利",
        "里番动漫",
        "里番动画",
        "擦边短剧",
        "日本无码",
        "日本有码",
        "无码专区",
        "有码专区",
        "色情片",
        "色情电影",
        "情色片",
        "情色电影",
        "写真热舞",
        "制服诱惑",
        "黑丝诱惑",
        "成人片",
        "成人电影",
        "成人影视",
        "成人动漫",
        "成人动画",
        "成人专区",
        "成人向",
        "港台三级",
        "港澳台三级",
        "三级片",
        "自拍偷拍",
        "swag专区",
        "限制级",
    ];
    static RATINGS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^a-z0-9])(?:18\s*(?:\+|禁)|r\s*[-‐–]?\s*18g?|nc\s*[-‐–]\s*17|tv\s*[-‐–]\s*ma)(?:$|[^a-z0-9])")
            .expect("adult rating pattern")
    });
    let decoded = html_escape::decode_html_entities(name);
    let normalized: String = decoded
        .nfkc()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200d}' | '\u{feff}'))
        .collect();
    let label = fast2s::convert(&normalized).to_ascii_lowercase();
    label.contains('🔞')
        || EXPLICIT_PHRASES.iter().any(|phrase| label.contains(phrase))
        || label
            .split([
                ',', '/', '、', '|', ';', ':', '(', ')', '[', ']', '【', '】', '「', '」', '『',
                '』',
            ])
            .any(|part| {
                matches!(
                    part.trim(),
                    "伦理"
                        | "理论片"
                        | "福利"
                        | "里番"
                        | "无码"
                        | "有码"
                        | "情色"
                        | "成人"
                        | "adult"
                        | "xxx"
                        | "nsfw"
                        | "swag"
                )
            })
        || RATINGS.is_match(&label)
}

pub(crate) fn explicit_non_movie_label(name: &str) -> bool {
    name.split([',', '，', '、', '|', '/'])
        .filter_map(cms::media_label)
        .any(|kind| kind != parental::MediaType::Movie)
}

pub(crate) fn mixed_adult_categories(value: &Value) -> bool {
    value["SiteConfig"]["DisableYellowFilter"]
        .as_bool()
        .or_else(|| value["disable_yellow_filter"].as_bool())
        .unwrap_or_else(|| {
            std::env::var("NEXT_PUBLIC_DISABLE_YELLOW_FILTER").is_ok_and(|value| value == "true")
        })
}

/// Viewer-level permissions take precedence over user groups and then the site defaults.
pub(crate) struct SourceAccess<'a> {
    adults: bool,
    enabled: Option<Vec<&'a Value>>,
    emby: Option<Vec<&'a Value>>,
}
impl<'a> SourceAccess<'a> {
    pub(crate) fn new(value: &'a Value, username: &str) -> Self {
        let users = &value["UserConfig"];
        let viewer = users["Users"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|u| u["username"] == username);
        let tags = viewer.and_then(|u| u["tags"].as_array());
        let groups: Vec<_> = users["Tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|g| tags.is_some_and(|t| t.contains(&g["name"])))
            .collect();
        let group_explicit: Vec<_> = groups
            .iter()
            .filter_map(|g| g["showAdultContent"].as_bool())
            .collect();
        let adults = viewer
            .and_then(|u| u["showAdultContent"].as_bool())
            .or_else(|| (!group_explicit.is_empty()).then(|| group_explicit.contains(&true)))
            .unwrap_or_else(|| {
                value["SiteConfig"]["ShowAdultContent"]
                    .as_bool()
                    .unwrap_or(false)
            });
        let allowed = |field: &str| {
            let mut keys: Vec<_> = viewer
                .and_then(|u| u[field].as_array())
                .into_iter()
                .flatten()
                .collect();
            if keys.is_empty() {
                keys.extend(
                    groups
                        .iter()
                        .flat_map(|g| g[field].as_array().into_iter().flatten()),
                );
            }
            if keys.is_empty() {
                viewer
                    .and_then(|u| u.get("oidcSourceDefaults"))
                    .map(|defaults| defaults[field].as_array().into_iter().flatten().collect())
            } else {
                Some(keys)
            }
        };
        Self {
            adults,
            enabled: allowed("enabledApis"),
            emby: allowed("enabledEmbySources"),
        }
    }
    pub(crate) fn permits_adult(&self) -> bool {
        self.adults
    }
    pub(crate) fn permits_personal(&self) -> bool {
        self.enabled.is_none()
    }
    pub(crate) fn permits(&self, key: &str, adult: bool) -> bool {
        (!adult || self.adults)
            && self
                .enabled
                .as_ref()
                .is_none_or(|keys| keys.iter().any(|v| v.as_str() == Some(key)))
    }
    pub(crate) fn permits_emby(&self, key: &str, adult: bool) -> bool {
        (!adult || self.adults)
            && self
                .emby
                .as_ref()
                .is_none_or(|keys| keys.iter().any(|v| v.as_str() == Some(key)))
    }
}
struct Sources {
    username: String,
    sites: Vec<Source>,
    version: String,
    lives: Vec<Source>,
    ttl: Duration,
    verified_fill_profile: mirrors::FillProfile,
    pages: usize,
    include_filtered: bool,
    child: Option<ChildCatalog>,
}

struct ChildCatalog {
    rules: parental::SearchRules,
    session: String,
}
impl Sources {
    #[cfg(test)]
    fn new(value: &Value, username: &str) -> Self {
        let access = SourceAccess::new(value, username);
        Self::from_sources(
            value,
            username,
            CmsProviders.visible(value, &access),
            IptvProviders.visible(value, &access),
        )
    }
    async fn for_user(
        state: &AppState,
        value: &Value,
        username: &str,
    ) -> std::result::Result<Self, crate::Error> {
        let disabled = crate::plugins::disabled(state, username).await?;
        Self::with_preferences(state, value, username, &disabled).await
    }
    async fn with_preferences(
        state: &AppState,
        value: &Value,
        username: &str,
        disabled: &HashSet<String>,
    ) -> std::result::Result<Self, crate::Error> {
        let access = SourceAccess::new(value, username);
        let mut sites = state
            .plugins
            .service::<CmsProviders>()?
            .enabled(value, &access, disabled);
        let lives = state
            .plugins
            .service::<IptvProviders>()?
            .enabled(value, &access, disabled);
        let mut personal = personal::sources(state, value, username, &access).await?;
        personal.extend(content::sources(state, username).await?);
        let version = personal::catalog_version(value, &personal);
        sites.extend(
            personal
                .into_iter()
                .filter(|source| !disabled.contains(&format!("cms:{}", source.key))),
        );
        let mut sources = Self::from_sources(value, username, sites, lives);
        sources.version = version;
        Ok(sources)
    }
    fn from_sources(
        value: &Value,
        username: &str,
        mut sites: Vec<Source>,
        lives: Vec<Source>,
    ) -> Self {
        if let Some(policies) = value["VerifiedHlsMirrors"].as_object() {
            for source in sites
                .iter_mut()
                .filter(|source| source.personal_revision.is_none())
            {
                source.mirrors = policies.get(&source.key).and_then(mirrors::Policy::load);
            }
        }
        let site = &value["SiteConfig"];
        let pages = site["SearchDownstreamMaxPage"]
            .as_u64()
            .or_else(|| value["search_max_page"].as_u64())
            .or_else(|| {
                std::env::var("NEXT_PUBLIC_SEARCH_MAX_PAGE")
                    .ok()?
                    .parse()
                    .ok()
            })
            .unwrap_or(5)
            .clamp(1, 50) as usize;
        let adult_access = SourceAccess::new(value, username).permits_adult();
        let include_filtered = adult_access && mixed_adult_categories(value);
        Self {
            username: username.to_owned(),
            sites,
            version: crate::config::version(value),
            lives,
            ttl: Duration::from_secs(
                value["cache_time"]
                    .as_u64()
                    .or_else(|| site["SiteInterfaceCacheTime"].as_u64())
                    .unwrap_or(7200)
                    .min(604800),
            ),
            verified_fill_profile: mirrors::FillProfile::load(site),
            pages,
            include_filtered,
            child: None,
        }
    }
    fn include_adult_categories(&self, source: &Source) -> bool {
        self.include_filtered || source.adult
    }
    fn permits_item(&self, source: &Source, row: &Value) -> bool {
        (self.include_adult_categories(source) || !cms::adult_item(row))
            && self
                .child
                .as_ref()
                .is_none_or(|child| cms::child_permits(&child.rules, source, row))
    }
    fn restrict_child(&mut self, rules: parental::SearchRules, session: String) {
        self.include_filtered = false;
        self.lives.clear();
        self.sites.retain(|source| {
            source.personal_revision.is_none()
                && rules.has_types()
                && source.child_allowed()
                && (!source.short_drama || rules.permits(parental::MediaType::ShortDrama))
        });
        self.child = Some(ChildCatalog { rules, session });
    }
    async fn recheck_child(&self, state: &AppState) -> Result<()> {
        if let Some(child) = &self.child {
            child
                .rules
                .verify_current(state, &self.username, &child.session)
                .await
                .map_err(|error| Failure(error.0, "儿童片库权限已更新，请刷新"))?;
        }
        Ok(())
    }
    fn check_search(&self, term: &str) -> Result<()> {
        if let Some(child) = &self.child
            && cms::variants(term)
                .iter()
                .any(|value| child.rules.blocks(value))
        {
            return Err(Failure(StatusCode::FORBIDDEN, parental::SEARCH_DENIED));
        }
        Ok(())
    }
    fn redact_result(&self, source: &Source, row: &mut Value) {
        if (self.child.is_some() || source.personal_revision.is_some())
            && let Some(fields) = row.as_object_mut()
        {
            fields.remove("episodes");
            fields.remove("episodes_titles");
            if self.child.is_some() {
                fields.remove("desc");
            }
        }
    }
    fn site(&self, key: &str) -> Result<&Source> {
        self.sites.iter().find(|s| s.key == key).ok_or(BAD_SOURCE)
    }
    fn live(&self, key: &str) -> Result<&Source> {
        self.lives
            .iter()
            .find(|s| s.key == key)
            .ok_or(Failure(StatusCode::NOT_FOUND, "频道信息未找到"))
    }
}

impl axum::extract::FromRequestParts<AppState> for Sources {
    type Rejection = Failure;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self> {
        let user = parts
            .extensions
            .get::<crate::account::User>()
            .ok_or(Failure(StatusCode::UNAUTHORIZED, "Unauthorized"))?;
        let mut expected_version = None;
        for (key, value) in
            url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
        {
            match key.as_ref() {
                "expectedUser" if value != user.username => {
                    return Err(Failure(StatusCode::CONFLICT, "Active account changed"));
                }
                "expectedConfigVersion" => expected_version = Some(value),
                _ => {}
            }
        }
        let config = state
            .config()
            .await
            .map_err(|_| Failure(StatusCode::INTERNAL_SERVER_ERROR, "读取配置失败"))?;
        let mut sources = Self::for_user(state, &config, &user.username)
            .await
            .map_err(|err| Failure(err.0, "读取片源设置失败"))?;
        if expected_version.is_some_and(|version| version != sources.version) {
            return Err(Failure(
                StatusCode::PRECONDITION_FAILED,
                "Catalog configuration changed",
            ));
        }
        if user.role == "child" {
            let session = crate::account::session_digest(&parts.headers)
                .map_err(|error| Failure(error.0, "Unauthorized"))?;
            let rules = parental::SearchRules::load(state, &user.username)
                .await
                .map_err(|error| Failure(error.0, "读取搜索规则失败"))?;
            sources.restrict_child(rules, session);
        }
        Ok(sources)
    }
}

pub(crate) struct ChildLibrary(Sources);

impl ChildLibrary {
    pub(crate) async fn load(
        state: &AppState,
        user: &str,
        headers: &axum::http::HeaderMap,
    ) -> std::result::Result<Self, crate::Error> {
        let mut scope = Sources::for_user(state, &state.config().await?, user).await?;
        scope.restrict_child(
            parental::SearchRules::load(state, user).await?,
            crate::account::session_digest(headers)?,
        );
        Ok(Self(scope))
    }

    pub(crate) async fn recheck(&self, state: &AppState) -> std::result::Result<(), crate::Error> {
        self.0.recheck_child(state).await.map_err(Into::into)
    }

    pub(crate) async fn recheck_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        owner: &str,
    ) -> std::result::Result<(), crate::Error> {
        let child = self.0.child.as_ref().ok_or_else(crate::Error::forbidden)?;
        child
            .rules
            .verify_in(db, owner, &self.0.username, &child.session)
            .await
    }

    pub(crate) async fn permits(&self, state: &AppState, key: &str, value: &Value) -> bool {
        let Some((source, id)) = key.split_once('+') else {
            return false;
        };
        let Ok(site) = self.0.site(source) else {
            return false;
        };
        let Some(child) = &self.0.child else {
            return false;
        };
        if cms::validate_id(id).is_err()
            || value["title"]
                .as_str()
                .is_none_or(|title| child.rules.blocks(title))
        {
            return false;
        }
        cms::api_detail(state, site, self.0.ttl, id)
            .await
            .is_ok_and(|video| self.0.permits_item(site, &video))
    }

    pub(crate) async fn filter(
        &self,
        state: &AppState,
        rows: serde_json::Map<String, Value>,
    ) -> serde_json::Map<String, Value> {
        self.filter_by_key(state, rows, |key, _| Some(key)).await
    }

    pub(crate) async fn filter_by_key(
        &self,
        state: &AppState,
        rows: serde_json::Map<String, Value>,
        media_key: impl for<'a> Fn(&'a str, &'a Value) -> Option<&'a str> + Copy,
    ) -> serde_json::Map<String, Value> {
        use futures_util::{StreamExt, stream};
        let mut checks = stream::iter(rows.into_iter().map(|(key, value)| async move {
            self.permits(state, media_key(&key, &value)?, &value)
                .await
                .then_some((key, value))
        }))
        .buffer_unordered(8);
        let mut allowed = serde_json::Map::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while let Ok(Some(row)) = tokio::time::timeout_at(deadline, checks.next()).await {
            allowed.extend(row);
        }
        allowed
    }
}
#[derive(Clone)]
pub(crate) struct Catalog {
    pub(crate) metrics: crate::metrics::Metrics,
    cache: Arc<Mutex<CatalogCache>>,
    redis: Option<Arc<RedisCache>>,
    slots: Arc<Semaphore>,
    request_budget: Arc<Semaphore>,
    content_cursors: moka::future::Cache<String, Value>,
    relay: Arc<relay::Relay>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            redis: None,
            slots: Arc::new(Semaphore::new(24)),
            request_budget: Arc::new(Semaphore::new(256)),
            metrics: Default::default(),
            content_cursors: moka::future::Cache::builder()
                .max_capacity(2048)
                .time_to_live(std::time::Duration::from_secs(300))
                .build(),
            relay: Default::default(),
        }
    }
}
impl Catalog {
    pub(crate) async fn hls_probe_response(
        &self,
        source: &Source,
        address: Url,
        headers: axum::http::HeaderMap,
    ) -> std::result::Result<(Url, reqwest::Response), crate::Error> {
        let configured = url(&source.address)?;
        Ok(self
            .relay
            .response(
                source.personal_revision.is_none().then_some(&configured),
                &source.ua,
                address,
                Some(&headers),
            )
            .await?)
    }

    pub(crate) async fn library_response(
        &self,
        configured: &Url,
        address: Url,
        headers: &axum::http::HeaderMap,
    ) -> std::result::Result<reqwest::Response, crate::Error> {
        Ok(self
            .relay
            .response(Some(configured), DEFAULT_USER_AGENT, address, Some(headers))
            .await?
            .1)
    }
}

pub(crate) struct EpisodeAddress {
    pub(crate) episode_count: usize,
    pub(crate) year: Option<String>,
    pub(crate) douban_id: Option<u64>,
    pub(crate) episode_identity: Option<String>,
    pub(crate) title: String,
    pub(crate) source_revision: String,
    pub(crate) adult: bool,
    pub(crate) source: Source,
    pub(crate) address: Url,
}

impl EpisodeAddress {
    pub(crate) fn media_revision(&self) -> String {
        crate::catalog::media_revision(&self.address)
    }
}

pub(crate) fn media_revision(address: &Url) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(address.as_str().as_bytes()))
}

/// Same identity as the player uses to align independently ordered source catalogues.
fn episode_identity(video: &Value, index: usize) -> Option<String> {
    let count = video["episodes"].as_array()?.len();
    if index >= count {
        return None;
    }
    if count == 1 {
        return Some("single".into());
    }
    let labels = video["episodes_titles"].as_array()?;
    let label = episode_label(labels.get(index)?.as_str()?);
    if label.is_empty()
        || labels
            .iter()
            .take(count)
            .filter_map(Value::as_str)
            .filter(|value| episode_label(value) == label)
            .take(2)
            .count()
            != 1
    {
        return None;
    }
    Some(format!("label:{label}"))
}

fn episode_label(raw: &str) -> String {
    static SEASON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^s(?:eason\s*)?0*([0-9]+)[\s._-]*e(?:p(?:isode)?)?\s*0*([0-9]+)$")
            .expect("season/episode pattern")
    });
    static ORDINAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:第\s*|e(?:p(?:isode)?)?[.\s-]*)?0*([0-9]+)\s*(?:集|话|期)?$")
            .expect("episode ordinal pattern")
    });
    let normalized = raw.nfkc().collect::<String>().trim().to_lowercase();
    if let Some(m) = SEASON.captures(&normalized) {
        return format!("s{}e{}", &m[1], &m[2]);
    }
    if let Some(m) = ORDINAL.captures(&normalized) {
        return format!("e{}", &m[1]);
    }
    normalized
}

/// Resolve one episode's upstream address without requiring a direct-file extension.
pub(crate) async fn episode_address(
    state: &AppState,
    user: &str,
    source: &str,
    id: &str,
    episode: usize,
) -> std::result::Result<EpisodeAddress, crate::Error> {
    let input = state.config().await?;
    let cfg = Sources::for_user(state, &input, user).await?;
    let site = cfg.site(source)?;
    let index = episode
        .checked_sub(1)
        .ok_or_else(|| crate::Error::bad("Invalid episode"))?;
    cms::validate_id(id)?;
    let video = cms::lookup_detail(state, site, &cfg, id).await?;
    let adult = cms::adult_item(&video);
    if adult && !cfg.include_adult_categories(site) {
        return Err(crate::Error::forbidden());
    }
    let address = video["episodes"]
        .get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| crate::Error::bad("Episode is unavailable"))?;
    let address = url(address)?;
    Ok(EpisodeAddress {
        episode_count: video["episodes"].as_array().map_or(0, Vec::len),
        douban_id: video["douban_id"]
            .as_u64()
            .or_else(|| video["douban_id"].as_str()?.trim().parse().ok())
            .filter(|id| (1..=9_007_199_254_740_991).contains(id)),
        year: video["year"]
            .as_str()
            .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned),
        episode_identity: episode_identity(&video, index),
        title: video["title"]
            .as_str()
            .unwrap_or(id)
            .chars()
            .take(160)
            .collect(),
        source_revision: relay::fingerprint(site),
        adult,
        source: site.clone(),
        address,
    })
}

/// The user's visible source revisions, resolved before opening a cache write transaction.
/// Personal archives can only satisfy an explicitly selected source.
pub(crate) struct ArchiveAccess(Sources);

impl ArchiveAccess {
    pub(crate) async fn load(
        state: &AppState,
        config: &Value,
        user: &str,
    ) -> std::result::Result<Self, crate::Error> {
        Ok(Self(Sources::for_user(state, config, user).await?))
    }

    pub(crate) fn permits(&self, key: &str, revision: &str, adult: bool) -> bool {
        self.0.site(key).is_ok_and(|site| {
            relay::fingerprint(site) == revision
                && (!adult || self.0.include_adult_categories(site))
        })
    }

    pub(crate) fn public_source(&self, key: &str) -> bool {
        self.0
            .site(key)
            .is_ok_and(|site| site.personal_revision.is_none())
    }
}

pub(crate) async fn permits_video_archive(
    state: &AppState,
    user: &str,
    key: &str,
    source_revision: &str,
    adult: bool,
) -> std::result::Result<bool, crate::Error> {
    let config = state.config().await?;
    Ok(ArchiveAccess::load(state, &config, user)
        .await?
        .permits(key, source_revision, adult))
}
fn http_failure(err: reqwest::Error) -> Failure {
    if err.is_timeout() {
        TIMEOUT
    } else {
        Failure(StatusCode::BAD_GATEWAY, "资源站响应失败")
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .merge(personal::routes())
        .route("/api/sources", get(sources))
        .route("/api/source-test", get(diagnostics::probe))
        .route("/api/admin/performance", get(diagnostics::performance))
        .route(
            "/api/admin/playback-sources",
            get(diagnostics::assignable_sources),
        )
        .route("/api/source-test/sources", get(diagnostics::sources))
        .route("/api/source-weights", get(diagnostics::weights))
        .route(
            "/api/admin/live/refresh",
            axum::routing::post(diagnostics::refresh),
        )
        .route(
            "/api/admin/cache",
            get(diagnostics::stats).delete(diagnostics::clear),
        )
        .route("/api/source-browser/sites", get(sites))
        .route("/api/source-browser/categories", get(cms::category_list))
        .route("/api/source-browser/list", get(cms::list))
        .route("/api/source-browser/search", get(cms::browse_search))
        .route("/api/detail", get(cms::detail))
        .route("/api/search", get(search::search))
        .route("/api/search/ws", get(search::progressive))
        .route("/api/search/one", get(search::one))
        .route("/api/search/directories", get(directories::browse))
        .route("/api/search/resources", get(sources))
        .route("/api/search/suggestions", get(search::suggestions))
        .route("/api/search/quick", get(search::quick_titles))
        .route("/api/media/relay/{token}/{name}", get(relay::serve))
        .route("/api/live/sources", get(live::sources))
        .route("/api/live/channels", get(live::channels))
        .route("/api/live/merged", get(live::merged))
        .route("/api/live/epg", get(live::epg))
}
async fn sources(cfg: Sources) -> Result<Json<Value>> {
    Ok(Json(json!(
        cfg.sites.iter().map(Source::summary).collect::<Vec<_>>()
    )))
}
async fn sites(cfg: Sources) -> Result<Json<Value>> {
    Ok(Json(
        json!({"sources":cfg.sites.iter().map(Source::summary).collect::<Vec<_>>()}),
    ))
}

#[derive(Debug)]
pub(crate) struct TrackedSeries {
    pub(crate) title: String,
    pub(crate) source_name: String,
    pub(crate) episodes: usize,
    pub(crate) latest_episode: Option<usize>,
}

pub(crate) async fn tracked_series(
    state: &AppState,
    user: &str,
    source: &str,
    id: &str,
) -> std::result::Result<TrackedSeries, crate::Error> {
    cms::validate_id(id)?;
    let cfg = Sources::for_user(state, &state.config().await?, user).await?;
    let site = cfg.site(source)?;
    let detail = cms::lookup_detail(state, site, &cfg, id).await?;
    let unavailable = || crate::Error(StatusCode::NOT_FOUND, "暂无可播放剧集".into());
    if !cfg.permits_item(site, &detail) {
        return Err(unavailable());
    }
    let episodes = detail["episodes"]
        .as_array()
        .map(Vec::len)
        .filter(|&count| count > 0)
        .ok_or_else(unavailable)?;
    let title = detail["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(unavailable)?;
    let latest_episode = detail["episodes_titles"]
        .as_array()
        .and_then(|labels| numbered_latest_episode(labels, episodes));
    Ok(TrackedSeries {
        title: title.to_owned(),
        source_name: site.name.clone(),
        episodes,
        latest_episode,
    })
}

fn numbered_latest_episode(labels: &[Value], count: usize) -> Option<usize> {
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(?:第|e(?:p(?:isode)?)?)[\s.-]*)?([0-9]+)\s*[集话話期]?$")
            .expect("valid numbered episode pattern")
    });
    // Specials, missing labels and providers that reverse the playlist can break count-to-index mapping.
    (count > 0
        && labels.len() == count
        && labels.iter().enumerate().all(|(index, label)| {
            let Some(label) = label.as_str() else {
                return false;
            };
            let label: String = label.nfkc().collect();
            NUMBERED
                .captures(label.trim())
                .and_then(|captures| captures[1].parse::<usize>().ok())
                == Some(index + 1)
        }))
    .then_some(count)
}

pub(crate) async fn smart_detail(
    state: &AppState,
    user: &str,
    source: &str,
    id: &str,
    session: &str,
    slots: &Arc<Semaphore>,
) -> std::result::Result<Value, crate::Error> {
    cms::validate_id(id)?;
    let access = || async {
        let config = state.config().await?;
        let disabled = crate::plugins::disabled(state, user).await?;
        if disabled.contains("smart-source") {
            return Err(crate::Error::forbidden());
        }
        Sources::with_preferences(state, &config, user, &disabled).await
    };
    let cfg = access().await?;
    let site = cfg.site(source)?;
    let slot = slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| crate::Error(StatusCode::TOO_MANY_REQUESTS, "Busy".into()))?;
    // A slow source may finish after logout, preference changes, or an operator edit.
    let recheck = || async {
        crate::account::session_user(state, session).await?;
        let current = access().await?;
        let allowed = current.site(source)?;
        if site.address != allowed.address || site.detail != allowed.detail || site.ua != allowed.ua
        {
            return Err(BAD_SOURCE.into());
        }
        Ok::<_, crate::Error>(current)
    };
    let lookup =
        cms::lookup_detail_checked(state, site, &cfg, id, async { recheck().await.map(|_| ()) });
    let detail = cache::PROBE_SLOT.scope(Arc::new(slot), lookup).await?;
    let current = recheck().await?;
    let allowed = current.site(source)?;
    if !current.include_adult_categories(allowed) && cms::adult_item(&detail) {
        return Err(crate::Error(
            StatusCode::NOT_FOUND,
            "未找到匹配的视频源".into(),
        ));
    }
    Ok(state.catalog.relay.vod(&current, allowed, detail))
}
