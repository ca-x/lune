use std::{collections::HashSet, sync::LazyLock};

use regex::Regex;

use super::{
    Error, Instant, MAX_DETAILS, MagnetResults, Provider, Resource, ResourceSearch, Search, Url,
    Variant, collect_details, invalid, magnet, magnet_resource, provider_url, work_id,
};

// Search cards and the magnet tab are present in the anonymous HTML pages.
static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\b((?:[^'"<>]|'[^']*'|"[^"]*")*)>(.*?)</a\s*>"#)
        .expect("JavDB anchor pattern")
});
static DIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<(/?)div\b((?:[^'"<>]|'[^']*'|"[^"]*")*)>"#).expect("JavDB div pattern")
});
static SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<span\b((?:[^'"<>]|'[^']*'|"[^"]*")*)>(.*?)</span\s*>"#)
        .expect("JavDB span pattern")
});
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([a-z_:][a-z0-9_.:-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s'"`=<>]+))"#)
        .expect("JavDB HTML attribute pattern")
});
static STRONG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<strong\b[^>]*>(.*?)</strong\s*>").expect("JavDB strong pattern")
});
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<[^>]*>").expect("JavDB inline tag pattern"));
static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<!--.*?-->|<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>")
        .expect("JavDB invisible HTML pattern")
});

struct Work {
    id: String,
    number: String,
    title: Option<String>,
}

fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let value = ATTRIBUTE
        .captures_iter(attributes)
        .find(|capture| capture[1].eq_ignore_ascii_case(name))?;
    (2..=4).find_map(|index| value.get(index).map(|value| value.as_str()))
}

fn has_class(attributes: &str, name: &str) -> bool {
    attribute(attributes, "class")
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|class| class == name))
}

fn divs(html: &str, matches: impl Fn(&str) -> bool) -> impl Iterator<Item = &str> {
    let mut tags = DIV.captures_iter(html);
    std::iter::from_fn(move || {
        let opening = tags.find(|tag| tag[1].is_empty() && matches(&tag[2]))?;
        let start = opening.get(0)?.end();
        let mut depth = 1;
        for tag in tags.by_ref() {
            if tag[1].is_empty() {
                depth += 1;
            } else {
                depth -= 1;
            }
            if depth == 0 {
                return Some(&html[start..tag.get(0)?.start()]);
            }
        }
        None
    })
}

fn field<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    SPAN.captures_iter(html)
        .find(|tag| has_class(&tag[1], name))
        .and_then(|tag| tag.get(2).map(|value| value.as_str()))
        .or_else(|| divs(html, |attrs| has_class(attrs, name)).next())
}

fn strong(html: &str) -> Option<&str> {
    Some(STRONG.captures(html)?.get(1)?.as_str())
}

fn plain(html: &str) -> String {
    let text = TAG.replace_all(html, " ");
    html_escape::decode_html_entities(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn display(text: &str, limit: usize) -> Option<String> {
    (!text.is_empty() && !text.chars().any(char::is_control))
        .then(|| text.chars().take(limit).collect())
}

fn number(html: &str) -> Option<String> {
    let id = plain(html).replace(' ', "");
    (!id.is_empty() && id.len() <= 64 && !id.chars().any(char::is_control)).then_some(id)
}

fn works(html: &str) -> Result<Vec<Work>, Error> {
    let mut seen = HashSet::new();
    let works: Vec<_> = ANCHOR
        .captures_iter(html)
        .filter_map(|link| {
            let attributes = link.get(1)?.as_str();
            if !has_class(attributes, "box") {
                return None;
            }
            let id = attribute(attributes, "href")?.strip_prefix("/v/")?;
            let number = number(strong(link.get(2)?.as_str())?)?;
            let title = attribute(attributes, "title").and_then(|raw| display(&plain(raw), 300));
            (work_id(id) && seen.insert(id)).then(|| Work {
                id: id.to_owned(),
                number,
                title,
            })
        })
        .take(MAX_DETAILS + 1)
        .collect();
    if works.is_empty()
        && !divs(html, |attrs| has_class(attrs, "movie-list")).any(|list| plain(list).is_empty())
    {
        return Err(invalid());
    }
    Ok(works)
}

fn magnet_link(html: &str) -> Option<(String, Option<String>)> {
    ANCHOR.captures_iter(html).find_map(|anchor| {
        let href = attribute(anchor.get(1)?.as_str(), "href")?;
        let uri = html_escape::decode_html_entities(href);
        let hash = magnet::hash_from_uri(uri.trim())?;
        let title = Url::parse(uri.trim()).ok().and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "dn")
                .and_then(|(_, value)| display(&plain(&value), 300))
        });
        Some((hash, title))
    })
}

fn detail(html: &str, work: &Work, limit: usize) -> MagnetResults {
    let shown = divs(html, |attrs| has_class(attrs, "panel-block")).find_map(|panel| {
        let label = plain(strong(panel)?);
        match label.trim_end_matches([':', '：']).trim() {
            "番號" | "番号" => number(field(panel, "value")?),
            _ => None,
        }
    });
    if !shown.is_some_and(|shown| shown.eq_ignore_ascii_case(&work.number)) {
        return Err(invalid());
    }

    let magnets = divs(html, |attrs| {
        attribute(attrs, "id") == Some("magnets-content")
    })
    .next()
    .ok_or_else(invalid)?;
    let mut rows: Vec<Resource> = Vec::new();
    let mut partial = false;
    for item in divs(magnets, |attrs| has_class(attrs, "item")) {
        let Some((hash, magnet_title)) = magnet_link(item) else {
            partial = true;
            continue;
        };
        if rows.iter().any(|row| row.id == hash) {
            continue;
        }
        let title = field(item, "name")
            .and_then(|title| display(&plain(title), 300))
            .or(magnet_title)
            .or_else(|| work.title.clone())
            .unwrap_or_else(|| work.number.clone());
        let size = field(item, "meta").and_then(|metadata| {
            let plain = plain(metadata);
            display(plain.split([',', '，']).next()?.trim(), 32)
        });
        let variant = Variant {
            size,
            ..Variant::default()
        };
        rows.push(magnet_resource(Provider::Javdb, hash, title, variant));
        if rows.len() == limit {
            break;
        }
    }
    if rows.is_empty() && !plain(magnets).contains("此影片暫無網友分享磁鏈") {
        return Err(invalid());
    }
    Ok((rows, partial))
}

pub(in crate::resource_search) async fn search(
    service: &ResourceSearch,
    search: &Search,
    deadline: Instant,
) -> MagnetResults {
    let base = &service.peach.javdb;
    let mut url = provider_url(base, "search")?;
    url.query_pairs_mut()
        .extend_pairs([("q", search.q.trim()), ("f", "all"), ("locale", "zh")]);
    let body = service.fetch(url, search.lang, deadline).await?;
    let html = INVISIBLE.replace_all(std::str::from_utf8(&body).map_err(|_| invalid())?, "");
    let works = works(&html)?;
    collect_details(works, search.limit(), |work| async move {
        let mut url = provider_url(base, &format!("v/{}", work.id))?;
        url.query_pairs_mut().append_pair("locale", "zh");
        let body = service.fetch(url, search.lang, deadline).await?;
        let html = INVISIBLE.replace_all(std::str::from_utf8(&body).map_err(|_| invalid())?, "");
        detail(&html, &work, search.limit())
    })
    .await
}
