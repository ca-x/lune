use super::provider_routes::{
    self,
    Channel::{BangumiData, DoubanData},
    Route,
};
use crate::account::User;
use axum::{
    Extension, Json,
    extract::{Query, State},
    response::Response,
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use url::{Url, form_urlencoded};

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
    route: Option<Route>,
}
pub(super) async fn bangumi(
    State(state): State<AppState>,
    Query(params): Query<Week>,
    Extension(user): Extension<User>,
) -> Listings {
    let config = Provider::Bangumi.config(&state).await?;
    if params.weekday.is_some_and(|n| !(1..=7).contains(&n)) {
        return Err(Error::bad("Invalid weekday"));
    }
    let data = provider_routes::data(
        &state,
        &user.username,
        BangumiData,
        &config,
        params.route,
        Url::parse("https://api.bgm.tv/calendar").expect("official calendar URL"),
    )
    .await?;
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
            let (title, subtitle) = bangumi_names(v);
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
    route: Option<Route>,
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
    route: Option<Route>,
}
pub(super) async fn douban_list(
    State(state): State<AppState>,
    Query(params): Query<TagQuery>,
    Extension(user): Extension<User>,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let mut url =
        Url::parse("https://movie.douban.com/j/search_subjects").expect("official list URL");
    url.query_pairs_mut().extend_pairs([
        ("type", params.kind.as_str()),
        ("tag", input(&params.tag, 40)?),
        ("sort", "recommend"),
        ("page_limit", &PAGE_SIZE.to_string()),
        ("page_start", &((page - 1) * PAGE_SIZE).to_string()),
    ]);
    provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Tags,
    )
    .await
}
pub(super) async fn douban_categories(
    State(state): State<AppState>,
    Query(params): Query<CategoryQuery>,
    Extension(user): Extension<User>,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let mut url = Url::parse(&format!(
        "https://m.douban.com/rexxar/api/v2/subject/recent_hot/{}",
        params.kind.as_str()
    ))
    .expect("official category URL");
    url.query_pairs_mut().extend_pairs([
        ("category", input(&params.category, 40)?),
        ("type", input(&params.filter, 40)?),
        ("limit", &PAGE_SIZE.to_string()),
        ("start", &((page - 1) * PAGE_SIZE).to_string()),
    ]);
    provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Chart,
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecommendQuery {
    #[serde(default)]
    kind: Media,
    format: Option<String>,
    region: Option<String>,
    page: Option<u32>,
    route: Option<Route>,
}

pub(super) async fn douban_recommends(
    State(state): State<AppState>,
    Query(params): Query<RecommendQuery>,
    Extension(user): Extension<User>,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let mut selected = serde_json::Map::new();
    let mut tags = Vec::new();
    for (key, value) in [
        ("形式", params.format.as_deref()),
        ("地区", params.region.as_deref()),
    ] {
        if let Some(value) = value {
            let value = input(value, 40)?;
            selected.insert(key.to_owned(), Value::String(value.to_owned()));
            tags.push(value);
        }
    }
    let mut url = Url::parse(&format!(
        "https://m.douban.com/rexxar/api/v2/{}/recommend",
        params.kind.as_str(),
    ))
    .expect("official recommendation URL");
    url.query_pairs_mut().extend_pairs([
        ("refresh", "0"),
        ("start", &((page - 1) * PAGE_SIZE).to_string()),
        ("count", &PAGE_SIZE.to_string()),
        ("selected_categories", &Value::Object(selected).to_string()),
        ("uncollect", "false"),
        ("score_range", "0,10"),
        ("tags", &tags.join(",")),
        ("sort", "T"),
    ]);
    provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Recommendations,
    )
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DoubanList {
    Tags,
    Chart,
    Recommendations,
}

pub(super) fn douban_page(data: &Value, page: u32, list: DoubanList) -> Result<Listing> {
    let category = list != DoubanList::Tags;
    let values = rows(data, if category { "/items" } else { "/subjects" })?;
    let items = values
        .iter()
        .filter_map(|v| {
            if list == DoubanList::Recommendations
                && !matches!(v["type"].as_str(), Some("movie" | "tv"))
            {
                return None;
            }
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
                date: text(&v["year"]),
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DoubanDetailQuery {
    id: u64,
    #[serde(default, rename = "type")]
    kind: Media,
    route: Option<Route>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BangumiDetailQuery {
    id: u64,
    route: Option<Route>,
}
#[derive(Serialize)]
pub(super) struct Detail {
    #[serde(flatten)]
    item: Item,
    summary: String,
}
pub(super) async fn douban_detail(
    State(state): State<AppState>,
    Query(q): Query<DoubanDetailQuery>,
    Extension(user): Extension<User>,
) -> Result<Json<Detail>> {
    let config = Provider::Douban.config(&state).await?;
    let url = Url::parse(&format!(
        "https://m.douban.com/rexxar/api/v2/{}/{}",
        q.kind.as_str(),
        q.id
    ))
    .expect("official subject URL");
    let value =
        provider_routes::data(&state, &user.username, DoubanData, &config, q.route, url).await?;
    let title = text(&value["title"]);
    if title.is_empty() {
        return Err(super::invalid_response());
    }
    let image = [
        &value["pic"]["large"],
        &value["pic"]["normal"],
        &value["cover_url"],
    ]
    .into_iter()
    .map(link)
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    let summary = ["intro", "summary"]
        .into_iter()
        .map(|k| text(&value[k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Ok(Json(Detail {
        item: Item {
            id: q.id.to_string(),
            title,
            image,
            subtitle: text(&value["original_title"]),
            url: format!("https://movie.douban.com/subject/{}/", q.id),
            date: text(&value["year"]),
            rating: text(&value["rating"]["value"]),
            ..Default::default()
        },
        summary,
    }))
}
pub(super) async fn bangumi_detail(
    State(state): State<AppState>,
    Query(q): Query<BangumiDetailQuery>,
    Extension(user): Extension<User>,
) -> Result<Json<Detail>> {
    let config = Provider::Bangumi.config(&state).await?;
    let url = Url::parse(&format!("https://api.bgm.tv/v0/subjects/{}", q.id))
        .expect("official subject URL");
    let value =
        provider_routes::data(&state, &user.username, BangumiData, &config, q.route, url).await?;
    let (title, subtitle) = bangumi_names(&value);
    if title.is_empty() {
        return Err(super::invalid_response());
    }
    let image = ["large", "common", "medium"]
        .into_iter()
        .map(|k| link(&value["images"][k]))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    Ok(Json(Detail {
        item: Item {
            id: q.id.to_string(),
            title,
            subtitle,
            image,
            url: format!("https://bgm.tv/subject/{}", q.id),
            date: text(&value["date"]),
            rating: text(&value["rating"]["score"]),
            ..Default::default()
        },
        summary: text(&value["summary"]),
    }))
}
fn bangumi_names(value: &Value) -> (String, String) {
    let local = text(&value["name_cn"]);
    let original = text(&value["name"]);
    if local.is_empty() || local == original {
        (original, String::new())
    } else {
        (local, original)
    }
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
    let sources = drama_sources(state, &config, username).await?;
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
    source: DramaSource,
    q: Option<&str>,
    page: u32,
) -> Result<Listing> {
    let classes = json(state.http.get(source.url.clone()).query(&[("ac", "list")])).await?;
    let categories: Vec<String> = rows(&classes, "/class")?
        .iter()
        .filter(|v| {
            let category = text(&v["type_name"]);
            category.contains("短剧")
                && (source.include_adult_categories || !crate::catalog::adult_category(&category))
        })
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
            if !categories.contains(&text(&v["type_id"]))
                || (!source.include_adult_categories
                    && v["type_name"]
                        .as_str()
                        .is_some_and(crate::catalog::adult_category))
            {
                continue;
            }
            let id = text(&v["vod_id"]);
            let title = text(&v["vod_name"]);
            if id.is_empty() || title.is_empty() {
                continue;
            }
            let query = form_urlencoded::Serializer::new(String::new())
                .append_pair("source", &source.key)
                .append_pair("id", &id)
                .finish();
            result.items.push(Item {
                id: format!("{}:{id}", source.key),
                title,
                image: link(&v["vod_pic"]),
                url: format!("/play?{query}"),
                subtitle: source.name.clone(),
                date: text(&v["vod_time"]),
                rating: text(&v["vod_score"]),
                ..Item::default()
            });
        }
    }
    Ok(result)
}
