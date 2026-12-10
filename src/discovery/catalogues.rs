use super::provider_routes::{
    self,
    Channel::{BangumiData, DoubanData},
    Route,
};
use crate::account::{
    User,
    parental::{MediaType, SearchRules},
    session_digest,
};
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use url::{Url, form_urlencoded};

use super::{
    AppState, Browse, Error, Item, Listing, Listings, PAGE_SIZE, PersonListing, Provider, Result,
    Search, TOP_LIST_LIMIT, input, invalid_response, json, link, next_page, page, rows,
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
    let listing = provider_routes::data(
        &state,
        &user.username,
        BangumiData,
        &config,
        params.route,
        Url::parse("https://api.bgm.tv/calendar").expect("official calendar URL"),
        |data| bangumi_calendar(data, params.weekday),
    )
    .await?;
    Ok(Json(listing))
}
pub(super) fn bangumi_calendar(data: &Value, selected: Option<u64>) -> Result<Listing> {
    let mut items = Vec::new();
    for day in rows(data, "")? {
        let weekday = day["weekday"]["id"].as_u64();
        let subjects = rows(day, "/items")?;
        if selected.is_some() && weekday != selected {
            continue;
        }
        for v in subjects {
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
pub(super) struct TopQuery {
    page: Option<u32>,
    route: Option<Route>,
}
/// Category charts share one filter row. Every dimension goes to the official
/// subject search so decade and genre combine instead of being dropped.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChartQuery {
    #[serde(default)]
    kind: Media,
    label: Option<String>,
    /// Legacy chart parameters. Old links and clients still send them.
    category: Option<String>,
    #[serde(rename = "type")]
    filter: Option<String>,
    region: Option<String>,
    year: Option<String>,
    genre: Option<String>,
    format: Option<String>,
    page: Option<u32>,
    route: Option<Route>,
}
pub(super) async fn douban_list(
    State(state): State<AppState>,
    Query(params): Query<TagQuery>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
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
    let listing = provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Tags,
    )
    .await?;
    Ok(listing.conditional_response(&headers))
}
pub(super) async fn douban_categories(
    State(state): State<AppState>,
    Query(params): Query<ChartQuery>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let (url, list) = if matches!(params.kind, Media::Movie)
        && params.label.as_deref().or(params.category.as_deref()) == Some("冷门佳片")
        && params.year.is_none()
        && params.genre.is_none()
    {
        let mut url = Url::parse("https://m.douban.com/rexxar/api/v2/subject/recent_hot/movie")
            .expect("official movie chart URL");
        let region = params.region.as_deref().or(params.filter.as_deref());
        let region = match region {
            None | Some("" | "all") => "全部",
            Some(value) => input(value, 40)?,
        };
        url.query_pairs_mut().extend_pairs([
            ("category", "冷门佳片"),
            ("type", region),
            ("start", &((page - 1) * PAGE_SIZE).to_string()),
            ("limit", &PAGE_SIZE.to_string()),
        ]);
        (url, DoubanList::RecentHot)
    } else {
        (chart_url(&params, page)?, DoubanList::Chart)
    };
    let listing = provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        list,
    )
    .await?;
    Ok(listing.conditional_response(&headers))
}

pub(super) async fn douban_top250(
    State(state): State<AppState>,
    Query(params): Query<TopQuery>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let start = (page - 1) * PAGE_SIZE;
    if start >= TOP_LIST_LIMIT {
        return Ok(Json(Listing::default()).into_response());
    }
    let mut url =
        Url::parse("https://m.douban.com/rexxar/api/v2/subject_collection/movie_top250/items")
            .expect("official Douban Top 250 URL");
    url.query_pairs_mut()
        .append_pair("start", &start.to_string())
        .append_pair("count", &PAGE_SIZE.min(TOP_LIST_LIMIT - start).to_string());
    let listing = provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Top250,
    )
    .await?;
    Ok(listing.conditional_response(&headers))
}

/// Chart labels double as sort orders: 最新 is newest-first, 豆瓣高分 and
/// 冷门佳片 rank by score, everything else keeps Douban's default order.
fn chart_sort(label: Option<&str>) -> &'static str {
    match label {
        Some("最新" | "最新电影") => "R",
        Some("豆瓣高分" | "冷门佳片") => "S",
        _ => "U",
    }
}

