use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    UPSTREAM, Url, Value, field, json, url,
};
use crate::account::parental::{MediaType, SearchRules};
use futures_util::{StreamExt, stream};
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
pub(super) fn text(value: &Value, keys: &[&str]) -> String {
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
pub(crate) fn adult_item(item: &Value) -> bool {
    item["adult"] == true
        || item["is_adult"] == true
        || [
            "type_name",
            "typename",
            "class",
            "vod_class",
            "content_rating",
            "certification",
        ]
        .into_iter()
        .filter_map(|key| item[key].as_str())
        .any(super::adult_category)
}

fn spotlight_item(site: &Source, item: &Value) -> bool {
    if !site.child_allowed() || adult_item(item) {
        return false;
    }
    // Some subscriptions omit the adult flag. Require a conventional category label
    // before displaying the row in the default Spotlight.
    const CATEGORIES: &[&str] = &[
        "电影",
        "动作片",
        "喜剧片",
        "爱情片",
        "剧情片",
        "科幻片",
        "恐怖片",
        "战争片",
        "悬疑片",
        "惊悚片",
        "犯罪片",
        "武侠片",
        "灾难片",
        "冒险片",
        "奇幻片",
        "动画片",
        "歌舞片",
        "家庭片",
        "历史片",
        "传记片",
        "纪录片",
        "纪录",
        "电视剧",
        "剧集",
        "连续剧",
        "国产剧",
        "大陆剧",
        "港台剧",
        "香港剧",
        "台湾剧",
        "港剧",
        "台剧",
        "韩剧",
        "日剧",
        "日韩剧",
        "韩国剧",
        "日本剧",
        "欧美剧",
        "美剧",
        "英剧",
        "泰剧",
        "泰国剧",
        "海外剧",
        "新马剧",
        "动漫",
        "动画",
        "卡通",
        "动画电影",
        "国产动漫",
        "日本动漫",
        "日韩动漫",
        "欧美动漫",
        "海外动漫",
        "综艺",
        "大陆综艺",
        "国产综艺",
        "港台综艺",
        "日韩综艺",
        "欧美综艺",
        "短剧",
        "微短剧",
        "爽文短剧",
        "movie",
        "movies",
        "film",
        "films",
        "series",
        "tv",
        "tv series",
        "anime",
        "animation",
        "documentary",
        "documentaries",
        "variety",
        "variety shows",
        "short drama",
        "short dramas",
    ];
    let category = fast2s::convert(&text(item, &["type_name"])).to_ascii_lowercase();
    CATEGORIES.contains(&category.as_str())
}

pub(super) fn media_label(label: &str) -> Option<MediaType> {
    let name = fast2s::convert(label.trim()).to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    let tokens = name
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .collect::<Vec<_>>();
    if has(&[
        "短剧",
        "微剧",
        "短篇剧",
        "竖屏剧",
        "迷你剧场",
        "short drama",
        "shortdrama",
        "microdrama",
    ]) {
        Some(MediaType::ShortDrama)
    } else if has(&["动漫", "动画", "卡通"])
        || tokens
            .iter()
            .any(|token| matches!(*token, "anime" | "animation" | "animated" | "cartoon"))
    {
        Some(MediaType::Animation)
    } else if has(&[
        "电视剧",
        "剧集",
        "连续剧",
        "网剧",
        "国产剧",
        "大陆剧",
        "港剧",
        "台剧",
        "台湾剧",
        "香港剧",
        "港台剧",
        "日剧",
        "韩剧",
        "韩国剧",
        "日本剧",
        "泰剧",
        "欧美剧",
        "海外剧",
        "新马剧",
        "美剧",
        "英剧",
    ]) || tokens
        .iter()
        .any(|token| matches!(*token, "series" | "television" | "tv"))
    {
        Some(MediaType::Series)
    } else if has(&[
        "电影",
        "动作片",
        "科幻片",
        "爱情片",
        "喜剧片",
        "剧情片",
        "恐怖片",
        "战争片",
        "悬疑片",
        "惊悚片",
        "犯罪片",
        "冒险片",
        "武侠片",
        "灾难片",
        "奇幻片",
        "古装片",
        "歌舞片",
        "历史片",
        "家庭片",
    ]) || tokens
        .iter()
        .any(|token| matches!(*token, "film" | "films" | "movie" | "movies"))
    {
        Some(MediaType::Movie)
    } else {
        None
    }
}

pub(super) fn media_type(source: &Source, row: &Value) -> Option<MediaType> {
    if source.short_drama {
        return Some(MediaType::ShortDrama);
    }
    let kinds = ["type_name", "class", "vod_class"]
        .into_iter()
        .filter_map(|key| row[key].as_str())
        .flat_map(|label| label.split([',', '，', '、', '|', '/']))
        .filter_map(media_label);
    // A more specific classification wins when an upstream labels a work more than once.
    kinds.max()
}

pub(super) fn child_permits(rules: &SearchRules, source: &Source, row: &Value) -> bool {
    let title = row["title"].as_str().or_else(|| row["vod_name"].as_str());
    title.is_none_or(|title| !rules.blocks(title))
        && media_type(source, row).is_some_and(|kind| rules.permits(kind))
}

fn basic(site: &Source, item: &Value) -> Option<Value> {
    let id = text(item, &["vod_id", "id"]);
    let title = text(item, &["vod_name", "title"]);
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let base = Url::parse(&site.address).ok();
    let poster = ["vod_pic", "pic", "poster", "cover", "vod_pic_thumb"]
        .iter()
        .find_map(|key| {
            let raw = item[*key].as_str().or_else(|| item[*key]["url"].as_str())?;
            if let Some(base) = &base {
                poster_url(raw, base)
            } else {
                poster_url(raw, &Url::parse(raw).ok()?)
            }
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
    if urls.is_empty() && site.content.is_none() {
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
    for (field, key) in [
        ("vod_actor", "actors"),
        ("vod_director", "directors"),
        ("vod_area", "area"),
        ("vod_lang", "language"),
    ] {
        let value = text(item, &[field]);
        if !value.is_empty() {
            result[key] = json!(value);
        }
    }
    if let Some(class) = item.get("class").or_else(|| item.get("vod_class")) {
        result["class"] = class.clone();
    }
    if let Some(class) = item.get("vod_class") {
        result["vod_class"] = class.clone();
    }
    if adult_item(item) {
        result["is_adult"] = json!(true);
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
            let mut entry = json!({"type_id":id,"type_name":name});
            if adult_item(v) || super::adult_category(&name) {
                entry["is_adult"] = json!(true);
            }
            Some(entry)
        });
    json!(entries.collect::<Vec<_>>())
}
pub(super) async fn payload(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    params: &[(&str, &str)],
) -> Result<Value> {
    if site.content.is_some() {
        return super::content::payload(state, site, params).await;
    }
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
    cfg.recheck_child(&state).await?;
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
    let kind = child_type(&cfg, &query)?;
    let data = if let Some(kind) = kind.filter(|_| {
        filter.is_some_and(|(_, key)| key == "type_id") && !query.contains_key("type_id")
    }) {
        type_page(&state, &cfg, site, &pg, kind).await?
    } else {
        payload(&state, site, cfg.ttl, &params).await?
    };
    cfg.recheck_child(&state).await?;
    let mut seen = HashSet::new();
    let results: Vec<_> = items(&data)
        .iter()
        .filter(|item| {
            cfg.permits_item(site, item)
                && kind.is_none_or(|kind| media_type(site, item) == Some(kind))
        })
        .filter_map(|item| Some((basic(site, item)?, item)))
        .filter(|(row, _)| {
            kind.is_none()
                || row["id"]
                    .as_str()
                    .is_some_and(|id| seen.insert(id.to_owned()))
        })
        .enumerate()
        .map(|(i, (mut row, item))| {
            if spotlight_item(site, item) {
                row["spotlight"] = json!(true);
            }
            if i < 5
                && let Some(description) = item["vod_content"].as_str()
            {
                row["desc"] = Value::from(clean(description).chars().take(240).collect::<String>());
            }
            state.catalog.relay.personal_poster(&cfg, site, &mut row);
            row
        })
        .collect();
    let meta = json!({"page":numeric(&data,&["page"],page),"pagecount":numeric(&data,&["pagecount","pageCount"],1),"total":numeric(&data,&["total"],results.len()),"limit":numeric(&data,&["limit","pageSize"],0)});
    Ok(Json(
        json!({"items":results,"meta":meta,"source":site.summary()}),
    ))
}

pub(super) fn child_type(cfg: &Sources, query: &Params) -> Result<Option<MediaType>> {
    let Some(name) = query.get("mediaType").filter(|_| cfg.child.is_some()) else {
        return Ok(None);
    };
    let kind = serde_json::from_value(Value::String(name.clone()))
        .map_err(|_| Failure(StatusCode::BAD_REQUEST, "影视类型无效"))?;
    if cfg
        .child
        .as_ref()
        .is_some_and(|child| child.rules.permits(kind))
    {
        Ok(Some(kind))
    } else {
        Err(Failure(StatusCode::FORBIDDEN, "这个影视类型尚未开启"))
    }
}

async fn type_page(
    state: &AppState,
    cfg: &Sources,
    site: &Source,
    page: &str,
    kind: MediaType,
) -> Result<Value> {
    let list = [("ac", "videolist"), ("pg", page)];
    if site.short_drama {
        return payload(state, site, cfg.ttl, &list).await;
    }
    let ids = if let Ok(data) = payload(state, site, cfg.ttl, &[("ac", "list")]).await {
        categories(&data)
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| media_type(site, entry) == Some(kind) && cfg.permits_item(site, entry))
            .map(|entry| text(entry, &["type_id"]))
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    if ids.is_empty() {
        return payload(state, site, cfg.ttl, &list).await;
    }
    // Each category keeps the source's page numbering. Limit the concurrent fan-out per source.
    let mut requests = stream::iter(ids.into_iter().map(|id| async move {
        payload(state, site, cfg.ttl, &[list[0], list[1], ("t", &id)]).await
    }))
    .buffered(3);
    let mut rows = Vec::new();
    let mut pagecount = 1;
    let mut succeeded = false;
    let requested = page.parse::<usize>().unwrap_or(1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while let Ok(Some(response)) = tokio::time::timeout_at(deadline, requests.next()).await {
        if let Ok(data) = response {
            succeeded = true;
            let count = numeric(&data, &["pagecount", "pageCount"], 1);
            pagecount = pagecount.max(count);
            if requested <= count {
                rows.extend_from_slice(items(&data));
            }
        }
    }
    if succeeded {
        Ok(json!({"list": rows, "pagecount": pagecount}))
    } else {
        payload(state, site, cfg.ttl, &list).await
    }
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
    if site.content.is_none()
        && let Some(title) = query.get("title").filter(|s| !s.trim().is_empty())
    {
        cfg.check_search(title)?;
        if cfg.include_adult_categories(site)
            && let Ok((rows, _)) = page(&state, site, cfg.ttl, title.trim(), 1).await
            && let Some(row) = rows.into_iter().find(|v| v["id"] == id)
        {
            return visible_detail(&state, &cfg, site, row).await;
        }
    }
    let row = lookup_detail(&state, site, &cfg, id).await?;
    visible_detail(&state, &cfg, site, row).await
}

async fn visible_detail(
    state: &AppState,
    cfg: &Sources,
    site: &Source,
    row: Value,
) -> Result<Json<Value>> {
    if !cfg.permits_item(site, &row) {
        return Err(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"));
    }
    cfg.recheck_child(state).await?;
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
    cfg: &Sources,
    id: &str,
) -> Result<Value> {
    lookup_detail_checked(state, site, cfg, id, std::future::ready(Ok(()))).await
}

pub(super) async fn lookup_detail_checked<E: From<Failure>>(
    state: &AppState,
    site: &Source,
    cfg: &Sources,
    id: &str,
    before_fallback: impl Future<Output = std::result::Result<(), E>>,
) -> std::result::Result<Value, E> {
    let detail = api_detail(state, site, cfg.ttl, id).await;
    if site.detail.is_empty() || cfg.child.is_some() {
        return detail.map_err(Into::into);
    }
    match detail {
        Ok(mut row) => {
            if cfg.permits_item(site, &row) && row["episodes"].as_array().is_some_and(Vec::is_empty)
            {
                before_fallback.await?;
                if let Ok(mut html) = html_detail(state, site, cfg.ttl, id).await {
                    // HTML lacks classification. Keep the CMS metadata when supplying missing links.
                    row["episodes"] = html["episodes"].take();
                    row["episodes_titles"] = html["episodes_titles"].take();
                }
            }
            Ok(row)
        }
        Err(error) if cfg.include_adult_categories(site) => {
            before_fallback.await?;
            html_detail(state, site, cfg.ttl, id)
                .await
                .or(Err(error))
                .map_err(Into::into)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) async fn api_detail(
    state: &AppState,
    site: &Source,
    ttl: Duration,
    id: &str,
) -> Result<Value> {
    if site.content.is_some() {
        return super::content::detail(state, site, id).await;
    }
    let data = payload(state, site, ttl, &[("ac", "videolist"), ("ids", id)]).await?;
    items(&data)
        .iter()
        .filter_map(|v| video(site, v, true))
        .find(|v| v["id"] == id)
        .ok_or(Failure(StatusCode::NOT_FOUND, "未找到匹配的视频源"))
}
