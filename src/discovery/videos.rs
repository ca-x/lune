use axum::{
    Json,
    extract::{Query, State},
};
use reqwest::header::{COOKIE, REFERER};
use serde::Deserialize;
use serde_json::Value;

use super::{
    AppState, Browse, Error, Item, Listing, Listings, Provider, Result, Search, input,
    invalid_response, json, link, next_page, page, rows,
    settings::{region_code, regions, string},
    text, upstream_error,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VideoQuery {
    id: String,
}

fn youtube_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn bilibili_id(s: &str) -> bool {
    s.len() == 12 && s.starts_with("BV1") && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

pub(super) async fn youtube_video(
    State(state): State<AppState>,
    Query(params): Query<VideoQuery>,
) -> Listings {
    Provider::Youtube.config(&state).await?;
    if !youtube_id(&params.id) {
        return Err(Error::bad("Invalid YouTube video ID"));
    }
    let url = format!("https://www.youtube.com/watch?v={}", params.id);
    let metadata = json(
        state
            .http
            .get("https://www.youtube.com/oembed")
            .query(&[("url", url.as_str()), ("format", "json")]),
    )
    .await?;
    let title = metadata["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(invalid_response)?;
    Ok(Json(Listing {
        items: vec![Item {
            id: params.id,
            title: title.into(),
            url,
            image: link(&metadata["thumbnail_url"]),
            subtitle: text(&metadata["author_name"]),
            ..Item::default()
        }],
        next: None,
    }))
}

pub(super) async fn bilibili_video(
    State(state): State<AppState>,
    Query(params): Query<VideoQuery>,
) -> Listings {
    Provider::Bilibili.config(&state).await?;
    if !bilibili_id(&params.id) {
        return Err(Error::bad("Invalid Bilibili video ID"));
    }
    let metadata = json(
        state
            .http
            .get(format!("{BILI}/web-interface/view"))
            .header(REFERER, "https://www.bilibili.com/")
            .query(&[("bvid", &params.id)]),
    )
    .await?;
    if metadata["code"] == -404 {
        return Ok(Json(Listing::default()));
    }
    let body = bilibili_data(&metadata)?;
    let item = bilibili_item(body, false)
        .filter(|item| item.id == params.id)
        .ok_or_else(invalid_response)?;
    Ok(Json(Listing {
        items: vec![item],
        next: None,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct YoutubeQuery {
    q: Option<String>,
    region_code: Option<String>,
    page_token: Option<String>,
}

pub(super) async fn youtube_popular(
    State(state): State<AppState>,
    Query(params): Query<YoutubeQuery>,
) -> Listings {
    youtube(&state, params, None).await
}
pub(super) async fn youtube_search(
    State(state): State<AppState>,
    Query(mut params): Query<YoutubeQuery>,
) -> Listings {
    let query = params.q.take().unwrap_or_default();
    youtube(&state, params, Some(input(&query, 160)?)).await
}
async fn youtube(state: &AppState, params: YoutubeQuery, search: Option<&str>) -> Listings {
    let config = Provider::Youtube.config(state).await?;
    let cfg = &config["YouTubeConfig"];
    let allowed = regions(cfg);
    let region = params
        .region_code
        .or_else(|| allowed.first().cloned())
        .unwrap_or_else(|| "US".into())
        .to_ascii_uppercase();
    if !region_code(&region) || (!allowed.is_empty() && !allowed.contains(&region)) {
        return Err(Error::bad("Invalid region"));
    }
    let endpoint = if search.is_some() { "search" } else { "videos" };
    let mut request = crate::integrations::client()?
        .get(format!("https://www.googleapis.com/youtube/v3/{endpoint}"))
        .header("x-goog-api-key", string(cfg, "apiKey"))
        .query(&[("part", "snippet"), ("regionCode", region.as_str())])
        .query(&[(
            "maxResults",
            cfg["maxResults"].as_u64().unwrap_or(25).clamp(1, 50),
        )]);
    if let Some(q) = search {
        request = request.query(&[("q", q), ("type", "video")]);
    } else {
        request = request.query(&[("chart", "mostPopular")]);
    }
    if let Some(token) = params.page_token {
        request = request.query(&[("pageToken", input(&token, 512)?)]);
    }
    let data = json(request).await?;
    Ok(Json(youtube_page(&data)?))
}
pub(super) fn youtube_page(data: &Value) -> Result<Listing> {
    let items = rows(data, "/items")?
        .iter()
        .filter_map(|v| {
            let id = v["id"].as_str().or_else(|| v["id"]["videoId"].as_str())?;
            if !youtube_id(id) {
                return None;
            }
            let snippet = &v["snippet"];
            let title = snippet["title"].as_str()?;
            let image = ["medium", "high", "default"]
                .into_iter()
                .map(|size| link(&snippet["thumbnails"][size]["url"]))
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            Some(Item {
                id: id.into(),
                title: html_escape::decode_html_entities(title).into_owned(),
                url: format!("https://www.youtube.com/watch?v={id}"),
                image,
                subtitle: text(&snippet["channelTitle"]),
                date: text(&snippet["publishedAt"]),
                ..Item::default()
            })
        })
        .collect();
    Ok(Listing {
        items,
        next: data["nextPageToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    })
}
const BILI: &str = "https://api.bilibili.com/x";
pub(super) async fn bilibili_popular(
    State(state): State<AppState>,
    Query(query): Query<Browse>,
) -> Listings {
    Provider::Bilibili.config(&state).await?;
    let page = page(query.page)?;
    let data = json(
        state
            .http
            .get(format!("{BILI}/web-interface/popular"))
            .header(REFERER, "https://www.bilibili.com/")
            .query(&[("pn", page), ("ps", 20)]),
    )
    .await?;
    Ok(Json(bilibili_page(&data, page, false)?))
}
pub(super) async fn bilibili_search(
    State(state): State<AppState>,
    Query(query): Query<Search>,
) -> Listings {
    Provider::Bilibili.config(&state).await?;
    let page = page(query.page)?;
    let q = input(&query.q, 160)?;
    let guest = json(
        state
            .http
            .get(format!("{BILI}/frontend/finger/spi"))
            .header(REFERER, "https://www.bilibili.com/"),
    )
    .await?;
    let buvid = guest
        .pointer("/data/b_3")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or_else(invalid_response)?;
    let data = json(
        state
            .http
            .get(format!("{BILI}/web-interface/search/type"))
            .header(REFERER, "https://search.bilibili.com/")
            .header(COOKIE, format!("buvid3={buvid}"))
            .query(&[("search_type", "video"), ("keyword", q)])
            .query(&[("page", page)]),
    )
    .await?;
    Ok(Json(bilibili_page(&data, page, true)?))
}
pub(super) fn bilibili_page(data: &Value, page: u32, search: bool) -> Result<Listing> {
    let body = bilibili_data(data)?;
    let values = if search && body["numResults"].as_u64() == Some(0) {
        &[][..]
    } else {
        rows(body, if search { "/result" } else { "/list" })?
    };
    let items = values
        .iter()
        .filter_map(|v| bilibili_item(v, search))
        .collect();
    let more = if search {
        body["numPages"].as_u64().unwrap_or(0) > u64::from(page)
    } else {
        !values.is_empty() && !body["no_more"].as_bool().unwrap_or(values.len() < 20)
    };
    Ok(Listing {
        items,
        next: next_page(page, more),
    })
}

fn bilibili_data(data: &Value) -> Result<&Value> {
    if data["code"].as_i64() != Some(0) {
        return Err(upstream_error("Bilibili rejected the request"));
    }
    data.get("data").ok_or_else(invalid_response)
}
fn bilibili_item(v: &Value, search: bool) -> Option<Item> {
    let id = v["bvid"].as_str().filter(|s| bilibili_id(s))?;
    let title = v["title"]
        .as_str()?
        .replace("<em class=\"keyword\">", "")
        .replace("<em class='keyword'>", "")
        .replace("</em>", "");
    Some(Item {
        id: id.into(),
        title: html_escape::decode_html_entities(&title).into_owned(),
        image: link(&v["pic"]),
        url: format!("https://www.bilibili.com/video/{id}/"),
        subtitle: text(if search {
            &v["author"]
        } else {
            &v["owner"]["name"]
        }),
        ..Item::default()
    })
}
