use crate::account::User;
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use futures_util::{StreamExt, stream};
use reqwest::{
    RequestBuilder,
    header::{COOKIE, REFERER},
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use url::form_urlencoded;

use super::{
    AppState, Browse, Error, Item, Listing, Listings, PAGE_SIZE, Provider, Result, Search, input,
    json, link, next_page, page, rows,
    settings::{DramaSource, drama_sources},
    text, upstream_error,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Week {
    weekday: Option<u64>,
}
pub(super) async fn bangumi(State(state): State<AppState>, Query(params): Query<Week>) -> Listings {
    Provider::Bangumi.config(&state).await?;
    if params.weekday.is_some_and(|n| !(1..=7).contains(&n)) {
        return Err(Error::bad("Invalid weekday"));
    }
    let data = json(state.http.get("https://api.bgm.tv/calendar")).await?;
    Ok(Json(bangumi_calendar(&data, params.weekday)?))
}
pub(super) fn bangumi_calendar(data: &Value, selected: Option<u64>) -> Result<Listing> {
    let mut items = Vec::new();
    for day in rows(data, "")? {
        let weekday = day["weekday"]["id"].as_u64();
        if selected.is_some() && weekday != selected {
            continue;
        }
        for v in rows(day, "/items")? {
            let id = text(&v["id"]);
            if id.parse::<u64>().is_err() {
                continue;
            }
            let local = text(&v["name_cn"]);
            let original = text(&v["name"]);
            let (title, subtitle) = if local.is_empty() || local == original {
                (original, String::new())
            } else {
                (local, original)
            };
            items.push(Item {
                url: format!("https://bgm.tv/subject/{id}"),
                id,
                title,
                subtitle,
                weekday,
                image: link(&v["images"]["common"]),
                rating: text(&v["rating"]["score"]),
                date: text(&v["air_date"]),
                ..Item::default()
            });
        }
    }
    Ok(Listing { items, next: None })
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Media {
    #[default]
    Movie,
    Tv,
}
impl Media {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TagQuery {
    #[serde(default, rename = "type")]
    kind: Media,
    tag: String,
    page: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CategoryQuery {
    #[serde(default)]
    kind: Media,
    category: String,
    #[serde(rename = "type")]
    filter: String,
    page: Option<u32>,
}
pub(super) async fn douban_list(
    State(state): State<AppState>,
    Query(params): Query<TagQuery>,
) -> Listings {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let request = state
        .http
        .get("https://movie.douban.com/j/search_subjects")
        .header(REFERER, "https://movie.douban.com/")
        .query(&[
            ("type", params.kind.as_str()),
            ("tag", input(&params.tag, 40)?),
            ("sort", "recommend"),
        ])
        .query(&[
            ("page_limit", PAGE_SIZE),
            ("page_start", (page - 1) * PAGE_SIZE),
        ]);
    Ok(Json(douban_page(
        &douban_json(request, &config).await?,
        page,
        false,
    )?))
}
pub(super) async fn douban_categories(
    State(state): State<AppState>,
    Query(params): Query<CategoryQuery>,
) -> Listings {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let request = state
        .http
        .get(format!(
            "https://m.douban.com/rexxar/api/v2/subject/recent_hot/{}",
            params.kind.as_str()
        ))
        .header(REFERER, "https://m.douban.com/")
        .query(&[
            ("category", input(&params.category, 40)?),
            ("type", input(&params.filter, 40)?),
        ])
        .query(&[("limit", PAGE_SIZE), ("start", (page - 1) * PAGE_SIZE)]);
    Ok(Json(douban_page(
        &douban_json(request, &config).await?,
        page,
        true,
    )?))
}
async fn douban_json(request: RequestBuilder, config: &Value) -> Result<Value> {
    let cookie = super::settings::string(&config["DoubanConfig"], "cookies");
    json(if cookie.is_empty() {
        request
    } else {
        request.header(COOKIE, cookie)
    })
    .await
}
pub(super) fn douban_page(data: &Value, page: u32, category: bool) -> Result<Listing> {
    let values = rows(data, if category { "/items" } else { "/subjects" })?;
    let items = values
        .iter()
        .filter_map(|v| {
            let id = text(&v["id"]);
            if id.parse::<u64>().is_err() {
                return None;
            }
            let image = if category {
                let pic = &v["pic"];
                ["normal", "large"]
                    .iter()
                    .map(|key| link(&pic[key]))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default()
            } else {
                link(&v["cover"])
            };
            Some(Item {
                url: format!("https://movie.douban.com/subject/{id}/"),
                id,
                title: v["title"].as_str()?.into(),
                image,
                subtitle: text(&v["card_subtitle"]),
                rating: text(if category {
                    &v["rating"]["value"]
                } else {
                    &v["rate"]
                }),
                ..Item::default()
            })
        })
        .collect();
    let more = data["total"]
        .as_u64()
        .map_or(values.len() == PAGE_SIZE as usize, |total| {
            u64::from(page * PAGE_SIZE) < total && !values.is_empty()
        });
    Ok(Listing {
        items,
        next: next_page(page, more),
    })
}

pub(super) async fn drama_list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(params): Query<Browse>,
) -> Listings {
    dramas(&state, &user.username, None, page(params.page)?).await
}
pub(super) async fn drama_search(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(params): Query<Search>,
) -> Listings {
    dramas(
        &state,
        &user.username,
        Some(input(&params.q, 160)?),
        page(params.page)?,
    )
    .await
}
async fn dramas(state: &AppState, username: &str, q: Option<&str>, page: u32) -> Listings {
    let config = Provider::Shortdrama.config(state).await?;
    let sources = drama_sources(&config, username);
    if sources.is_empty() {
        return Err(Error::forbidden());
    }
    let requests = sources
        .into_iter()
        .map(|src| drama_source(state, src, q, page))
        .collect::<Vec<_>>();
    let mut responses = stream::iter(requests).buffered(4);
    let mut result = Listing::default();
    let mut any_success = false;
    let mut seen = HashSet::new();
    while let Some(response) = responses.next().await {
        if let Ok(list) = response {
            any_success = true;
            result.next = result.next.or(list.next);
            result.items.extend(
                list.items
                    .into_iter()
                    .filter(|i| seen.insert(i.title.clone())),
            );
        }
    }
    if !any_success {
        return Err(upstream_error("Short drama sources unavailable"));
    }
    Ok(Json(result))
}
async fn drama_source(
    state: &AppState,
    source: DramaSource<'_>,
    q: Option<&str>,
    page: u32,
) -> Result<Listing> {
    let classes = json(state.http.get(source.url.clone()).query(&[("ac", "list")])).await?;
    let categories: Vec<String> = rows(&classes, "/class")?
        .iter()
        .filter(|v| text(&v["type_name"]).contains("短剧"))
        .map(|v| text(&v["type_id"]))
        .filter(|id| !id.is_empty())
        .collect();
    if categories.is_empty() {
        return Ok(Listing::default());
    }
    // CMS category filters take one ID. Unqualified searches may return ordinary films too.
    let filters: Vec<Option<&str>> = if q.is_some() {
        vec![None]
    } else {
        categories.iter().map(|id| Some(id.as_str())).collect()
    };
    let mut result = Listing::default();
    for category in filters {
        let mut request = state
            .http
            .get(source.url.clone())
            .query(&[("ac", "detail")])
            .query(&[("pg", page)]);
        if let Some(q) = q {
            request = request.query(&[("wd", q)]);
        }
        if let Some(id) = category {
            request = request.query(&[("t", id)]);
        }
        let data = json(request).await?;
        let pages = text(&data["pagecount"]).parse::<u32>().unwrap_or(1);
        if pages > page {
            result.next = next_page(page, true);
        }
        for v in rows(&data, "/list")? {
            if !categories.contains(&text(&v["type_id"])) {
                continue;
            }
            let id = text(&v["vod_id"]);
            let title = text(&v["vod_name"]);
            if id.is_empty() || title.is_empty() {
                continue;
            }
            let query = form_urlencoded::Serializer::new(String::new())
                .append_pair("source", source.key)
                .append_pair("id", &id)
                .finish();
            result.items.push(Item {
                id: format!("{}:{id}", source.key),
                title,
                image: link(&v["vod_pic"]),
                url: format!("/play?{query}"),
                subtitle: source.name.into(),
                date: text(&v["vod_time"]),
                rating: text(&v["vod_score"]),
                ..Item::default()
            });
        }
    }
    Ok(result)
}
