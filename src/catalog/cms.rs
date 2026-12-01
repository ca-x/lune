use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    UPSTREAM, Value, field, json, url,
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
fn basic(item: &Value) -> Option<Value> {
    let id = text(item, &["vod_id", "id"]);
    let title = text(item, &["vod_name", "title"]);
    if id.is_empty() || title.is_empty() {
        return None;
    }
    Some(
        json!({"id":id,"title":title,"year":text(item,&["vod_year","year"]),"poster":text(item,&["vod_pic","pic"]),"type_name":text(item,&["type_name"]),"remarks":text(item,&["vod_remarks","remarks"])}),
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
    let mut result = basic(item)?;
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
    let body = state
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
    match serde_json::from_slice(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body)) {
        Ok(value) => Ok(value),
        Err(_) => {
            state.catalog.cache.lock().await.discard(&body);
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
    Ok(Json(json!({"categories":categories(&body)})))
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
        params.push((upstream, value));
    }
    let data = payload(&state, site, cfg.ttl, &params).await?;
    let results: Vec<_> = items(&data)
        .iter()
        .filter_map(|item| Some((basic(item)?, item)))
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
    let bytes = state
        .catalog
        .fetch(site, endpoint, ttl, super::CacheKind::Vod)
        .await?;
    let body = String::from_utf8_lossy(&bytes);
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
        return Err(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"));
    }
    Ok(
        json!({"id":id,"title":capture(&HEADING),"poster":COVER.find(&body).map(|m|m.as_str()).unwrap_or_default(),"episodes_titles":(1..=episodes.len()).map(|i|i.to_string()).collect::<Vec<_>>(),"episodes":episodes,"year":capture(&DETAIL_YEAR),"desc":capture(&SKETCH),"source":site.key,"source_name":site.name}),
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
    if let Some(title) = query.get("title").filter(|s| !s.trim().is_empty())
        && let Ok((rows, _)) = page(&state, site, cfg.ttl, title.trim(), 1).await
        && let Some(row) = rows.into_iter().find(|v| v["id"] == id)
    {
        return Ok(Json(state.catalog.relay.vod(&cfg, site, row)));
    }
    let row = lookup_detail(&state, site, cfg.ttl, id).await?;
    Ok(Json(state.catalog.relay.vod(&cfg, site, row)))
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
    if !site.detail.is_empty()
        && let Ok(result) = html_detail(state, site, ttl, id).await
    {
        return Ok(result);
    }
    let data = payload(state, site, ttl, &[("ac", "videolist"), ("ids", id)]).await?;
    items(&data)
        .iter()
        .filter_map(|v| video(site, v, true))
        .find(|v| v["id"] == id)
        .ok_or(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"))
}
