//! OpenList offline delivery and account-gated OpenList/Xiaoya file libraries.
use crate::{
    AppState, Error,
    account::{self, User},
    cloud_drives::{self, Provider},
    downloads::{self, Attempt, Delivery, DownloadProvider},
    plugins, storage,
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
    routing::{get, post, put},
};
use futures_util::future::BoxFuture;
use rutis::{Ctx, Plugin};
use sea_orm::{EntityTrait, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::Semaphore;
use url::Url;

pub(crate) const ID: &str = "openlist";
pub(crate) const XIAOYA: &str = "xiaoya";
const PAGE: usize = 60;
const MAX_BODY: usize = 1024 * 1024;
const CONFIGS: [&str; 2] = ["OpenListConfig", "XiaoyaConfig"];
type Reply = Result<Json<Value>, Error>;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Library {
    Openlist,
    Xiaoya,
}

impl Library {
    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            ID => Ok(Self::Openlist),
            XIAOYA => Ok(Self::Xiaoya),
            _ => Err(missing()),
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Openlist => ID,
            Self::Xiaoya => XIAOYA,
        }
    }
    fn config(self) -> &'static str {
        match self {
            Self::Openlist => CONFIGS[0],
            Self::Xiaoya => CONFIGS[1],
        }
    }
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Instance {
    id: String,
    name: String,
    url: String,
    #[serde(default)]
    token: String,
    library_path: String,
    #[serde(default)]
    download_path: String,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    shared: bool,
    #[serde(default)]
    disabled: bool,
}

fn base(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || url.authority().contains('@')
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.path_segments_mut().ok()?.pop_if_empty().push("");
    Some(url)
}

fn clean_segment(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 512
        && part != "."
        && part != ".."
        && !part.contains(['/', '\\'])
        && !part.chars().any(char::is_control)
}

fn folder(path: &str) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    path.len() <= 2048 && (path.is_empty() || path.split('/').all(clean_segment))
}

fn target(root: &str, relative: &str) -> Result<String, Error> {
    if relative.is_empty() {
        return Ok(root.into());
    }
    if relative.len() > 2048 || !relative.split('/').all(clean_segment) {
        return Err(Error::bad("Invalid library path"));
    }
    Ok(format!("{}/{relative}", root.trim_end_matches('/')))
}

fn from_config(value: &Value, library: Library) -> Result<Vec<Instance>, Error> {
    let Some(config) = value.get(library.config()) else {
        return Ok(vec![]);
    };
    let rows = config
        .get("instances")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::bad("Expected a library instance list"))?;
    let items: Vec<Instance> = rows
        .iter()
        .cloned()
        .map(serde_json::from_value)
        .collect::<Result<_, _>>()
        .map_err(|_| Error::bad("Invalid library instance"))?;
    let mut seen = HashSet::new();
    if items.len() > 32
        || items.iter().any(|item| {
            !seen.insert(&item.id)
                || item.id.is_empty()
                || item.id.len() > 128
                || !item
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                || item.name.trim().is_empty()
                || item.name.len() > 256
                || item.name.chars().any(char::is_control)
                || item.url.len() > 2048
                || base(&item.url).is_none()
                || !folder(&item.library_path)
                || item.token.len() > 4096
                || HeaderValue::from_str(&item.token).is_err()
                || (!item.download_path.is_empty()
                    && (library.id() != ID
                        || !folder(&item.download_path)
                        || item.tool.trim().is_empty()
                        || item.tool.len() > 128
                        || item.tool.chars().any(char::is_control)))
        })
    {
        return Err(Error::bad(
            "Check library names, addresses, credentials and folders",
        ));
    }
    Ok(items)
}

pub(crate) fn validate(config: &Value) -> Result<(), Error> {
    for library in [Library::Openlist, Library::Xiaoya] {
        from_config(config, library)?;
    }
    Ok(())
}

pub(crate) fn mask(config: &mut Value) {
    for key in CONFIGS {
        if let Some(rows) = config
            .get_mut(key)
            .and_then(|v| v.get_mut("instances"))
            .and_then(Value::as_array_mut)
        {
            for row in rows {
                if let Some(fields) = row.as_object_mut()
                    && fields
                        .get("token")
                        .and_then(Value::as_str)
                        .is_some_and(|token| !token.is_empty())
                {
                    fields.insert("token".into(), json!({"stored":true}));
                }
            }
        }
    }
}

