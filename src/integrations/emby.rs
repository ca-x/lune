use std::collections::HashSet;

use axum::{
    Extension, Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use reqwest::RequestBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::{Result, client, fetch_json, http_url, identifier, upstream_error};
use crate::{AppState, Error, account::User, catalog::SourceAccess, plugins};

struct Server<'a> {
    id: &'a str,
    name: &'a str,
    url: Url,
    user: &'a str,
    key: HeaderValue,
    disabled: bool,
    adult: bool,
}

impl<'a> Server<'a> {
    fn from_config(value: &'a Value) -> Option<Self> {
        let id = value["id"].as_str()?;
        let user = value["user_id"].as_str()?;
        let url = http_url(value["url"].as_str()?)?;
        let key = value["api_key"].as_str()?.trim();
        if !identifier(id) || !identifier(user) || url.query().is_some() || key.is_empty() {
            return None;
        }
        let mut key = HeaderValue::from_str(key).ok()?;
        key.set_sensitive(true);
        Some(Self {
            id,
            name: value["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(id),
            user,
            url,
            key,
            disabled: value["disabled"] == true,
            adult: value["is_adult"] == true,
        })
    }
    fn endpoint(&self, path: &[&str]) -> Result<Url> {
        let mut url = self.url.clone();
        url.path_segments_mut()
            .map_err(|_| upstream_error())?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }
    fn request(&self, method: Method, path: &[&str]) -> Result<RequestBuilder> {
        Ok(client()?
            .request(method, self.endpoint(path)?)
            .header("X-Emby-Token", &self.key))
    }
    fn user_get(&self, tail: &[&str]) -> Result<RequestBuilder> {
        let mut path = vec!["Users", self.user];
        path.extend_from_slice(tail);
        self.request(Method::GET, &path)
    }
    async fn item(&self, id: &str) -> Result<Value> {
        check_id(id)?;
        let item = fetch_json(
            self.user_get(&["Items", id])?
                .query(&[("Fields", "Overview,MediaSources,MediaStreams,Genres")]),
        )
        .await?;
        if item["Id"].as_str() != Some(id) {
            return Err(upstream_error());
        }
        Ok(item)
    }
}

// Normal settings reads use a marker inside the token field. An explicit string is
// a new token. Restore the marker only for the saved server, base path and user.
fn sources_array(config: &Value) -> &[Value] {
    config
        .pointer("/emby/sources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
pub(crate) fn mask_emby_keys(config: &mut Value) {
    if let Some(rows) = config
        .pointer_mut("/emby/sources")
        .and_then(Value::as_array_mut)
    {
        for (slot, row) in rows.iter_mut().enumerate() {
            if row["api_key"].as_str().is_some_and(|s| !s.is_empty()) {
                row["api_key"] = json!({"stored":true, "slot":slot});
            }
        }
    }
}
fn restore_key(row: &mut Value, saved: &Value) -> Result<()> {
    if row["api_key"]["stored"] == true {
        let rows = sources_array(saved);
        let same = |s: &Value| {
            s["id"] == row["id"] && s["url"] == row["url"] && s["user_id"] == row["user_id"]
        };
        let key = row["api_key"]["slot"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|slot| rows.get(slot))
            .filter(|s| same(s))
            .or_else(|| rows.iter().find(|s| same(s)))
            .and_then(|s| s["api_key"].as_str())
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::bad("Enter an API token for this Emby server and user"))?;
        row["api_key"] = Value::String(key.to_owned());
    }
    Ok(())
}
pub(crate) fn restore_emby_keys(config: &mut Value, saved: &Value) -> Result<()> {
    if let Some(rows) = config
        .pointer_mut("/emby/sources")
        .and_then(Value::as_array_mut)
    {
        for row in rows {
            restore_key(row, saved)?;
        }
    }
    Ok(())
}
pub(super) async fn test_draft(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(mut draft): Json<Value>,
) -> Result<Json<Value>> {
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    if !draft.is_object() {
        return Err(Error::bad("Invalid Emby connection"));
    }
    restore_key(&mut draft, &state.config().await?)?;
    draft["disabled"] = false.into();
    let server = Server::from_config(&draft).ok_or_else(|| {
        Error::bad("Enter the Emby server address, source ID, user ID and API token")
    })?;
    let response = server
        .user_get(&["Views"])?
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| {
            Error(
                StatusCode::BAD_GATEWAY,
                "Cannot reach the Emby server".into(),
            )
        })?;
    if matches!(
        response.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Err(Error(
            StatusCode::BAD_GATEWAY,
            "Emby rejected the API token or user ID".into(),
        ));
    }
    let views = super::read_json_response(response).await?;
    if !views["Items"].is_array() {
        return Err(upstream_error());
    }
    let anonymous = client()?.get(server.endpoint(&["Users", server.user, "Views"])?);
    let authenticated = super::checks::requires_credentials(anonymous).await;
    Ok(Json(json!({"ok":true,"authenticated":authenticated})))
}

#[derive(Clone, Default)]
pub(crate) struct EmbyProviders;

impl EmbyProviders {
    fn servers<'a>(&self, config: &'a Value) -> impl Iterator<Item = Server<'a>> + use<'a> {
        let mut seen = HashSet::new();
        config["emby"]["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Server::from_config)
            .filter(move |server| seen.insert(server.id))
    }

    fn visible<'a>(
        &self,
        config: &'a Value,
        username: &str,
    ) -> impl Iterator<Item = Server<'a>> + use<'a> {
        let access = SourceAccess::new(config, username);
        self.servers(config)
            .filter(move |server| !server.disabled && access.permits_emby(server.id, server.adult))
    }

