//! GitHub is a distribution channel. A pinned LUNE author key authenticates the catalog.
pub(crate) mod content;
pub(crate) mod hls;
mod runtime;
#[cfg(test)]
mod tests;
mod transfer;
pub(crate) mod updates;

use std::{collections::BTreeMap, sync::LazyLock, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{delete, get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::Mutex,
    time::{Instant, timeout, timeout_at},
};

use crate::{
    AppState, Error,
    account::{User, licensing::verify_detached},
    plugins::ViewerCheck,
};
pub(crate) use runtime::{Module, Runtime};

const REPOSITORY: &str = "ca-x/lune-plugins-releases";
const CATALOG: &str = "plugins.json";
const SIGNATURE: &str = "plugins.json.sig";
const CERTIFICATE: &str = "plugin-key.json";
const CERT_SIGNATURE: &str = "plugin-key.json.sig";
const MANIFEST_LIMIT: usize = 256 * 1024;
const BINARY_LIMIT: usize = 16 * 1024 * 1024;
const MAX_PLUGINS: usize = 64;
const CATALOG_TTL: Duration = Duration::from_secs(5 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(15);
const MANUAL_REFRESH_AFTER: Duration = Duration::from_secs(10);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(12);
const CERT_CONTEXT: &[u8] = b"LUNE plugin repository signing key v1\0";
const CATALOG_CONTEXT: &[u8] = b"LUNE plugin release catalog v1\0";
pub(crate) const HLS: &str = "hls-ad-filter";
pub(crate) const CONTENT: &str = "content-source";
const PARENTAL: &str = "parental-control";

fn market_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .read_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && (attempt
                    .previous()
                    .first()
                    .is_some_and(|first| first.origin() == url.origin())
                    || matches!(
                        url.host_str(),
                        Some(
                            "github.com"
                                | "api.github.com"
                                | "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                        )
                    ))
            {
                attempt.follow()
            } else {
                attempt.error("unexpected GitHub release redirect")
            }
        }))
        .user_agent("LUNE Plugin Market")
}
static HTTP: LazyLock<reqwest::Client> =
    LazyLock::new(|| market_builder().build().expect("plugin HTTP client"));

#[derive(Clone, Deserialize, Serialize)]
struct Plugin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    id: String,
    name: String,
    description: String,
    version: Option<String>,
    license: Requirement,
    binaries: BTreeMap<String, Binary>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Requirement {
    Free,
    Professional,
}

