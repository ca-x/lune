//! Adapt installed content providers to the catalogue's source, card and episode contracts.
use super::{AppState, Failure, Result, Source, UPSTREAM, Value, cms, json};
use crate::plugin_market::content::{Provider, invoke, providers};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Binding {
    user: Arc<str>,
    provider: Arc<str>,
}

pub(super) async fn sources(
    state: &AppState,
    user: &str,
) -> std::result::Result<Vec<Source>, crate::Error> {
    Ok(providers(state, user)
        .await?
        .into_iter()
        .map(|p| source(user, p))
        .collect())
}
fn source(user: &str, p: Provider) -> Source {
    Source {
        key: p.key(),
        name: p.name,
        adult: p.mature,
        weight: 50,
        personal_revision: Some(p.revision.into()),
        content: Some(Binding {
            user: user.into(),
            provider: p.id.into(),
        }),
        ..Default::default()
    }
}

async fn call(state: &AppState, site: &Source, op: &str, params: Value) -> Result<Value> {
    let binding = site.content.as_ref().ok_or(UPSTREAM)?;
    let (result, p) = invoke(state, &binding.user, &binding.provider, op, params)
        .await
        .map_err(|e| Failure(e.0, "内容源请求失败"))?;
    if Some(p.revision.as_str()) != site.personal_revision.as_deref() {
        return Err(Failure(
            axum::http::StatusCode::CONFLICT,
            "内容源已更新，请刷新",
        ));
    }
    Ok(result)
}
fn card(item: &Value) -> Option<Value> {
    let id = item["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 2048)?;
    let title = item["title"].as_str().filter(|s| !s.trim().is_empty())?;
    let category = match item["type"].as_str() {
        Some("movie") => "电影",
        Some("series") => "电视剧",
        Some("anime") => "动漫",
        Some("short") => "短剧",
        Some("variety") => "综艺",
        _ => "",
    };
    Some(
        json!({"vod_id":URL_SAFE_NO_PAD.encode(id),"vod_name":title,"vod_pic":item["cover"],"vod_year":item["year"],"vod_content":item["description"],"vod_remarks":item["subtitle"],"type_name":category,"is_adult":item["mature"]==true||cms::adult_item(item)}),
    )
}

pub(super) async fn payload(
    state: &AppState,
    site: &Source,
    params: &[(&str, &str)],
) -> Result<Value> {
    let get = |key| params.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    if get("ac") == Some("list") {
        let categories = call(state, site, "categories", json!({})).await?;
        let entries: Vec<_> = categories
            .as_array()
            .or_else(|| categories["items"].as_array())
            .into_iter()
            .flatten()
            .map(|c| json!({"type_id":c["id"],"type_name":c["label"],"is_adult":c["mature"]==true}))
            .collect();
        return Ok(json!({"class":entries}));
    }
    let page = get("pg").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
    if !(1..=100).contains(&page) {
        return Err(UPSTREAM);
    }
    let (op, mut args) = if let Some(term) = get("wd") {
        ("search", json!({"query":term}))
    } else {
        ("browse", json!({"categoryId":get("t")}))
    };
    let binding = site.content.as_ref().ok_or(UPSTREAM)?;
    let scope = json!([
        binding.user.as_ref(),
        site.key,
        site.personal_revision.as_deref(),
        op,
        args
    ]);
    let cursor_key = |n| format!("{scope}/{n}");
    let cache = &state.catalog.content_cursors;
    let mut current = page;
    while current > 1 {
        if let Some(cursor) = cache.get(&cursor_key(current)).await {
            args["cursor"] = cursor;
            break;
        }
        current -= 1;
    }
    let data = loop {
        let data = call(state, site, op, args.clone()).await?;
        if !data["next"].is_null() {
            cache
                .insert(cursor_key(current + 1), data["next"].clone())
                .await;
        }
        if current == page {
            break data;
        }
        if data["next"].is_null() || args["cursor"] == data["next"] {
            return Ok(json!({"page":page,"pagecount":current,"list":[]}));
        }
        args["cursor"] = data["next"].clone();
        current += 1;
    };
    let items: Vec<_> = data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(card)
        .collect();
    Ok(json!({"page":page,"pagecount":if data["next"].is_null(){page}else{page+1},"list":items}))
}

pub(super) async fn detail(state: &AppState, site: &Source, id: &str) -> Result<Value> {
    let raw = URL_SAFE_NO_PAD
        .decode(id)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|s| !s.is_empty() && s.len() <= 2048)
        .ok_or(UPSTREAM)?;
    let data = call(state, site, "detail", json!({"id":raw})).await?;
    if data["id"].as_str() != Some(raw.as_str()) {
        return Err(UPSTREAM);
    }
    let mut film = cms::video(site, &card(&data).ok_or(UPSTREAM)?, true).ok_or(UPSTREAM)?;
    let mut urls = Vec::new();
    let mut labels = Vec::new();
    let binding = site.content.as_ref().ok_or(UPSTREAM)?;
    for list in data["playlists"].as_array().into_iter().flatten() {
        let Some(list_id) = list["id"].as_str() else {
            continue;
        };
        for episode in list["episodes"].as_array().into_iter().flatten() {
            let Some(ep) = episode["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let query = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs([
                    ("provider", binding.provider.as_ref()),
                    ("id", &raw),
                    ("playlistId", list_id),
                    ("episodeId", ep),
                ])
                .finish();
            urls.push(format!("/api/plugins/content-source/play?{query}"));
            labels.push(
                episode["label"]
                    .as_str()
                    .or(episode["title"].as_str())
                    .unwrap_or(ep)
                    .to_owned(),
            );
        }
        if !urls.is_empty() {
            break;
        }
    }
    film["episodes"] = json!(urls);
    film["episodes_titles"] = json!(labels);
    Ok(film)
}
