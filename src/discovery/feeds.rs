use super::{
    AppState, Error, Item, Listing, Listings, Provider, Result, Search, bytes, input,
    invalid_response, next_page, page, web_url,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Feed {
    Mikan,
    Dmhy,
    Acgrip,
}
pub(super) async fn search(
    State(state): State<AppState>,
    Path(feed): Path<Feed>,
    Query(query): Query<Search>,
) -> Listings {
    Provider::Acg.config(&state).await?;
    let page = page(query.page)?;
    let q = input(&query.q, 160)?;
    let request = match feed {
        Feed::Acgrip => state
            .http
            .get(format!("https://acg.rip/page/{page}.xml"))
            .query(&[("term", q)]),
        _ if page != 1 => return Err(Error::bad("Feed has one page")),
        Feed::Mikan => state
            .http
            .get("https://mikanani.me/RSS/Search")
            .query(&[("searchstr", q)]),
        Feed::Dmhy => state
            .http
            .get("https://share.dmhy.org/topics/rss/rss.xml")
            .query(&[("keyword", q)]),
    };
    let data = bytes(request, Duration::from_secs(18)).await?;
    Ok(Json(parse(&data, feed, page)?))
}
pub(super) fn parse(data: &[u8], feed: Feed, page: u32) -> Result<Listing> {
    let xml = std::str::from_utf8(data).map_err(|_| invalid_response())?;
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid_response())?;
    let root = doc.root_element();
    let channel = root
        .children()
        .find(|n| n.has_tag_name("channel"))
        .filter(|_| root.has_tag_name("rss"))
        .ok_or_else(invalid_response)?;
    let items: Vec<_> = channel
        .children()
        .filter(|n| n.has_tag_name("item"))
        .filter_map(|item| {
            let field = |key| {
                item.children()
                    .find(|n| n.is_element() && n.tag_name().name() == key)
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .unwrap_or_default()
            };
            let title = field("title");
            let link = web_url(field("link"));
            let enclosure = item
                .children()
                .find(|n| n.has_tag_name("enclosure"))
                .and_then(|n| n.attribute("url").or_else(|| n.attribute("href")))
                .and_then(enclosure_url);
            if title.is_empty() || (link.is_none() && enclosure.is_none()) {
                return None;
            }
            let id = field("guid");
            let date = [field("pubDate"), field("date")]
                .into_iter()
                .find(|s| !s.is_empty())
                .or_else(|| {
                    item.descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "pubDate")
                        .and_then(|n| n.text())
                })
                .unwrap_or_default();
            Some(Item {
                id: if id.is_empty() {
                    link.as_ref().or(enclosure.as_ref())?.as_str()
                } else {
                    id
                }
                .to_owned(),
                title: title.into(),
                date: date.into(),
                url: link.map(String::from).unwrap_or_default(),
                enclosure: enclosure.map(String::from).unwrap_or_default(),
                ..Item::default()
            })
        })
        .collect();
    let next = next_page(page, matches!(feed, Feed::Acgrip) && !items.is_empty());
    Ok(Listing { items, next })
}

fn enclosure_url(raw: &str) -> Option<url::Url> {
    if let Some(link) = web_url(raw) {
        return Some(link);
    }
    let link = url::Url::parse(raw).ok()?;
    if link.scheme() != "magnet" || !link.path().is_empty() || link.has_host() {
        return None;
    }
    let has_hash = link.query_pairs().any(|(key, value)| {
        key == "xt"
            && value.strip_prefix("urn:btih:").is_some_and(|hash| {
                (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                    || (hash.len() == 32
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)))
            })
    });
    has_hash.then_some(link)
}