pub(crate) fn restore(config: &mut Value, previous: &Value) -> Result<(), Error> {
    for key in CONFIGS {
        if let Some(rows) = config
            .get_mut(key)
            .and_then(|v| v.get_mut("instances"))
            .and_then(Value::as_array_mut)
        {
            for row in rows {
                if row["token"]["stored"] != true {
                    continue;
                }
                let token = previous[key]["instances"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|saved| saved["id"] == row["id"] && saved["url"] == row["url"])
                    .and_then(|saved| saved["token"].as_str())
                    .filter(|token| !token.is_empty())
                    .ok_or_else(|| {
                        Error::bad("Re-enter the token for the changed library address")
                    })?;
                row["token"] = token.into();
            }
        }
    }
    validate(config)
}

fn available(
    config: &Value,
    state: &AppState,
    user: &User,
    library: Library,
) -> Result<Vec<Instance>, Error> {
    Ok(from_config(config, library)?
        .into_iter()
        .filter(|instance| !instance.disabled && (user.username == state.owner || instance.shared))
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Scope {
    pub(crate) expected_user: String,
    #[serde(default)]
    pub(crate) path: String,
    page: Option<usize>,
    pub(crate) instance: Option<String>,
    pub(crate) cursor: Option<String>,
    #[serde(default)]
    pub(crate) available_only: bool,
}

pub(crate) async fn require_access(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    plugin: &str,
) -> Result<(), Error> {
    if user.username != scope.expected_user {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    account::require_live_session(&state.db, &user.username, headers).await?;
    if !plugins::enabled(state, &user.username, plugin).await? {
        return Err(Error::forbidden());
    }
    Ok(())
}

async fn authorize(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    scope: &Scope,
    library: Library,
) -> Result<Vec<Instance>, Error> {
    require_access(state, user, headers, scope, library.id()).await?;
    available(&state.config().await?, state, user, library)
}

fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "Library instance unavailable".into())
}
fn find(instances: Vec<Instance>, id: &str) -> Result<Instance, Error> {
    instances
        .into_iter()
        .find(|instance| instance.id == id)
        .ok_or_else(missing)
}
fn upstream() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Library service unavailable".into(),
    )
}

static HTTP: LazyLock<reqwest::Result<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(15))
        .build()
});

async fn api(instance: &Instance, path: &str, body: Value) -> Result<Value, Error> {
    static SLOTS: Semaphore = Semaphore::const_new(16);
    let _slot = SLOTS
        .try_acquire()
        .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "Library service busy".into()))?;
    let endpoint = base(&instance.url)
        .and_then(|base| base.join(path).ok())
        .ok_or_else(upstream)?;
    let client = HTTP.as_ref().map_err(|_| upstream())?;
    let mut request = client.post(endpoint).json(&body);
    if !instance.token.is_empty() {
        request = request.header(header::AUTHORIZATION, &instance.token);
    }
    let mut response = request.send().await.map_err(|_| upstream())?;
    if response.status().is_client_error() {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Library service rejected the request".into(),
        ));
    }
    if !response.status().is_success() {
        return Err(upstream());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| upstream())? {
        if chunk.len() > MAX_BODY - bytes.len() {
            return Err(upstream());
        }
        bytes.extend_from_slice(&chunk);
    }
    let response: Value = serde_json::from_slice(&bytes).map_err(|_| upstream())?;
    match response["code"].as_u64() {
        Some(200) => Ok(response),
        Some(400..=499) => Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Library service rejected the request".into(),
        )),
        _ => Err(upstream()),
    }
}

async fn libraries(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<String>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    if let Ok(provider) = Provider::parse(&library) {
        return cloud_drives::instances(&state, &user, &headers, &scope, provider).await;
    }
    let items = authorize(&state, &user, &headers, &scope, Library::parse(&library)?).await?;
    Ok(Json(
        json!({"instances":items.iter().map(|item| json!({"id":item.id,"name":item.name})).collect::<Vec<_>>()}),
    ))
}

pub(crate) fn video_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        "mkv" => Some("video/x-matroska"),
        _ => None,
    }
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<String>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    if let Ok(provider) = Provider::parse(&library) {
        return cloud_drives::list(&state, &user, &headers, &scope, provider).await;
    }
    let library = Library::parse(&library)?;
    let id = scope.instance.as_deref().ok_or_else(missing)?;
    let instance = find(
        authorize(&state, &user, &headers, &scope, library).await?,
        id,
    )?;
    let path = target(&instance.library_path, &scope.path)?;
    let page = scope.page.unwrap_or(1);
    if !(1..=10000).contains(&page) {
        return Err(Error::bad("Invalid library page"));
    }
    let data = api(
        &instance,
        "api/fs/list",
        json!({"path":path,"page":page,"per_page":PAGE}),
    )
    .await?;
    if instance
        != find(
            authorize(&state, &user, &headers, &scope, library).await?,
            id,
        )?
    {
        return Err(missing());
    }
    let records: Vec<_> = data["data"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .take(PAGE)
        .filter_map(|row| {
            let name = row["name"].as_str().filter(|name| clean_segment(name))?;
            let dir = row["is_dir"].as_bool()?;
            let video = !dir && video_type(name).is_some();
            (dir || video).then(|| json!({"name":name,"folder":dir,"size":row["size"].as_u64()}))
        })
        .collect();
    let next = data["data"]["total"]
        .as_u64()
        .is_some_and(|total| total > (page * PAGE) as u64)
        && page < 10000;
    Ok(Json(json!({"items":records,"next":next})))
}