impl Requirement {
    fn available(self, professional: bool) -> bool {
        matches!(self, Self::Free) || professional
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Binary {
    name: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Catalog {
    api: u32,
    repository: String,
    tag: String,
    plugins: Vec<Plugin>,
}

#[derive(Deserialize)]
struct Certificate {
    repository: String,
    key: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Proof {
    catalog: Vec<u8>,
    signature: Vec<u8>,
    certificate: Vec<u8>,
    certificate_signature: Vec<u8>,
}

#[derive(Clone, Serialize)]
struct Listing {
    #[serde(skip)]
    page: Option<String>,
    id: String,
    name: String,
    description: String,
    repository: String,
    release: String,
    version: String,
    supported: bool,
    license: Requirement,
    update_available: bool,
}

#[derive(Clone, Copy)]
enum Capability {
    Content,
    Hls,
    Parental,
}

impl Capability {
    fn supported(id: &str) -> Option<Self> {
        match id {
            HLS => Some(Self::Hls),
            PARENTAL => Some(Self::Parental),
            CONTENT => Some(Self::Content),
            _ => None,
        }
    }
}

fn invalid() -> Error {
    Error::upstream("Plugin signature or release metadata is invalid")
}

fn valid_repository(value: &str) -> bool {
    value.split_once('/').is_some_and(|(owner, name)| {
        [owner, name].into_iter().all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    })
}

fn valid_filename(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 140
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn version(tag: &str) -> Option<semver::Version> {
    let version = semver::Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.build.is_empty() && version.pre.is_empty()).then_some(version)
}

fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Proof {
    fn verify(&self) -> Result<Catalog, Error> {
        if !verify_detached(
            &[CERT_CONTEXT, &self.certificate].concat(),
            &self.certificate_signature,
        ) {
            return Err(invalid());
        }
        let certificate: Certificate =
            serde_json::from_slice(&self.certificate).map_err(|_| invalid())?;
        let encoding = STANDARD_NO_PAD
            .decode(certificate.key)
            .map_err(|_| invalid())?;
        let key =
            ed25519_dalek::VerifyingKey::from_bytes(&encoding.try_into().map_err(|_| invalid())?)
                .map_err(|_| invalid())?;
        let signature =
            ed25519_dalek::Signature::from_slice(&self.signature).map_err(|_| invalid())?;
        key.verify_strict(&[CATALOG_CONTEXT, &self.catalog].concat(), &signature)
            .map_err(|_| invalid())?;
        let catalog: Catalog = serde_json::from_slice(&self.catalog).map_err(|_| invalid())?;
        if catalog.api != 2
            || catalog.repository != certificate.repository
            || !valid_repository(&catalog.repository)
            || version(&catalog.tag).is_none()
            || catalog.plugins.is_empty()
            || catalog.plugins.len() > MAX_PLUGINS
        {
            return Err(invalid());
        }
        let mut ids = std::collections::HashSet::new();
        for entry in &catalog.plugins {
            if (entry.id == CONTENT && !matches!(entry.license, Requirement::Professional))
                || !valid_id(&entry.id)
                || !ids.insert(&entry.id)
                || entry.name.is_empty()
                || entry.name.len() > 160
                || entry.description.len() > 1000
                || entry
                    .page
                    .as_ref()
                    .is_some_and(|html| html.trim().is_empty() || html.len() > 64 * 1024)
                || entry
                    .version
                    .as_deref()
                    .is_some_and(|tag| version(tag).is_none())
                || entry.binaries.is_empty()
                || entry.binaries.values().any(|binary| {
                    !valid_filename(&binary.name)
                        || binary.sha256.len() != 64
                        || !binary.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                return Err(invalid());
            }
        }
        Ok(catalog)
    }
}

impl Catalog {
    fn listing(&self, plugin: &Plugin) -> Listing {
        Listing {
            id: plugin.id.clone(),
            name: plugin.name.clone(),
            description: plugin.description.clone(),
            page: plugin.page.clone(),
            repository: self.repository.clone(),
            release: self.tag.clone(),
            version: plugin.version.clone().unwrap_or_else(|| self.tag.clone()),
            supported: Capability::supported(&plugin.id).is_some()
                && plugin.binaries.contains_key(&platform()),
            license: plugin.license,
            update_available: false,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Network {
    download: Vec<String>,
    github_release: Vec<String>,
}
impl Network {
    async fn load(state: &AppState) -> Result<Self, Error> {
        crate::storage::setting_value(&state.db, "plugin_market_network")
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map(|v| v.unwrap_or_default())
            .map_err(Error::internal)
    }
    fn normalize(&mut self) -> Result<(), Error> {
        for (list, mirror) in [
            (&mut self.download, false),
            (&mut self.github_release, true),
        ] {
            if list.len() > 12 {
                return Err(Error::bad("Maximum 12 servers per list"));
            }
            for item in list.iter_mut() {
                *item = normalize_address(item, mirror)?;
            }
            let mut seen = std::collections::HashSet::new();
            list.retain(|v| seen.insert(v.clone()));
        }
        Ok(())
    }
}

fn normalize_address(item: &str, mirror: bool) -> Result<String, Error> {
    let url = url::Url::parse(item.trim()).map_err(|_| Error::bad("Invalid proxy URL"))?;
    if !url.has_host()
        || item.len() > 2048
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || !mirror && matches!(url.scheme(), "http" | "socks5" | "socks5h"))
        || (mirror && url.authority().contains('@'))
        || (!mirror && !matches!(url.path(), "" | "/"))
    {
        return Err(Error::bad("Invalid proxy URL"));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}
async fn read_network(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Network>, Error> {
    manage(&user, &check)?;
    Ok(Json(Network::load(&state).await?))
}
async fn write_network(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Json(mut network): Json<Network>,
) -> Result<Json<Network>, Error> {
    manage(&user, &check)?;
    network.normalize()?;
    crate::storage::save_setting(
        &state.db,
        "plugin_market_network",
        &serde_json::to_value(&network).map_err(Error::internal)?,
    )
    .await?;
    OFFICIAL_INDEX.expire().await;
    TOPIC_INDEX.expire().await;
    Ok(Json(network))
}
fn proxy_client(address: &str) -> Result<reqwest::Client, Error> {
    let proxy = reqwest::Proxy::all(address).map_err(|_| Error::bad("Invalid download proxy"))?;
    market_builder()
        .proxy(proxy)
        .build()
        .map_err(Error::internal)
}

async fn probe(address: String, mirror: bool) -> Option<u64> {
    const TARGET: &str = "https://www.cloudflare.com/cdn-cgi/trace";
    let (client, url) = if mirror {
        (HTTP.clone(), mirror_asset(&address, TARGET))
    } else {
        (proxy_client(&address).ok()?, TARGET.to_owned())
    };
    let started = Instant::now();
    let bytes = timeout(
        Duration::from_secs(8),
        fetch_with(&client, &url, 4096, None),
    )
    .await
    .ok()?
    .ok()?;
    let trace = std::str::from_utf8(&bytes).ok()?;
    (trace.lines().any(|line| line == "h=www.cloudflare.com")
        && trace.lines().any(|line| line.starts_with("colo=")))
    .then(|| started.elapsed().as_millis() as u64)
}

#[derive(Deserialize)]
struct ProbeList {
    mirror: bool,
    addresses: Vec<String>,
}

async fn test_network(
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Json(input): Json<ProbeList>,
) -> Result<Json<Vec<Option<u64>>>, Error> {
    manage(&user, &check)?;
    if !(1..=12).contains(&input.addresses.len()) {
        return Err(Error::bad("Expected 1 to 12 servers"));
    }
    let results = stream::iter(input.addresses)
        .map(|address| async move {
            let address = normalize_address(&address, input.mirror).ok()?;
            probe(address, input.mirror).await
        })
        .buffered(4)
        .collect()
        .await;
    Ok(Json(results))
}

async fn fetch(network: &Network, url: &str, limit: usize) -> Result<Vec<u8>, Error> {
    fetch_tracked(network, url, limit, None).await
}
fn mirror_asset(mirror: &str, url: &str) -> String {
    let base = mirror.trim_end_matches('/');
    let base = base.strip_suffix("/https://github.com").unwrap_or(base);
    format!("{base}/{url}")
}
fn asset_shape(url: &str, bytes: &[u8]) -> bool {
    if url.ends_with(".json") {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    } else if url.ends_with(".sig") {
        bytes.len() == 64
    } else if url.ends_with(".so") {
        bytes.starts_with(b"\x7fELF")
    } else {
        true
    }
}
async fn fetch_tracked(
    network: &Network,
    url: &str,
    limit: usize,
    progress: Option<&transfer::Progress>,
) -> Result<Vec<u8>, Error> {
    if url.starts_with("https://github.com/")
        && (url.contains("/releases/download/") || url.contains("/releases/latest/download/"))
    {
        for mirror in &network.github_release {
            if let Ok(bytes) = fetch_with(&HTTP, &mirror_asset(mirror, url), limit, progress).await
                && asset_shape(url, &bytes)
            {
                return Ok(bytes);
            }
        }
    }
    for proxy in &network.download {
        let client = proxy_client(proxy)?;
        if let Ok(bytes) = fetch_with(&client, url, limit, progress).await {
            return Ok(bytes);
        }
    }
    fetch_with(&HTTP, url, limit, progress).await
}
async fn fetch_with(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    progress: Option<&transfer::Progress>,
) -> Result<Vec<u8>, Error> {
    fn unavailable(error: reqwest::Error) -> Error {
        tracing::debug!(error = %error.without_url(), "Plugin repository request failed");
        Error::upstream("Plugin repository is unavailable")
    }
    if let Some(p) = progress {
        p.download(0, None);
    }
    let request = client.get(url);
    let request = if limit == BINARY_LIMIT {
        request.timeout(Duration::from_secs(600))
    } else {
        request
    };
    let mut response = request
        .try_clone()
        .expect("bodyless plugin request")
        .send()
        .await;
    if response
        .as_ref()
        .is_err_and(|error| error.is_connect() || error.is_timeout())
    {
        response = request.send().await;
    }
    let mut body = response
        .map_err(unavailable)?
        .error_for_status()
        .map_err(unavailable)?;
    if body
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(invalid());
    }
    let total = body.content_length();
    let mut data = Vec::new();
    while let Some(chunk) = body.chunk().await.map_err(unavailable)? {
        if chunk.len() > limit - data.len() {
            return Err(invalid());
        }
        data.extend_from_slice(&chunk);
        if let Some(p) = progress {
            p.download(data.len(), total);
        }
    }
    Ok(data)
}

async fn latest(network: &Network, repository: &str) -> Result<(Catalog, Proof), Error> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    if !valid_repository(repository) {
        return Err(Error::bad("Invalid GitHub repository"));
    }
    if !network.github_release.is_empty() {
        let base = format!("https://github.com/{repository}/releases/latest/download");
        if let Ok(verified) = read_catalog(network, repository, &base, None).await {
            return Ok(verified);
        }
    }
    let release: Release = serde_json::from_slice(
        &fetch(
            network,
            &format!("https://api.github.com/repos/{repository}/releases/latest"),
            MANIFEST_LIMIT,
        )
        .await?,
    )
    .map_err(|_| invalid())?;
    let tag = &release.tag_name;
    if version(tag).is_none() {
        return Err(invalid());
    }
    let base = format!("https://github.com/{repository}/releases/download/{tag}");
    read_catalog(network, repository, &base, Some(tag)).await
}

async fn read_catalog(
    network: &Network,
    repository: &str,
    base: &str,
    tag: Option<&str>,
) -> Result<(Catalog, Proof), Error> {
    let urls =
        [CATALOG, SIGNATURE, CERTIFICATE, CERT_SIGNATURE].map(|asset| format!("{base}/{asset}"));
    let (catalog, signature, certificate, certificate_signature) = tokio::try_join!(
        fetch(network, &urls[0], MANIFEST_LIMIT),
        fetch(network, &urls[1], 64),
        fetch(network, &urls[2], 4096),
        fetch(network, &urls[3], 64),
    )?;
    let proof = Proof {
        catalog,
        signature,
        certificate,
        certificate_signature,
    };
    let catalog = proof.verify()?;
    if !catalog.repository.eq_ignore_ascii_case(repository)
        || tag.is_some_and(|tag| catalog.tag != tag)
    {
        return Err(invalid());
    }
    Ok((catalog, proof))
}

async fn discover(network: &Network) -> Result<Vec<String>, Error> {
    #[derive(Deserialize)]
    struct Repositories {
        items: Vec<Repository>,
        incomplete_results: bool,
    }
    #[derive(Deserialize)]
    struct Repository {
        full_name: String,
    }
    let data = fetch(
        network,
        "https://api.github.com/search/repositories?q=topic%3Alune-plugins+is%3Apublic&per_page=20",
        1024 * 1024,
    )
    .await?;
    let found: Repositories = serde_json::from_slice(&data).map_err(|_| invalid())?;
    if found.incomplete_results {
        return Err(Error::upstream("Plugin repository search is incomplete"));
    }
    Ok(found
        .items
        .into_iter()
        .map(|item| item.full_name)
        .filter(|name| !name.eq_ignore_ascii_case(REPOSITORY))
        .collect())
}

fn manage(user: &User, check: &ViewerCheck) -> Result<(), Error> {
    check.verify(user)?;
    if user.role != "owner" {
        return Err(Error::forbidden());
    }
    Ok(())
}

#[derive(Default)]
struct CatalogSnapshot<T> {
    listings: T,
    checked_at: Option<Instant>,
    unavailable: bool,
}

#[derive(Default)]
struct CatalogCache<T>(Mutex<CatalogSnapshot<T>>);

impl<T: Clone> CatalogCache<T> {
    async fn get<F>(&self, refresh: bool, load: impl FnOnce(T) -> F) -> (T, bool)
    where
        F: Future<Output = Result<(T, bool), Error>>,
    {
        // One upstream refresh per source, even when multiple viewers request it.
        let mut snapshot = self.0.lock().await;
        let ttl = if refresh {
            MANUAL_REFRESH_AFTER
        } else if snapshot.unavailable {
            RETRY_AFTER
        } else {
            CATALOG_TTL
        };
        if snapshot.checked_at.is_none_or(|last| last.elapsed() >= ttl) {
            match timeout(CATALOG_TIMEOUT, load(snapshot.listings.clone())).await {
                Ok(Ok((listings, unavailable))) => {
                    snapshot.listings = listings;
                    snapshot.unavailable = unavailable;
                }
                Ok(Err(_)) | Err(_) => snapshot.unavailable = true,
            }
            snapshot.checked_at = Some(Instant::now());
        }
        (snapshot.listings.clone(), snapshot.unavailable)
    }

    async fn expire(&self) {
        self.0.lock().await.checked_at = None;
    }
}

type TopicCatalog = BTreeMap<String, Vec<Listing>>;
static OFFICIAL_INDEX: LazyLock<CatalogCache<Vec<Listing>>> = LazyLock::new(CatalogCache::default);
static TOPIC_INDEX: LazyLock<CatalogCache<TopicCatalog>> = LazyLock::new(CatalogCache::default);

async fn repository_listings(network: &Network, repository: &str) -> Result<Vec<Listing>, Error> {
    let (catalog, _) = latest(network, repository).await?;
    Ok(catalog
        .plugins
        .iter()
        .map(|plugin| catalog.listing(plugin))
        .collect())
}

async fn topic_listings(
    network: &Network,
    mut prior: TopicCatalog,
) -> Result<(TopicCatalog, bool), Error> {
    // Commit the repositories that finish even when another repository is slow.
    let deadline = Instant::now() + Duration::from_secs(10);
    let repos = discover(network).await?;
    prior.retain(|repo, _| repos.contains(repo));
    let mut releases = stream::iter(repos)
        .map(|repo| async move {
            let listings = repository_listings(network, &repo).await;
            (repo, listings)
        })
        .buffer_unordered(4);
    let mut unavailable = false;
    loop {
        match timeout_at(deadline, releases.next()).await {
            Ok(Some((repo, Ok(listings)))) => {
                prior.insert(repo, listings);
            }
            // Anyone can apply the topic. Only report a failed repository if
            // we have previously verified a catalog from it.
            Ok(Some((repo, Err(_)))) => unavailable |= prior.contains_key(&repo),
            Ok(None) => return Ok((prior, unavailable)),
            Err(_) => return Ok((prior, true)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Market {
    plugins: Vec<Listing>,
    installed: Vec<Listing>,
    licensed: bool,
    unavailable: bool,
    topic_unavailable: bool,
}

#[derive(Deserialize)]
struct MarketQuery {
    #[serde(flatten)]
    viewer: ViewerCheck,
    #[serde(default)]
    refresh: bool,
}

fn mark_updates(plugins: &mut [Listing], installed: &[Listing]) {
    for listing in plugins {
        listing.update_available = installed.iter().any(|entry| {
            entry.id == listing.id
                && entry.repository == listing.repository
                && version(&entry.version) < version(&listing.version)
        });
    }
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<MarketQuery>,
) -> Result<Json<Market>, Error> {
    query.viewer.verify(&user)?;
    let network = Network::load(&state).await?;
    let ((mut plugins, unavailable), (topic, topic_unavailable)) = tokio::join!(
        OFFICIAL_INDEX.get(query.refresh, |_| async {
            Ok((repository_listings(&network, REPOSITORY).await?, false))
        }),
        TOPIC_INDEX.get(query.refresh, |prior| topic_listings(&network, prior)),
    );
    plugins.extend(topic.into_values().flatten());
    plugins.sort_by(|a, b| (&a.id, &a.repository).cmp(&(&b.id, &b.repository)));
    let installed = state.plugins.market().list();
    mark_updates(&mut plugins, &installed);
    Ok(Json(Market {
        plugins,
        installed,
        licensed: state.licenses.professional_plugins(),
        unavailable,
        topic_unavailable,
    }))
}

#[derive(Deserialize)]
struct Install {
    repository: String,
    id: String,
    release: String,
    operation: Option<String>,
}

async fn install(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Json(input): Json<Install>,
) -> Result<Json<Listing>, Error> {
    manage(&user, &check)?;
    let capability = Capability::supported(&input.id)
        .ok_or_else(|| Error::bad("Plugin is unsupported by this LUNE version"))?;
    let network = Network::load(&state).await?;
    let (catalog, proof) = latest(&network, &input.repository).await?;
    if input.release != catalog.tag {
        if input.repository.eq_ignore_ascii_case(REPOSITORY) {
            OFFICIAL_INDEX.expire().await;
        } else {
            TOPIC_INDEX.expire().await;
        }
        return Err(Error::bad("Plugin release changed. Refresh the catalog."));
    }
    let plugin = catalog
        .plugins
        .iter()
        .find(|plugin| plugin.id == input.id)
        .ok_or_else(invalid)?;
    if !plugin
        .license
        .available(state.licenses.professional_plugins())
    {
        return Err(Error::forbidden());
    }
    let bytes = download(&network, &catalog, plugin, input.operation.as_deref()).await?;
    apply_install(
        &state,
        input.id,
        capability,
        plugin.license,
        proof,
        bytes,
        Origin::Market,
    )
    .await
}

async fn download(
    network: &Network,
    catalog: &Catalog,
    plugin: &Plugin,
    operation: Option<&str>,
) -> Result<Vec<u8>, Error> {
    let binary = plugin
        .binaries
        .get(&platform())
        .ok_or_else(|| Error::bad("Plugin does not support this platform"))?;
    let progress = transfer::start(operation).await?;
    let bytes = fetch_tracked(
        network,
        &format!(
            "https://github.com/{}/releases/download/{}/{}",
            catalog.repository, catalog.tag, binary.name
        ),
        BINARY_LIMIT,
        progress.as_deref(),
    )
    .await?;
    if let Some(progress) = progress {
        progress.verifying();
    }
    Ok(bytes)
}
enum Origin<'a> {
    Upload,
    Market,
    Automatic(&'a Listing),
}

async fn apply_install(
    state: &AppState,
    id: String,
    capability: Capability,
    license: Requirement,
    proof: Proof,
    bytes: Vec<u8>,
    origin: Origin<'_>,
) -> Result<Json<Listing>, Error> {
    let market = state.plugins.market();
    let _change = market.change().await;
    if !license.available(state.licenses.professional_plugins()) {
        return Err(Error::forbidden());
    }
    match origin {
        Origin::Automatic(old) => updates::check_current(state, old).await?,
        Origin::Upload => updates::forget(state, &id).await?,
        Origin::Market => (),
    }
    let runtime = market.clone();
    let row = tokio::task::spawn_blocking(move || runtime.install(&id, capability, proof, &bytes))
        .await
        .map_err(Error::internal)??;
    Ok(Json(row))
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<axum::http::StatusCode, Error> {
    manage(&user, &check)?;
    let market = state.plugins.market();
    let _change = market.change().await;
    updates::forget(&state, &id).await?;
    if id == PARENTAL && market.installed(&id) {
        // Disable child access and revoke sessions before removing the binary.
        crate::plugins::preferences::set_enabled(&state.db, &state.owner, &id, false, &headers)
            .await?;
    }
    let runtime = market.clone();
    tokio::task::spawn_blocking(move || runtime.remove(&id))
        .await
        .map_err(Error::internal)??;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub(crate) fn module(state: &AppState, id: &str) -> Option<std::sync::Arc<Module>> {
    state
        .plugins
        .market()
        .module(id, state.licenses.professional_plugins())
}

pub(crate) async fn hls_filter(
    state: &AppState,
    user: &str,
) -> Result<Option<std::sync::Arc<Module>>, Error> {
    let Some(filter) = module(state, HLS) else {
        return Ok(None);
    };
    Ok(crate::plugins::enabled(state, user, HLS)
        .await?
        .then_some(filter))
}

pub(crate) fn ad_skip_headers(
    response: axum::http::response::Builder,
    skipped: bool,
) -> axum::http::response::Builder {
    if skipped {
        response
            .header("x-lune-hls-ad-skipped", "1")
            .header("server-timing", "lune-ad-skipped")
    } else {
        response
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/market", get(list).post(install))
        .route(
            "/api/plugins/market/network",
            get(read_network).put(write_network),
        )
        .route("/api/plugins/market/{id}", delete(remove))
        .route("/api/plugins/market/network/test", post(test_network))
        .route(
            "/api/plugins/market/updates",
            get(updates::read).put(updates::write),
        )
        .merge(transfer::routes())
        .merge(hls::settings::routes())
        .merge(content::routes())
}