fn chart_tags(label: Option<&str>) -> &'static str {
    match label {
        Some("豆瓣高分") => "豆瓣高分",
        Some("冷门佳片") => "冷门佳片",
        _ => "",
    }
}

/// The subject search distinguishes media through `tags`, not `type`/`format`.
fn chart_media(kind: Media, format: Option<&str>) -> &'static str {
    match (kind, format) {
        (Media::Movie, _) => "电影",
        (Media::Tv, Some("综艺")) => "综艺",
        (Media::Tv, Some("动漫")) => "动漫",
        (Media::Tv, _) => "电视剧",
    }
}

/// Douban spells a decade as a numeric range; "全部" and unknown values stay empty.
fn chart_years(year: Option<&str>) -> Option<String> {
    let year = year.filter(|value| !matches!(*value, "全部" | "all" | ""))?;
    let digits = |value: &str| value.chars().all(|c| c.is_ascii_digit());
    if digits(year) {
        return Some(format!("{year},{year}"));
    }
    let decade = year.strip_suffix("年代")?;
    if !digits(decade) {
        return None;
    }
    let start = if decade.len() == 2 {
        format!("19{decade}")
    } else {
        decade.to_owned()
    };
    let end = start.parse::<u32>().ok()?.checked_add(9)?;
    Some(format!("{start},{end}"))
}

fn chart_url(params: &ChartQuery, page: u32) -> Result<Url> {
    let mut url = Url::parse("https://movie.douban.com/j/new_search_subjects")
        .expect("official subject search URL");
    let start = ((page - 1) * PAGE_SIZE).to_string();
    let filter = |value: &Option<String>| -> Result<String> {
        match value
            .as_deref()
            .filter(|v| !matches!(*v, "全部" | "all" | ""))
        {
            Some(value) => input(value, 40).map(str::to_owned),
            None => Ok(String::new()),
        }
    };
    // `category` carried the chart label and `type` the region in the old API.
    let label = params
        .label
        .as_deref()
        .or(params.category.as_deref())
        .filter(|value| !matches!(*value, "all" | "全部"));
    let region = filter(&params.region.clone().or_else(|| {
        params
            .filter
            .clone()
            .filter(|value| !matches!(value.as_str(), "all" | "全部"))
    }))?;
    let genre = filter(&params.genre)?;
    let format = filter(&params.format)?;
    let years = chart_years(params.year.as_deref()).unwrap_or_default();
    let tags = [chart_tags(label), chart_media(params.kind, Some(&format))]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    url.query_pairs_mut().extend_pairs([
        ("sort", chart_sort(label)),
        ("range", "0,10"),
        ("tags", tags.as_str()),
        ("start", start.as_str()),
        ("playable", ""),
        ("unwatched", ""),
        ("genres", genre.as_str()),
        ("countries", region.as_str()),
        ("year_range", years.as_str()),
    ]);
    Ok(url)
}