    pub(crate) fn source_options(&self, config: &Value) -> Vec<Value> {
        self.servers(config)
            .map(|server| json!({"key":server.id,"name":server.name,"disabled":server.disabled,"adult":server.adult}))
            .collect()
    }

    pub(crate) fn entries(&self, config: &Value, username: &str) -> Vec<plugins::Entry> {
        self.visible(config, username)
            .map(|server| plugins::Entry::emby(server.id, server.name, server.adult))
            .collect()
    }
}

async fn server<'a>(
    state: &AppState,
    user: &User,
    config: &'a Value,
    source: &str,
) -> Result<Server<'a>> {
    let providers = state.plugins.service::<EmbyProviders>()?;
    if !plugins::enabled(state, &user.username, &format!("emby:{source}")).await? {
        return Err(Error::forbidden());
    }
    providers
        .visible(config, &user.username)
        .find(|s| s.id == source)
        .ok_or_else(Error::forbidden)
}
fn check_id(id: &str) -> Result<()> {
    if identifier(id) {
        Ok(())
    } else {
        Err(Error::bad("Invalid Emby item ID"))
    }
}

pub(super) async fn sources(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let disabled = plugins::disabled(&state, &user.username).await?;
    let providers = state.plugins.service::<EmbyProviders>()?;
    Ok(Json(json!(
        providers
            .visible(&config, &user.username)
            .filter(|s| !disabled.contains(&format!("emby:{}", s.id)))
            .map(|s| json!({"id":s.id,"name":s.name}))
            .collect::<Vec<_>>()
    )))
}

fn summary(v: &Value) -> Option<Value> {
    let id = v["Id"].as_str().filter(|s| identifier(s))?;
    let name = v["Name"].as_str()?;
    let kind = v["Type"].as_str();
    let folder = v["IsFolder"] == true
        || matches!(
            kind,
            Some(
                "CollectionFolder"
                    | "Series"
                    | "Season"
                    | "MusicAlbum"
                    | "MusicArtist"
                    | "BoxSet"
                    | "Folder"
                    | "UserView"
            )
        );
    Some(json!({
        "id": id,
        "name": name,
        "kind": kind,
        "media": v["MediaType"].as_str(),
        "folder": folder,
        "year": v["ProductionYear"].as_u64(),
        "minutes": v["RunTimeTicks"].as_u64().map(|ticks| ticks / 600_000_000),
    }))
}
fn page(value: &Value) -> Result<Json<Value>> {
    let raw = value["Items"].as_array().ok_or_else(upstream_error)?;
    let items: Vec<_> = raw.iter().filter_map(summary).collect();
    Ok(Json(
        json!({"items":items,"total":value["TotalRecordCount"].as_u64().unwrap_or(raw.len() as u64)}),
    ))
}

pub(super) async fn views(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(source): Path<String>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let srv = server(&state, &user, &config, &source).await?;
    page(&fetch_json(srv.user_get(&["Views"])?).await?)
}

#[derive(Default, Deserialize)]
pub(super) struct Browse {
    parent: Option<String>,
    q: Option<String>,
    start: Option<u32>,
    limit: Option<u32>,
}

async fn browse(
    state: &AppState,
    user: &User,
    source: &str,
    query: Browse,
    search: Option<&str>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let srv = server(state, user, &config, source).await?;
    let mut request = srv.user_get(&["Items"])?.query(&[
        ("StartIndex", query.start.unwrap_or(0)),
        ("Limit", query.limit.unwrap_or(30).clamp(1, 100)),
    ]);
    if let Some(parent) = query.parent {
        check_id(&parent)?;
        request = request.query(&[("ParentId", parent)]);
    }
    if let Some(term) = search {
        request = request.query(&[
            ("Recursive", "true"),
            ("SearchTerm", term),
            (
                "IncludeItemTypes",
                "Movie,Series,Episode,Video,Audio,MusicAlbum,MusicVideo",
            ),
        ]);
    } else {
        request = request.query(&[("SortBy", "SortName"), ("SortOrder", "Ascending")]);
    }
    page(&fetch_json(request).await?)
}
pub(super) async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(source): Path<String>,
    Query(query): Query<Browse>,
) -> Result<Json<Value>> {
    browse(&state, &user, &source, query, None).await
}
pub(super) async fn search(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(source): Path<String>,
    Query(mut query): Query<Browse>,
) -> Result<Json<Value>> {
    let term = query.q.take().unwrap_or_default();
    let term = term.trim();
    if term.is_empty() || term.chars().count() > 200 {
        return Err(Error::bad("Enter a search term of up to 200 characters"));
    }
    browse(&state, &user, &source, query, Some(term)).await
}