async fn play(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<String>,
    Query(scope): Query<Scope>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Error> {
    if let Ok(provider) = Provider::parse(&library) {
        return cloud_drives::play(&state, &user, &headers, &scope, provider, method).await;
    }
    let library = Library::parse(&library)?;
    let id = scope.instance.as_deref().ok_or_else(missing)?;
    let instance = find(
        authorize(&state, &user, &headers, &scope, library).await?,
        id,
    )?;
    let content_type =
        video_type(&scope.path).ok_or_else(|| Error::bad("Unsupported video file"))?;
    let path = target(&instance.library_path, &scope.path)?;
    let data = api(&instance, "api/fs/get", json!({"path":path})).await?;
    if data["data"]["is_dir"] != false {
        return Err(missing());
    }
    let root = base(&instance.url).ok_or_else(upstream)?;
    let address = data["data"]["raw_url"]
        .as_str()
        .and_then(|raw| root.join(raw).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https") && !url.authority().contains('@'))
        .ok_or_else(upstream)?;
    if instance
        != find(
            authorize(&state, &user, &headers, &scope, library).await?,
            id,
        )?
    {
        return Err(missing());
    }
    let response = state
        .catalog
        .library_response(&root, address, &headers)
        .await?;
    if !matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
    ) {
        return Err(upstream());
    }
    if response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/") || v.starts_with("application/json"))
    {
        return Err(upstream());
    }
    if instance
        != find(
            authorize(&state, &user, &headers, &scope, library).await?,
            id,
        )?
    {
        return Err(missing());
    }
    let mut body = Response::builder()
        .status(response.status())
        .header(header::CONTENT_TYPE, content_type);
    for key in [
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::ETAG,
        header::LAST_MODIFIED,
    ] {
        if let Some(value) = response.headers().get(&key) {
            body = body.header(key, value);
        }
    }
    body.body(Body::from_stream(response.bytes_stream()))
        .map_err(|_| upstream())
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/file-library/{library}/instances",
            get(libraries).post(cloud_drives::create),
        )
        .route(
            "/api/file-library/{library}/instances/{instance}",
            put(cloud_drives::update).delete(cloud_drives::disconnect),
        )
        .route(
            "/api/file-library/dropbox/authorize",
            post(cloud_drives::begin_dropbox),
        )
        .route("/api/file-library/{library}/list", get(list))
        .route("/api/file-library/{library}/play", get(play))
        .route(
            "/api/downloads/openlist",
            get(openlist_settings).put(save_openlist_settings),
        )
        .route(
            "/api/downloads/openlist/directories",
            get(download_directories),
        )
}