pub(super) async fn child_movies(
    State(state): State<AppState>,
    Query(params): Query<ChildMovies>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response> {
    params.viewer.verify(&user)?;
    if user.role != "child"
        || !SearchRules::load(&state, &user.username)
            .await?
            .permits(MediaType::Movie)
    {
        return Err(Error::forbidden());
    }
    let session = session_digest(&headers)?;
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let listing = provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        None,
        douban_recommend_url(Media::Movie, page, "{}", "", "T"),
        page,
        DoubanList::ChildMovies,
    )
    .await?;
    // The cache is shared by accounts. Apply each child's current blocked words after reading it.
    let rules = SearchRules::load(&state, &user.username).await?;
    if !rules.permits(MediaType::Movie) {
        return Err(Error::forbidden());
    }
    let mut catalog: Value = serde_json::from_slice(&listing.bytes).map_err(Error::internal)?;
    if let Some(items) = catalog["items"].as_array_mut() {
        items.retain(|row| {
            row["title"]
                .as_str()
                .is_some_and(|title| !rules.blocks(title))
        });
    }
    rules
        .verify_current(&state, &user.username, &session)
        .await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(catalog),
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct ChildMovies {
    page: Option<u32>,
    #[serde(flatten)]
    viewer: crate::plugins::ViewerCheck,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecommendQuery {
    #[serde(default)]
    kind: Media,
    category: Option<String>,
    format: Option<String>,
    label: Option<String>,
    region: Option<String>,
    year: Option<String>,
    platform: Option<String>,
    sort: Option<String>,
    page: Option<u32>,
    route: Option<Route>,
}

pub(super) async fn douban_recommends(
    State(state): State<AppState>,
    Query(params): Query<RecommendQuery>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let mut selected = serde_json::Map::new();
    let mut tags = Vec::new();
    for (key, value) in [
        ("类型", params.category.as_deref()),
        ("形式", params.format.as_deref()),
        ("地区", params.region.as_deref()),
        ("平台", params.platform.as_deref()),
    ] {
        if let Some(value) = value {
            let value = input(value, 40)?;
            if value == "all" || value == "全部" || value.is_empty() {
                continue;
            }
            selected.insert(key.to_owned(), Value::String(value.to_owned()));
        }
    }
    for value in [
        params.category.as_deref(),
        params.format.as_deref(),
        params.label.as_deref(),
        params.region.as_deref(),
        params.year.as_deref(),
        params.platform.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let value = input(value, 40)?;
        if value == "all" || value == "全部" || value.is_empty() || tags.contains(&value) {
            continue;
        }
        tags.push(value);
    }
    let sort = params.sort.as_deref().unwrap_or("T");
    let sort = if sort == "all" || sort == "none" {
        "T"
    } else {
        input(sort, 8)?
    };
    let url = douban_recommend_url(
        params.kind,
        page,
        &Value::Object(selected).to_string(),
        &tags.join(","),
        sort,
    );
    let listing = provider_routes::douban_listing(
        &state,
        &user.username,
        &config,
        params.route,
        url,
        page,
        DoubanList::Recommendations,
    )
    .await?;
    Ok(listing.conditional_response(&headers))
}

fn douban_recommend_url(kind: Media, page: u32, selected: &str, tags: &str, sort: &str) -> Url {
    let mut url = Url::parse(&format!(
        "https://m.douban.com/rexxar/api/v2/{}/recommend",
        kind.as_str(),
    ))
    .expect("official recommendation URL");
    url.query_pairs_mut().extend_pairs([
        ("refresh", "0"),
        ("start", &((page - 1) * PAGE_SIZE).to_string()),
        ("count", &PAGE_SIZE.to_string()),
        ("selected_categories", selected),
        ("uncollect", "false"),
        ("score_range", "0,10"),
        ("tags", tags),
        ("sort", sort),
    ]);
    url
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum DoubanList {
    Tags,
    Chart,
    ChildMovies,
    Recommendations,
    Person,
    RecentHot,
    Top250,
}

pub(super) fn douban_page(data: &Value, page: u32, list: DoubanList) -> Result<Listing> {
    if list == DoubanList::Person {
        return douban_person_page(data, page, "", PersonRole::Actor).map(|listing| Listing {
            items: listing.items,
            next: listing.next,
        });
    }
    if list == DoubanList::Chart {
        return douban_chart_page(data, page);
    }
    let category = list != DoubanList::Tags;
    let values = rows(
        data,
        match list {
            DoubanList::Top250 => "/subject_collection_items",
            DoubanList::Tags => "/subjects",
            _ => "/items",
        },
    )?;
    if values.iter().any(|row| !row.is_object()) {
        return Err(invalid_response());
    }
    let limit = if list == DoubanList::Top250 {
        TOP_LIST_LIMIT.saturating_sub((page - 1) * PAGE_SIZE) as usize
    } else {
        values.len()
    };
    let items: Vec<_> = values
        .iter()
        .take(limit)
        .filter_map(|v| {
            if list == DoubanList::ChildMovies && !child_movie(v) {
                return None;
            }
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
            if list == DoubanList::ChildMovies {
                return Some(Item {
                    id,
                    title: v["title"].as_str()?.to_owned(),
                    image: provider_routes::child_movie_image(&image),
                    date: text(&v["year"]),
                    ..Item::default()
                });
            }
            let title = v["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())?;
            Some(Item {
                url: format!("https://movie.douban.com/subject/{id}/"),
                id,
                title: title.into(),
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
    if list != DoubanList::ChildMovies
        && !values.is_empty()
        && items.is_empty()
        && !(list == DoubanList::Recommendations
            && values.iter().all(|row| {
                row["type"]
                    .as_str()
                    .is_some_and(|kind| !kind.is_empty() && !matches!(kind, "movie" | "tv"))
            }))
    {
        return Err(invalid_response());
    }
    let more = (list != DoubanList::Top250 || page * PAGE_SIZE < TOP_LIST_LIMIT)
        && data["total"]
            .as_u64()
            .map_or(values.len() == PAGE_SIZE as usize, |total| {
                u64::from(page * PAGE_SIZE) < total && !values.is_empty()
            });
    Ok(Listing {
        items,
        next: next_page(page, more),
    })
}

/// The subject search answers with a flat `data` array; its page length is the
/// only signal for whether another page exists.
fn douban_chart_page(data: &Value, page: u32) -> Result<Listing> {
    let values = rows(data, "/data")?;
    if values.iter().any(|row| !row.is_object()) {
        return Err(invalid_response());
    }
    let items: Vec<_> = values
        .iter()
        .filter_map(|v| {
            let id = text(&v["id"]);
            if id.parse::<u64>().is_err() {
                return None;
            }
            let title = v["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())?;
            Some(Item {
                url: format!("https://movie.douban.com/subject/{id}/"),
                id,
                title: title.into(),
                image: link(&v["cover"]),
                subtitle: text(&v["card_subtitle"]),
                date: text(&v["year"]),
                rating: text(&v["rate"]),
                ..Item::default()
            })
        })
        .collect();
    // A non-empty page whose rows carry no usable subject is a bad shape, not
    // an empty result: fail over instead of showing "no results".
    if !values.is_empty() && items.is_empty() {
        return Err(invalid_response());
    }
    let more = values.len() == PAGE_SIZE as usize;
    Ok(Listing {
        items,
        next: next_page(page, more),
    })
}

/// Celebrity search wraps each title in `target`; only films and series are
/// returned so a person page never mixes in books or music.
pub(super) fn person_listing(
    data: &Value,
    page: u32,
    person: &str,
    role: PersonRole,
) -> Result<PersonListing> {
    douban_person_page(data, page, person, role)
}

fn douban_person_page(
    data: &Value,
    page: u32,
    person: &str,
    role: PersonRole,
) -> Result<PersonListing> {
    let values = rows(data, "/items")?;
    let name = person.trim();
    let items: Vec<_> = values
        .iter()
        .filter_map(|entry| {
            if !matches!(entry["target_type"].as_str(), Some("movie" | "tv")) {
                return None;
            }
            let subtitle = text(&entry["target"]["card_subtitle"]);
            if !name.is_empty() && !credit_matches(&subtitle, name, role) {
                return None;
            }
            let target = &entry["target"];
            let id = text(&target["id"]);
            if id.parse::<u64>().is_err() {
                return None;
            }
            let title = target["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())?;
            Some(Item {
                url: format!("https://movie.douban.com/subject/{id}/"),
                id,
                title: title.into(),
                image: link(&target["cover_url"]),
                subtitle,
                date: text(&target["year"]),
                rating: text(&target["rating"]["value"]),
                ..Item::default()
            })
        })
        .collect();
    let total = data["total"].as_u64().unwrap_or_default();
    let more = u64::from(page * PAGE_SIZE) < total;
    let filtered_total = u64::try_from(items.len()).unwrap_or_default();
    Ok(PersonListing {
        items,
        next: next_page(page, more),
        total: filtered_total,
    })
}

fn credit_matches(subtitle: &str, name: &str, role: PersonRole) -> bool {
    let credits = subtitle.split('/').map(str::trim).collect::<Vec<_>>();
    if credits.len() < 4 {
        return false;
    }
    let names = match role {
        PersonRole::Director => &credits[2..3],
        PersonRole::Actor => &credits[3..],
    };
    names
        .iter()
        .flat_map(|credit| credit.split_whitespace())
        .any(|credit| credit.eq_ignore_ascii_case(name))
}

fn child_movie(item: &Value) -> bool {
    let adult = crate::catalog::adult_category;
    item["type"] == "movie"
        && item["adult"] != true
        && item["is_adult"] != true
        && [
            "card_subtitle",
            "classification",
            "certification",
            "content_rating",
            "type_name",
        ]
        .into_iter()
        .filter_map(|key| item[key].as_str())
        .all(|label| {
            !adult(label)
                && !crate::catalog::explicit_non_movie_label(label)
                && !matches!(
                    label.to_ascii_uppercase().as_str(),
                    "R18" | "NC-17" | "TV-MA"
                )
        })
        && ["genres", "tags"]
            .into_iter()
            .flat_map(|key| item[key].as_array().into_iter().flatten())
            .filter_map(|entry| {
                entry
                    .as_str()
                    .or_else(|| entry["title"].as_str())
                    .or_else(|| entry["name"].as_str())
            })
            .all(|label| !adult(label) && !crate::catalog::explicit_non_movie_label(label))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DoubanDetailQuery {
    id: u64,
    #[serde(default, rename = "type")]
    kind: Media,
    route: Option<Route>,
}

/// A person's filmography. Douban exposes it through the celebrity search,
/// which returns the titles a name appears in as cast or director.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DoubanPersonQuery {
    person: String,
    #[serde(default)]
    role: PersonRole,
    page: Option<u32>,
    route: Option<Route>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum PersonRole {
    #[default]
    Actor,
    Director,
}

pub(super) struct PersonQuery {
    pub(super) name: String,
    pub(super) role: PersonRole,
}

pub(super) async fn douban_person(
    State(state): State<AppState>,
    Query(params): Query<DoubanPersonQuery>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response> {
    let config = Provider::Douban.config(&state).await?;
    let page = page(params.page)?;
    let name = input(&params.person, 120)?;
    let mut url = Url::parse("https://m.douban.com/rexxar/api/v2/search/weixin")
        .expect("official celebrity search URL");
    url.query_pairs_mut().extend_pairs([
        ("q", name),
        ("type", "celebrity"),
        ("start", &((page - 1) * PAGE_SIZE).to_string()),
        ("count", &PAGE_SIZE.to_string()),
    ]);
    let listing = provider_routes::douban_person_listing(
        &state,
        &user.username,
        &config,
        params.route.or(Some(Route::Auto)),
        url,
        page,
        PersonQuery {
            name: name.to_owned(),
            role: params.role,
        },
    )
    .await?;
    Ok(listing.conditional_response(&headers))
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
    if q.id == 0 {
        return Err(Error::bad("Invalid Douban ID"));
    }
    let url = Url::parse(&format!(
        "https://m.douban.com/rexxar/api/v2/{}/{}",
        q.kind.as_str(),
        q.id
    ))
    .expect("official subject URL");
    let detail = provider_routes::data(
        &state,
        &user.username,
        DoubanData,
        &config,
        q.route,
        url,
        |value| douban_detail_data(value, q.id),
    )
    .await?;
    Ok(Json(detail))
}

fn douban_detail_data(value: &Value, id: u64) -> Result<Detail> {
    let title = value["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(invalid_response)?;
    if value
        .get("id")
        .is_some_and(|actual| text(actual).parse::<u64>() != Ok(id))
    {
        return Err(invalid_response());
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
    Ok(Detail {
        item: Item {
            id: id.to_string(),
            title: title.into(),
            image,
            subtitle: text(&value["original_title"]),
            url: format!("https://movie.douban.com/subject/{id}/"),
            date: text(&value["year"]),
            rating: text(&value["rating"]["value"]),
            ..Default::default()
        },
        summary,
    })
}
pub(super) async fn bangumi_detail(
    State(state): State<AppState>,
    Query(q): Query<BangumiDetailQuery>,
    Extension(user): Extension<User>,
) -> Result<Json<Detail>> {
    let config = Provider::Bangumi.config(&state).await?;
    let url = Url::parse(&format!("https://api.bgm.tv/v0/subjects/{}", q.id))
        .expect("official subject URL");
    let detail = provider_routes::data(
        &state,
        &user.username,
        BangumiData,
        &config,
        q.route,
        url,
        |value| bangumi_detail_data(value, q.id),
    )
    .await?;
    Ok(Json(detail))
}

fn bangumi_detail_data(value: &Value, id: u64) -> Result<Detail> {
    let (title, subtitle) = bangumi_names(value);
    if title.is_empty() {
        return Err(invalid_response());
    }
    if value
        .get("id")
        .is_some_and(|actual| text(actual).parse::<u64>() != Ok(id))
    {
        return Err(invalid_response());
    }
    let image = ["large", "common", "medium"]
        .into_iter()
        .map(|k| link(&value["images"][k]))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    Ok(Detail {
        item: Item {
            id: id.to_string(),
            title,
            subtitle,
            image,
            url: format!("https://bgm.tv/subject/{id}"),
            date: text(&value["date"]),
            rating: text(&value["rating"]["score"]),
            ..Default::default()
        },
        summary: text(&value["summary"]),
    })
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
                && (source.include_adult_categories || !crate::catalog::adult_item(v))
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
                || (!source.include_adult_categories && crate::catalog::adult_item(v))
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