pub(super) async fn detail(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((source, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let item = server(&state, &user, &config, &source)
        .await?
        .item(&id)
        .await?;
    let mut info = summary(&item).ok_or_else(upstream_error)?;
    info["overview"] = json!(item["Overview"].as_str());
    info["genres"] = json!(
        item["Genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
    );
    Ok(Json(info))
}

fn audio_tracks(item: &Value) -> Vec<Value> {
    let streams = item
        .pointer("/MediaSources/0/MediaStreams")
        .and_then(Value::as_array)
        .or_else(|| item["MediaStreams"].as_array());
    streams
        .into_iter()
        .flatten()
        .filter(|stream| stream["Type"] == "Audio")
        .filter_map(|stream| {
            let index = stream["Index"].as_u64()?;
            Some(json!({
                "index": index,
                "title": stream["DisplayTitle"].as_str().or(stream["Title"].as_str()),
                "language": stream["Language"].as_str(),
                "codec": stream["Codec"].as_str(),
                "default": stream["IsDefault"] == true,
            }))
        })
        .collect()
}
pub(super) async fn audio(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((source, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    Ok(Json(json!(audio_tracks(
        &server(&state, &user, &config, &source)
            .await?
            .item(&id)
            .await?
    ))))
}

#[derive(Deserialize)]
pub(super) struct Playback {
    audio: Option<u32>,
}

pub(super) async fn stream(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((source, id)): Path<(String, String)>,
    Query(query): Query<Playback>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let config = state.config().await?;
    let srv = server(&state, &user, &config, &source).await?;
    let item = srv.item(&id).await?;
    let family = match item["MediaType"].as_str().or(item["Type"].as_str()) {
        Some("Audio") => "Audio",
        Some("Video" | "Movie" | "Episode" | "MusicVideo") => "Videos",
        _ => return Err(Error::bad("This item cannot be streamed")),
    };
    let mut request = if let Some(index) = query.audio {
        if family != "Videos" || !audio_tracks(&item).iter().any(|a| a["index"] == index) {
            return Err(Error::bad("Unknown audio track"));
        }
        srv.request(method.clone(), &[family, &id, "stream.mp4"])?
            .query(&[
                ("Static", "false"),
                ("AudioCodec", "aac"),
                ("VideoCodec", "h264"),
            ])
            .query(&[("AudioStreamIndex", index)])
    } else {
        srv.request(method.clone(), &[family, &id, "stream"])?
            .query(&[("Static", "true")])
    };
    if let Some(media) = item.pointer("/MediaSources/0/Id").and_then(Value::as_str) {
        request = request.query(&[("MediaSourceId", media)]);
    }
    request = request
        .query(&[("UserId", srv.user)])
        .header(header::ACCEPT_ENCODING, "identity");
    for h in [header::RANGE, header::IF_RANGE] {
        if let Some(value) = headers.get(&h) {
            request = request.header(h, value);
        }
    }
    let upstream = request.send().await.map_err(|_| upstream_error())?;
    let status = upstream.status();
    let mut response = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(range) = upstream.headers().get(header::CONTENT_RANGE) {
        response = response.header(header::CONTENT_RANGE, range)
    }
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return response.body(Body::empty()).map_err(Error::internal);
    }
    if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
        return Err(upstream_error());
    }
    let mime = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("application/octet-stream");
    let base = mime.split(';').next().unwrap_or_default().trim();
    if !(base.starts_with("audio/")
        || base.starts_with("video/")
        || matches!(
            base,
            "application/octet-stream" | "binary/octet-stream" | "multipart/byteranges"
        ))
    {
        return Err(upstream_error());
    }
    response = response.header(header::CONTENT_TYPE, mime);
    for h in [
        header::CONTENT_LENGTH,
        header::ACCEPT_RANGES,
        header::ETAG,
        header::LAST_MODIFIED,
    ] {
        if let Some(value) = upstream.headers().get(&h) {
            response = response.header(h, value);
        }
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(upstream.bytes_stream())
    };
    response.body(body).map_err(Error::internal)
}
