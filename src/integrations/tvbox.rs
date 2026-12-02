use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Uri, header},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

use super::{Result, client, fetch_json, http_url, identifier, upstream_error};
use crate::{AppState, Error, account::User, catalog, storage::entities::viewer};
use sea_orm::EntityTrait;
use std::collections::HashSet;

const CONFIG_PATH: &str = "/api/tvbox/config";

struct Device<'a> {
    token: &'a str,
    base: Url,
    username: Option<&'a str>,
}
impl<'a> Device<'a> {
    fn configured(raw: &'a Value) -> Option<Self> {
        let cfg = &raw["tvbox"];
        if cfg["enabled"] != true {
            return None;
        }
        let token = cfg["device_token"].as_str()?;
        let base = http_url(cfg["public_url"].as_str()?)?;
        if token.len() < 32 || !identifier(token) || base.query().is_some() {
            return None;
        }
        let username = match cfg.get("username") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str().map(str::trim).filter(|s| !s.is_empty())?),
        };
        Some(Self {
            token,
            base,
            username,
        })
    }
    fn authenticate(raw: &'a Value, presented: Option<&str>) -> Result<Self> {
        let dev = Self::configured(raw).ok_or_else(Error::unauthorized)?;
        let supplied = presented
            .filter(|s| s.len() <= 160)
            .ok_or_else(Error::unauthorized)?;
        // Compare digests so that prefix timing cannot disclose the token one character at a time.
        if !bool::from(
            Sha256::digest(supplied.as_bytes()).ct_eq(&Sha256::digest(dev.token.as_bytes())),
        ) {
            return Err(Error::unauthorized());
        }
        Ok(dev)
    }
    fn url(&self, path: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| upstream_error())?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }
}

/// Validate changes without rejecting unrelated saves on legacy installations.
pub(crate) async fn validate_settings(
    db: &impl sea_orm::ConnectionTrait,
    raw: &Value,
) -> Result<()> {
    if raw["tvbox"]["enabled"] != true {
        return Ok(());
    }
    let device = Device::configured(raw)
        .ok_or_else(|| Error::bad("TVBox requires a valid site address and device token"))?;
    if let Some(username) = device.username
        && !viewer::Entity::find_by_id(username)
            .one(db)
            .await?
            .is_some_and(|user| !user.banned)
    {
        return Err(Error::bad("Choose an active account for TVBox"));
    }
    Ok(())
}

fn credentials<'a>(headers: &'a HeaderMap, query: Option<&'a str>) -> Option<&'a str> {
    if let Some(header) = headers.get(header::AUTHORIZATION) {
        let (scheme, token) = header.to_str().ok()?.split_once(' ')?;
        return scheme.eq_ignore_ascii_case("Bearer").then_some(token);
    }
    query
}

struct Site {
    key: String,
    name: String,
    url: Url,
    ua: String,
    include_adult_categories: bool,
}
impl Site {
    fn from_source(s: catalog::Source, allow_mixed: bool) -> Option<Self> {
        if matches!(s.key.as_str(), "." | "..")
            || s.key.chars().count() > 128
            || s.key.contains(['/', '\\'])
        {
            return None;
        }
        let url = http_url(&s.address)?;
        if url.path().to_ascii_lowercase().ends_with(".jar") {
            return None;
        }
        Some(Self {
            key: s.key,
            name: s.name,
            url,
            ua: s.ua,
            include_adult_categories: s.adult || allow_mixed,
        })
    }
}

impl Device<'_> {
    async fn sites(&self, state: &AppState, raw: &Value) -> Result<Vec<Site>> {
        if let Some(username) = self.username {
            let bound = viewer::Entity::find_by_id(username).one(&state.db).await?;
            if !bound.is_some_and(|user| !user.banned) {
                return Err(Error::forbidden());
            }
        }
        let sources = catalog::device_sites(state, raw, self.username).await?;
        let account_permits = self.username.map_or_else(
            || {
                raw["tvbox"]["showAdultContent"]
                    .as_bool()
                    .unwrap_or_else(|| raw["SiteConfig"]["ShowAdultContent"] == true)
            },
            |user| {
                raw["tvbox"]["showAdultContent"] != false
                    && catalog::SourceAccess::new(raw, user).permits_adult()
            },
        );
        let allow_mixed = account_permits && catalog::mixed_adult_categories(raw);
        Ok(sources
            .into_iter()
            .filter_map(|source| Site::from_source(source, allow_mixed))
            .collect())
    }
}

pub(super) async fn status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    let raw = state.config().await?;
    let dev = Device::configured(&raw);
    let summaries = if let Some(device) = &dev {
        let viewer_keys: HashSet<_> = catalog::cms_for_user(&state, &raw, &user.username)
            .await?
            .into_iter()
            .map(|s| s.key)
            .collect();
        device
            .sites(&state, &raw)
            .await?
            .into_iter()
            .filter(|s| viewer_keys.contains(&s.key))
            .map(|s| json!({"id":s.key,"name":s.name}))
            .collect()
    } else {
        Vec::new()
    };
    let config_url = dev
        .as_ref()
        .map(|d| d.url(&["api", "tvbox", "config"]))
        .transpose()?;
    Ok(Json(
        json!({"enabled":dev.is_some(),"sites":summaries,"config_path":CONFIG_PATH,"config_url":config_url.as_ref().map(Url::as_str)}),
    ))
}

