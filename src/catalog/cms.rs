use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    UPSTREAM, Url, Value, field, json, url,
};
use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};

static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("HTML tag pattern"));
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]{4}").expect("year pattern"));
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://[^"'\s#$<>]+?\.m3u8(?:\?[^"'\s#$<>]*)?"#).expect("playlist URL pattern")
});
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<h1\b[^>]*>(.*?)</h1>").expect("heading pattern"));
static SKETCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*class=["']sketch["'][^>]*>(.*?)</div>"#)
        .expect("synopsis pattern")
});
static COVER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^"'\s<>]+?\.jpg"#).expect("poster pattern"));
static IMAGE_META: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<meta\s+[^<>]*?(?:property|name)\s*=\s*["'](?:og:image(?::url)?|twitter:image)["'][^<>]*>"#).expect("image metadata pattern")
});
static META_CONTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)\scontent\s*=\s*(?:"([^"]+)"|'([^']+)')"#)
        .expect("image URL attribute pattern")
});
static DETAIL_YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r">([0-9]{4})<").expect("HTML year pattern"));
static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"第([一二三四五六七八九十]|[0-9]+)(季|部|集|期)").expect("season qualifier")
});
static SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?)([0-9]+)$").expect("season suffix"));

pub(super) fn variants(query: &str) -> Vec<String> {
    let query = query.trim();
    let numerals = [
        "", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十",
    ];
    let season = SEASON
        .captures(query)
        .and_then(|c| {
            if let Some(n) = numerals.iter().position(|v| *v == &c[1]) {
                let base = query.replacen(&c[0], "", 1);
                return (!base.trim().is_empty()).then(|| format!("{}{n}", base.trim()));
            }
            let n = c[1]
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=10).contains(n))?;
            Some(query.replacen(&c[0], &format!("第{}{}", numerals[n], &c[2]), 1))
        })
        .or_else(|| {
            let c = SUFFIX.captures(query)?;
            let n = c[2]
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=10).contains(n))?;
            Some(format!("{}第{}季", c[1].trim(), numerals[n]))
        });
    let alternate = season.unwrap_or_else(|| {
        if query.contains('：') {
            return query.replace('：', " ");
        }
        if query.contains(':') {
            return query.replace(':', " ");
        }
        if query.contains(['《', '》']) {
            return query.replace(['《', '》'], "");
        }
        if query.contains(' ') {
            let words: Vec<_> = query.split_whitespace().collect();
            if let ([first, .., last], true) = (
                &words[..],
                words
                    .last()
                    .is_some_and(|word| word.contains(['第', '季', '集', '部', '篇', '章'])),
            ) {
                return format!("{first}{last}");
            }
            return words.concat();
        }
        fast2s::convert(query)
    });
    if alternate == query || alternate.is_empty() {
        vec![query.into()]
    } else {
        vec![query.into(), alternate]
    }
}
fn text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| match &value[k] {
            Value::String(s) => Some(s.trim().to_owned()),
            Value::Number(num) => Some(num.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}
fn clean(raw: &str) -> String {
    let lines = TAGS.replace_all(raw, "\n");
    let cleaned = lines
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    html_escape::decode_html_entities(&cleaned).into_owned()
}
pub(super) fn items(data: &Value) -> &[Value] {
    data["list"]
        .as_array()
        .or_else(|| data["data"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn numeric(v: &Value, keys: &[&str], fallback: usize) -> usize {
    text(v, keys).parse().unwrap_or(fallback)
}
fn poster_url(value: &str, base: &Url) -> Option<String> {
    let value = html_escape::decode_html_entities(value.trim());
    if value.is_empty() {
        return None;
    }
    let url = base.join(&value).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host() && !url.authority().contains('@'))
        .then(|| url.into())
}
pub(super) fn adult_item(item: &Value) -> bool {
    item["type_name"]
        .as_str()
        .is_some_and(super::adult_category)
}

fn basic(site: &Source, item: &Value) -> Option<Value> {
    let id = text(item, &["vod_id", "id"]);
    let title = text(item, &["vod_name", "title"]);
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let poster = Url::parse(&site.address)
        .ok()
        .and_then(|base| {
            ["vod_pic", "pic", "poster", "cover", "vod_pic_thumb"]
                .iter()
                .find_map(|key| poster_url(item[*key].as_str()?, &base))
        })
        .unwrap_or_default();
    Some(
        json!({"id":id,"title":title,"year":text(item,&["vod_year","year"]),"poster":poster,"type_name":text(item,&["type_name"]),"remarks":text(item,&["vod_remarks","remarks"])}),
    )
}
fn playback(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut best = (Vec::new(), Vec::new());
    for line in raw.split("$$$") {
        let mut urls = Vec::new();
        let mut labels = Vec::new();
        for episode in line.split('#') {
            let (label, address) = episode.split_once('$').unwrap_or(("", episode));
            let Ok(parsed) = url(address.trim()) else {
                continue;
            };
            let path = parsed.path().to_ascii_lowercase();
            if ![".m3u8", ".mp4", ".webm", ".m4v"]
                .iter()
                .any(|ext| path.ends_with(ext))
            {
                continue;
            }
            urls.push(parsed.to_string());
            labels.push(if label.trim().is_empty() {
                urls.len().to_string()
            } else {
                label.trim().to_owned()
            });
        }
        if urls.len() > best.0.len() {
            best = (urls, labels);
        }
    }
    best
}
pub(super) fn video(site: &Source, item: &Value, detail: bool) -> Option<Value> {
    let mut result = basic(site, item)?;
    let content = text(item, &["vod_content"]);
    let (mut urls, titles) = playback(item["vod_play_url"].as_str().unwrap_or_default());
    if urls.is_empty() {
        if !detail {
            return None;
        }
        urls = LINK
            .find_iter(&content)
            .map(|m| m.as_str().into())
            .collect();
    }
    if !detail {
        result["title"] = json!(
            result["title"]
                .as_str()?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    let year = result["year"].as_str().unwrap_or_default();
    result["year"] = json!(if year.is_empty() {
        "unknown"
    } else {
        YEAR.find(year).map(|v| v.as_str()).unwrap_or_default()
    });
    result["source"] = json!(site.key);
    result["source_name"] = json!(site.name);
    result["episodes"] = json!(urls);
    result["episodes_titles"] = json!(titles);
    result["desc"] = json!(clean(&content));
    if let Some(class) = item.get("vod_class") {
        result["class"] = class.clone()
    }
    if let Some(id) = item.get("vod_douban_id") {
        result["douban_id"] = id.clone()
    }
    Some(result)
}
pub(super) fn categories(data: &Value) -> Value {
    let entries = data["class"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = ["type_id", "typeid", "id"].iter().find_map(|k| v.get(k))?;
            let name = text(v, &["type_name", "typename", "name"]);
            if name.is_empty() || !(id.is_number() || id.is_string()) || id == 0 || id == "" {
                return None;
            }
            Some(json!({"type_id":id,"type_name":name}))
        });
    json!(entries.collect::<Vec<_>>())
}
pub(super) async fn payload(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    params: &[(&str, &str)],
) -> Result<Value> {
    let document = state
        .catalog
        .fetch(
            site,
            site.endpoint(params)?,
            ttl,
            if params.iter().any(|(k, _)| *k == "wd") {
                super::CacheKind::Search
            } else {
                super::CacheKind::Vod
            },
        )
        .await?;
    let body = &document.bytes;
    match serde_json::from_slice(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body)) {
        Ok(value) => {
            state.catalog.accepted(&document).await;
            Ok(value)
        }
        Err(_) => {
            state.catalog.discard(&document).await;
            Err(UPSTREAM)
        }
    }
}
pub(super) async fn category_list(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    let site = cfg.site(field(&query, "source")?)?;
    let body = payload(&state, site, cfg.ttl, &[("ac", "list")]).await?;
    let mut categories = categories(&body);
    if let Some(entries) = categories.as_array_mut() {
        entries.retain(|entry| cfg.permits_item(site, entry));
    }
    Ok(Json(json!({"categories":categories})))
}
async fn browse(
    state: AppState,
    cfg: Sources,
    query: Params,
    filter: Option<(&str, &str)>,
) -> Result<Json<Value>> {
    let site = cfg.site(field(&query, "source")?)?;
    let page = query
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let pg = page.to_string();
    let mut params = vec![("ac", "videolist"), ("pg", &pg)];
    if let Some((upstream, k)) = filter
        && let Some(value) = query.get(k).filter(|s| !s.is_empty())
    {
        if k == "q" {
            cfg.check_search(value)?;
        }
        params.push((upstream, value));
    }
    let data = payload(&state, site, cfg.ttl, &params).await?;
    let results: Vec<_> = items(&data)
        .iter()
        .filter(|item| cfg.permits_item(site, item))
        .filter_map(|item| Some((basic(site, item)?, item)))
        .enumerate()
        .map(|(i, (mut row, item))| {
            if i < 5
                && let Some(description) = item["vod_content"].as_str()
            {
                row["desc"] = Value::from(clean(description).chars().take(240).collect::<String>());
            }
            row
        })
        .collect();
    let meta = json!({"page":numeric(&data,&["page"],page),"pagecount":numeric(&data,&["pagecount","pageCount"],1),"total":numeric(&data,&["total"],results.len()),"limit":numeric(&data,&["limit","pageSize"],0)});
    Ok(Json(
        json!({"items":results,"meta":meta,"source":site.summary()}),
    ))
}
pub(super) async fn list(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    browse(state, cfg, query, Some(("t", "type_id"))).await
}
pub(super) async fn browse_search(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    field(&query, "q")?;
    browse(state, cfg, query, Some(("wd", "q"))).await
}
pub(super) async fn page(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    query: &str,
    page: usize,
) -> Result<(Vec<Value>, usize)> {
    let pg = page.to_string();
    let mut params = vec![("ac", "videolist"), ("wd", query)];
    if page > 1 {
        params.push(("pg", &pg));
    }
    let data = payload(state, site, ttl, &params).await?;
    let pages = numeric(&data, &["pagecount", "pageCount"], 1);
    Ok((
        items(&data)
            .iter()
            .filter_map(|v| video(site, v, false))
            .collect(),
        pages,
    ))
}
async fn html_detail(state: &AppState, site: &Source, ttl: Duration, id: &str) -> Result<Value> {
    let mut endpoint = url(&site.detail)?;
    endpoint.set_path(&format!(
        "{}/index.php/vod/detail/id/{id}.html",
        endpoint.path().trim_end_matches('/')
    ));
    let document = state
        .catalog
        .fetch(site, endpoint, ttl, super::CacheKind::Html)
        .await?;
    let body = String::from_utf8_lossy(&document.bytes);
    let capture = |expr: &Regex| {
        expr.captures(&body)
            .and_then(|c| c.get(1))
            .map(|m| clean(m.as_str()))
            .unwrap_or_default()
    };
    let mut seen = HashSet::new();
    let episodes: Vec<_> = LINK
        .find_iter(&body)
        .map(|m| m.as_str())
        .filter(|s| seen.insert(*s))
        .collect();
    if episodes.is_empty() {
        state.catalog.discard(&document).await;
        return Err(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"));
    }
    state.catalog.accepted(&document).await;
    let poster = IMAGE_META
        .find_iter(&body)
        .find_map(|tag| {
            let attrs = META_CONTENT.captures(tag.as_str())?;
            poster_url(
                attrs.get(1).or_else(|| attrs.get(2))?.as_str(),
                &document.url,
            )
        })
        .or_else(|| poster_url(COVER.find(&body)?.as_str(), &document.url))
        .unwrap_or_default();
    Ok(
        json!({"id":id,"title":capture(&HEADING),"poster":poster,"episodes_titles":(1..=episodes.len()).map(|i|i.to_string()).collect::<Vec<_>>(),"episodes":episodes,"year":capture(&DETAIL_YEAR),"desc":capture(&SKETCH),"source":site.key,"source_name":site.name}),
    )
}
pub(super) async fn detail(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    let id = field(&query, "id")?;
    validate_id(id)?;
    let site = cfg
        .site(field(&query, "source")?)
        .map_err(|_| Failure(StatusCode::BAD_REQUEST, "无效的API来源"))?;
    if let Some(title) = query.get("title").filter(|s| !s.trim().is_empty()) {
        cfg.check_search(title)?;
        if let Ok((rows, _)) = page(&state, site, cfg.ttl, title.trim(), 1).await
            && let Some(row) = rows.into_iter().find(|v| v["id"] == id)
        {
            return visible_detail(&state, &cfg, site, row);
        }
    }
    let row = if cfg.child.is_some() {
        // The HTML detail adapter omits categories. Use the source's structured record for children.
        api_detail(&state, site, cfg.ttl, id).await?
    } else {
        lookup_detail(&state, site, cfg.ttl, id).await?
    };
    visible_detail(&state, &cfg, site, row)
}

fn visible_detail(
    state: &AppState,
    cfg: &Sources,
    site: &Source,
    row: Value,
) -> Result<Json<Value>> {
    if !cfg.permits_item(site, &row) {
        return Err(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"));
    }
    Ok(Json(state.catalog.relay.vod(cfg, site, row)))
}
pub(super) fn validate_id(id: &str) -> Result<()> {
    if !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(())
    } else {
        Err(Failure(StatusCode::BAD_REQUEST, "无效的视频ID格式"))
    }
}
pub(super) async fn lookup_detail(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    id: &str,
) -> Result<Value> {
    lookup_detail_checked(state, site, ttl, id, std::future::ready(Ok(()))).await
}

pub(super) async fn lookup_detail_checked<E: From<Failure>>(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    id: &str,
    before_fallback: impl Future<Output = std::result::Result<(), E>>,
) -> std::result::Result<Value, E> {
    if !site.detail.is_empty() {
        if let Ok(result) = html_detail(state, site, ttl, id).await {
            return Ok(result);
        }
        before_fallback.await?;
    }
    Ok(api_detail(state, site, ttl, id).await?)
}

async fn api_detail(state: &AppState, site: &Source, ttl: Duration, id: &str) -> Result<Value> {
    let data = payload(state, site, ttl, &[("ac", "videolist"), ("ids", id)]).await?;
    items(&data)
        .iter()
        .filter_map(|v| video(site, v, true))
        .find(|v| v["id"] == id)
        .ok_or(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"))
}
