use axum::{
    Json,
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
use crate::{AppState, Error};

struct Server<'a> {
    id: &'a str,
    name: &'a str,
    url: Url,
    user: &'a str,
    key: HeaderValue,
}

impl<'a> Server<'a> {
    fn from_config(value: &'a Value) -> Option<Self> {
        let id = value["id"].as_str()?;
        let user = value["user_id"].as_str()?;
        let url = http_url(value["url"].as_str()?)?;
        let key = value["api_key"].as_str()?.trim();
        if value["disabled"] == true
            || !identifier(id)
            || !identifier(user)
            || url.query().is_some()
            || key.is_empty()
        {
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
        })
    }
    fn request(&self, method: Method, path: &[&str]) -> Result<RequestBuilder> {
        let mut url = self.url.clone();
        url.path_segments_mut()
            .map_err(|_| upstream_error())?
            .pop_if_empty()
            .extend(path);
        Ok(client()?
            .request(method, url)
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

fn servers(config: &Value) -> impl Iterator<Item = Server<'_>> {
    config["emby"]["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Server::from_config)
}
fn server<'a>(config: &'a Value, source: &str) -> Result<Server<'a>> {
    servers(config)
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

pub(super) async fn sources(State(state): State<AppState>) -> Result<Json<Value>> {
    let config = state.config().await?;
    Ok(Json(json!(
        servers(&config)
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
    Path(source): Path<String>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    page(&fetch_json(server(&config, &source)?.user_get(&["Views"])?).await?)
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
    source: &str,
    query: Browse,
    search: Option<&str>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let srv = server(&config, source)?;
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
    Path(source): Path<String>,
    Query(query): Query<Browse>,
) -> Result<Json<Value>> {
    browse(&state, &source, query, None).await
}
pub(super) async fn search(
    State(state): State<AppState>,
    Path(source): Path<String>,
    Query(mut query): Query<Browse>,
) -> Result<Json<Value>> {
    let term = query.q.take().unwrap_or_default();
    let term = term.trim();
    if term.is_empty() || term.chars().count() > 200 {
        return Err(Error::bad("Enter a search term of up to 200 characters"));
    }
    browse(&state, &source, query, Some(term)).await
}

pub(super) async fn detail(
    State(state): State<AppState>,
    Path((source, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    let item = server(&config, &source)?.item(&id).await?;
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
    Path((source, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let config = state.config().await?;
    Ok(Json(json!(audio_tracks(
        &server(&config, &source)?.item(&id).await?
    ))))
}

#[derive(Deserialize)]
pub(super) struct Playback {
    audio: Option<u32>,
}

pub(super) async fn stream(
    State(state): State<AppState>,
    Path((source, id)): Path<(String, String)>,
    Query(query): Query<Playback>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let config = state.config().await?;
    let srv = server(&config, &source)?;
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