#[derive(Deserialize)]
pub(super) struct Access {
    token: Option<String>,
}
pub(super) async fn config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(access): Query<Access>,
) -> Result<Json<Value>> {
    let raw = state.config().await?;
    let dev = Device::authenticate(&raw, credentials(&headers, access.token.as_deref()))?;
    let mut entries = Vec::new();
    for s in dev.sites(&state, &raw).await? {
        // Put credentials in the configured site's path: TVBox clients construct their own query string.
        let api = dev.url(&["api", "tvbox", "site", &s.key, dev.token])?;
        entries.push(json!({"key":s.key,"name":s.name,"type":1,"api":api.as_str(),"searchable":1,"quickSearch":1,"filterable":0}));
    }
    Ok(Json(json!({"sites":entries})))
}

#[derive(Deserialize)]
struct CmsQuery {
    ac: Option<String>,
    wd: Option<String>,
    pg: Option<u32>,
    ids: Option<String>,
    t: Option<String>,
}

impl CmsQuery {
    fn apply(&self, url: &mut Url) -> Result<()> {
        let ac = self.ac.as_deref().unwrap_or("list");
        if !matches!(ac, "list" | "detail" | "videolist") {
            return Err(Error::bad("Unknown CMS action"));
        }
        let mut query = url.query_pairs_mut();
        query.append_pair("ac", ac);
        if let Some(pg) = self.pg {
            query.append_pair("pg", &pg.max(1).to_string());
        }
        if let Some(term) = &self.wd {
            let term = term.trim();
            if term.is_empty() || term.chars().count() > 200 {
                return Err(Error::bad("Enter a search term of up to 200 characters"));
            }
            query.append_pair("wd", term);
        }
        if let Some(ids) = &self.ids {
            if ids.len() > 2048 || !ids.split(',').all(identifier) {
                return Err(Error::bad("Invalid CMS item IDs"));
            }
            query.append_pair("ids", ids);
        }
        if let Some(t) = &self.t {
            if !identifier(t) {
                return Err(Error::bad("Invalid CMS category"));
            }
            query.append_pair("t", t);
        }
        Ok(())
    }
}

fn project(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|&key| {
                let v = value.get(key)?;
                (v.is_string() || v.is_number() || v.is_boolean()).then(|| (key.into(), v.clone()))
            })
            .collect(),
    )
}
async fn cms(sites: Vec<Site>, source: &str, query: CmsQuery) -> Result<Json<Value>> {
    let mut site = sites
        .into_iter()
        .find(|s| s.key == source)
        .ok_or_else(Error::forbidden)?;
    query.apply(&mut site.url)?;
    let mut request = client()?.get(site.url);
    if !site.ua.is_empty() {
        request = request.header(header::USER_AGENT, site.ua)
    }
    let data = fetch_json(request).await?;
    if !data["class"].is_array() && !data["list"].is_array() {
        return Err(upstream_error());
    }
    let mut response = project(
        &data,
        &["code", "msg", "page", "pagecount", "limit", "total"],
    );
    if let Some(classes) = data["class"].as_array() {
        response["class"] = json!(
            classes
                .iter()
                .filter(|c| site.include_adult_categories
                    || !c["type_name"].as_str().is_some_and(catalog::adult_category))
                .map(|c| project(c, &["type_id", "type_pid", "type_name"]))
                .collect::<Vec<_>>()
        );
    }
    response["list"] = json!(
        data["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| site.include_adult_categories
                || !v["type_name"].as_str().is_some_and(catalog::adult_category))
            .map(|v| project(
                v,
                &[
                    "vod_id",
                    "vod_name",
                    "vod_pic",
                    "vod_remarks",
                    "type_id",
                    "type_name",
                    "vod_year",
                    "vod_area",
                    "vod_lang",
                    "vod_actor",
                    "vod_director",
                    "vod_content",
                    "vod_play_from",
                    "vod_play_url",
                    "vod_time",
                    "vod_duration",
                    "vod_score"
                ]
            ))
            .collect::<Vec<_>>()
    );
    Ok(Json(response))
}

#[derive(Deserialize)]
struct Search {
    source: String,
    wd: String,
    pg: Option<u32>,
}
pub(super) async fn search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(access): Query<Access>,
    uri: Uri,
) -> Result<Json<Value>> {
    let raw = state.config().await?;
    let dev = Device::authenticate(&raw, credentials(&headers, access.token.as_deref()))?;
    let Query(query) = Query::<Search>::try_from_uri(&uri)
        .map_err(|_| Error::bad("Expected source, wd and an optional page number"))?;
    cms(
        dev.sites(&state, &raw).await?,
        &query.source,
        CmsQuery {
            ac: Some("detail".into()),
            wd: Some(query.wd),
            pg: query.pg,
            ids: None,
            t: None,
        },
    )
    .await
}
pub(super) async fn site(
    State(state): State<AppState>,
    Path((source, token)): Path<(String, String)>,
    uri: Uri,
) -> Result<Json<Value>> {
    let raw = state.config().await?;
    let dev = Device::authenticate(&raw, Some(&token))?;
    let Query(query) =
        Query::<CmsQuery>::try_from_uri(&uri).map_err(|_| Error::bad("Invalid CMS query"))?;
    cms(dev.sites(&state, &raw).await?, &source, query).await
}