async fn download_directories(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    let id = scope.instance.as_deref().ok_or_else(missing)?;
    let instance = find(
        authorize(&state, &user, &headers, &scope, Library::Openlist).await?,
        id,
    )?;
    if instance.download_path.is_empty() {
        return Err(missing());
    }
    let path = target(&instance.download_path, &scope.path)?;
    let page = scope.page.unwrap_or(1);
    if !(1..=10000).contains(&page) {
        return Err(Error::bad("Invalid directory page"));
    }
    let data = api(
        &instance,
        "api/fs/list",
        json!({"path":path,"page":page,"per_page":PAGE}),
    )
    .await?;
    if instance
        != find(
            authorize(&state, &user, &headers, &scope, Library::Openlist).await?,
            id,
        )?
    {
        return Err(missing());
    }
    let rows: Vec<_> = data["data"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .take(PAGE)
        .filter(|row| row["is_dir"] == true)
        .filter_map(|row| row["name"].as_str().filter(|name| clean_segment(name)))
        .collect();
    let next = page < 10000
        && data["data"]["total"]
            .as_u64()
            .is_some_and(|total| total > (page * PAGE) as u64);
    Ok(Json(
        json!({"root":instance.download_path,"directories":rows,"next":next}),
    ))
}

fn settings_view(mut config: Value) -> Value {
    let revision = crate::config::version(&config);
    mask(&mut config);
    let mut fragment = json!({});
    if let Some(value) = config.get("OpenListConfig") {
        fragment["OpenListConfig"] = value.clone();
    }
    json!({"revision": revision, "config": fragment})
}

async fn openlist_settings(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
) -> Reply {
    authorize(&state, &user, &headers, &scope, Library::Openlist).await?;
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    Ok(Json(settings_view(state.config().await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsEdit {
    #[serde(rename = "OpenListConfig")]
    config: Value,
}

async fn save_openlist_settings(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<Scope>,
    headers: HeaderMap,
    Json(edit): Json<SettingsEdit>,
) -> Reply {
    authorize(&state, &user, &headers, &scope, Library::Openlist).await?;
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    if !plugins::preferences::enabled(&tx, &user.username, ID).await? {
        return Err(Error::forbidden());
    }
    let previous = storage::locked_config(&tx).await?;
    let version = headers.get(header::IF_MATCH).ok_or(Error(
        StatusCode::PRECONDITION_REQUIRED,
        "Library revision required".into(),
    ))?;
    if version.as_bytes() != crate::config::version(&previous).as_bytes() {
        return Err(Error(
            StatusCode::PRECONDITION_FAILED,
            "Library settings changed".into(),
        ));
    }
    let mut next = previous.clone();
    next["OpenListConfig"] = edit.config;
    restore(&mut next, &previous)?;
    storage::save_config(&tx, &next).await?;
    tx.commit().await?;
    Ok(Json(settings_view(next)))
}

pub(crate) struct OpenListPlugin;
impl Plugin for OpenListPlugin {
    type Deps = Arc<downloads::Downloads>;
    fn name(&self) -> &str {
        ID
    }
    async fn apply(&self, ctx: &Ctx, _: Self::Deps) -> rutis::Result {
        downloads::install(ctx, Arc::new(OpenListPlugin))
    }
}

fn safe_magnet(raw: &str) -> Result<String, Error> {
    let mut result =
        downloads::delivery_magnet(raw).ok_or_else(|| Error::bad("Invalid magnet link"))?;
    result.push_str("&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce");
    Ok(result)
}

async fn resolve_download(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
    delivery: &Delivery<'_>,
) -> Result<Instance, Error> {
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    if !storage::entities::viewer::Entity::find_by_id(&user.username)
        .one(&tx)
        .await?
        .is_some_and(|viewer| !viewer.banned)
    {
        return Err(Error::forbidden());
    }
    account::lock_live_session(&tx, &user.username, headers).await?;
    delivery.origin.check(&tx, &user.username).await?;
    if !plugins::preferences::enabled(&tx, &user.username, ID).await? {
        return Err(Error::forbidden());
    }
    let item = find(
        available(
            &storage::locked_config(&tx).await?,
            state,
            user,
            Library::Openlist,
        )?,
        delivery.instance,
    )?;
    if item.download_path.is_empty() {
        return Err(missing());
    }
    tx.commit().await?;
    Ok(item)
}

impl DownloadProvider for OpenListPlugin {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "OpenList"
    }
    fn instances<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        _: &'a HeaderMap,
    ) -> BoxFuture<'a, Result<Vec<downloads::Instance>, Error>> {
        Box::pin(async move {
            Ok(
                available(&state.config().await?, state, user, Library::Openlist)?
                    .into_iter()
                    .filter(|item| !item.download_path.is_empty())
                    .map(|item| downloads::Instance {
                        id: item.id,
                        name: item.name,
                        browse_directories: true,
                    })
                    .collect(),
            )
        })
    }
    fn submit<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        headers: &'a HeaderMap,
        delivery: Delivery<'a>,
    ) -> BoxFuture<'a, Result<Attempt, Error>> {
        Box::pin(async move {
            let magnet = safe_magnet(delivery.magnet)?;
            let item = resolve_download(state, user, headers, &delivery).await?;
            let path = target(&item.download_path, delivery.directory.unwrap_or_default())?;
            if delivery.directory.is_some_and(|path| !path.is_empty()) {
                let data = api(&item, "api/fs/get", json!({"path":path})).await?;
                if data["data"]["is_dir"] != true
                    || item != resolve_download(state, user, headers, &delivery).await?
                {
                    return Err(missing());
                }
            }
            let result = api(
                &item,
                "api/fs/add_offline_download",
                json!({"path":path,"urls":[magnet],"tool":item.tool}),
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                if error.0.is_server_error() {
                    Error(
                        StatusCode::BAD_GATEWAY,
                        "openlist_submission_unconfirmed".into(),
                    )
                } else {
                    error
                }
            });
            Ok(Attempt {
                instance: item.name,
                result,
            })
        })
    }
}
