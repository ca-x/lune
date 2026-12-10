use super::{
    AppState, Error, Item, Listing, Listings, PAGE_SIZE, Provider, Result, TOP_LIST_LIMIT,
    catalogues::Media,
    input, invalid_response, json, next_page, page, rows,
    settings::{actor_enabled, releases_enabled, string},
    text,
};
use axum::{
    Json,
    extract::{Query, State},
};
use reqwest::RequestBuilder;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ActorQuery {
    actor: String,
    #[serde(default, rename = "type")]
    kind: Media,
    page: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TitleListQuery {
    #[serde(default, rename = "type")]
    kind: Media,
    page: Option<u32>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CalendarQuery {
    #[serde(default, rename = "type")]
    kind: Media,
    page: Option<u32>,
    date_from: String,
    date_to: String,
}
fn request(site: &Value, path: &str) -> Result<RequestBuilder> {
    let lang = site["TMDBLanguage"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("zh-CN");
    Ok(crate::integrations::client()?
        .get(format!("https://api.themoviedb.org/3/{path}"))
        .query(&[("api_key", string(site, "TMDBApiKey")), ("language", lang)]))
}
fn item(v: &Value, media: Media) -> Option<Item> {
    let id = v["id"].as_u64()?.to_string();
    let (title, date) = match media {
        Media::Movie => ("title", "release_date"),
        Media::Tv => ("name", "first_air_date"),
    };
    let image = v["poster_path"]
        .as_str()
        .filter(|s| s.starts_with('/') && !s.starts_with("//"))
        .map(|s| format!("https://image.tmdb.org/t/p/w342{s}"))
        .unwrap_or_default();
    Some(Item {
        url: format!("https://www.themoviedb.org/{}/{id}", media.as_str()),
        title: v[title].as_str()?.into(),
        id,
        date: text(&v[date]),
        rating: v["vote_average"]
            .as_f64()
            .filter(|&n| n > 0.)
            .map(|n| format!("{n:.1}"))
            .unwrap_or_default(),
        image,
        subtitle: text(&v["character"]),
        ..Item::default()
    })
}
pub(super) async fn actor(
    State(state): State<AppState>,
    Query(params): Query<ActorQuery>,
) -> Listings {
    let config = Provider::Tmdb.config(&state).await?;
    let site = &config["SiteConfig"];
    if !actor_enabled(site) {
        return Err(Error::forbidden());
    }
    let page = page(params.page)?;
    let name = input(&params.actor, 120)?;
    let data =
        json(request(site, "search/person")?.query(&[("query", name), ("include_adult", "false")]))
            .await?;
    let people = rows(&data, "/results")?;
    let person = people
        .iter()
        .find(|v| string(v, "name").eq_ignore_ascii_case(name))
        .or_else(|| people.first());
    let Some(person) = person else {
        return Ok(Json(Listing::default()));
    };
    let id = person["id"].as_u64().ok_or_else(invalid_response)?;
    let path = format!("person/{id}/{}_credits", params.kind.as_str());
    let data = json(request(site, &path)?).await?;
    let mut seen = HashSet::new();
    let mut items: Vec<_> = rows(&data, "/cast")?
        .iter()
        .filter(|v| v["adult"] != true)
        .filter_map(|v| item(v, params.kind))
        .filter(|i| seen.insert(i.id.clone()))
        .collect();
    items.sort_by(|a, b| b.date.cmp(&a.date));
    let next = next_page(page, items.len() > (page * PAGE_SIZE) as usize);
    Ok(Json(Listing {
        items: items
            .into_iter()
            .skip(((page - 1) * PAGE_SIZE) as usize)
            .take(PAGE_SIZE as usize)
            .collect(),
        next,
    }))
}
async fn release_site(state: &AppState) -> Result<Value> {
    let config = Provider::Tmdb.config(state).await?;
    if !releases_enabled(&config["SiteConfig"]) {
        return Err(Error::forbidden());
    }
    Ok(config)
}
pub(super) async fn releases(
    State(state): State<AppState>,
    Query(params): Query<TitleListQuery>,
) -> Listings {
    let page = page(params.page)?;
    let cfg = release_site(&state).await?;
    let path = match params.kind {
        Media::Movie => "movie/upcoming",
        Media::Tv => "tv/on_the_air",
    };
    release_page(request(&cfg["SiteConfig"], path)?, params.kind, page).await
}
pub(super) async fn top_rated(
    State(state): State<AppState>,
    Query(params): Query<TitleListQuery>,
) -> Listings {
    let config = Provider::Tmdb.config(&state).await?;
    let page = page(params.page)?;
    let remaining = TOP_LIST_LIMIT.saturating_sub((page - 1) * PAGE_SIZE);
    if remaining == 0 {
        return Ok(Json(Listing::default()));
    }
    let path = format!("{}/top_rated", params.kind.as_str());
    let data = json(request(&config["SiteConfig"], &path)?.query(&[("page", page)])).await?;
    Ok(Json(title_results(
        &data,
        params.kind,
        page,
        Some(remaining),
    )?))
}
pub(super) async fn calendar(
    State(state): State<AppState>,
    Query(params): Query<CalendarQuery>,
) -> Listings {
    if !date(&params.date_from) || !date(&params.date_to) || params.date_from > params.date_to {
        return Err(Error::bad("Invalid calendar date range"));
    }
    let page = page(params.page)?;
    let cfg = release_site(&state).await?;
    let field = match params.kind {
        Media::Movie => "primary_release_date",
        Media::Tv => "first_air_date",
    };
    let request = request(
        &cfg["SiteConfig"],
        &format!("discover/{}", params.kind.as_str()),
    )?
    .query(&[
        (format!("{field}.gte"), params.date_from),
        (format!("{field}.lte"), params.date_to),
        ("sort_by".into(), format!("{field}.asc")),
        ("include_adult".into(), "false".into()),
    ]);
    release_page(request, params.kind, page).await
}
async fn release_page(request: RequestBuilder, kind: Media, page: u32) -> Listings {
    let data = json(request.query(&[("page", page)])).await?;
    Ok(Json(release_results(&data, kind, page)?))
}
pub(super) fn release_results(data: &Value, kind: Media, page: u32) -> Result<Listing> {
    title_results(data, kind, page, None)
}
pub(super) fn title_results(
    data: &Value,
    kind: Media,
    page: u32,
    remaining: Option<u32>,
) -> Result<Listing> {
    let entries = rows(data, "/results")?;
    let items = entries
        .iter()
        .take(remaining.map_or(entries.len(), |limit| limit as usize))
        .filter_map(|v| item(v, kind))
        .collect();
    Ok(Listing {
        items,
        next: next_page(
            page,
            remaining.is_none_or(|limit| limit > PAGE_SIZE)
                && data["total_pages"].as_u64().unwrap_or(0) > u64::from(page),
        ),
    })
}
pub(super) fn date(s: &str) -> bool {
    s.len() == 10
        && !s.starts_with("0000")
        && s.parse::<chrono::NaiveDate>()
            .is_ok_and(|d| d.to_string() == s)
}
