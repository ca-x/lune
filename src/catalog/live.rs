use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    Url, Value, field, json, url,
};
use super::{decode_text, relay::StreamHeaders};
use axum::http::{HeaderValue, header};
use futures_util::{StreamExt, stream};
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    io::Read,
    sync::LazyLock,
};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(super) struct Channel {
    pub(super) id: String,
    tvg_id: String,
    pub(super) name: String,
    logo: String,
    pub(super) group: String,
    pub(super) url: String,
    #[serde(skip)]
    headers: StreamHeaders,
}
pub(super) struct Playlist {
    pub(super) channels: Vec<Channel>,
    pub(super) epg: String,
}
static ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([\w-]+)\s*=\s*["']([^"']*)["']"#).expect("playlist attribute syntax")
});
fn resolved(base: &Url, value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    base.join(value.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(String::from)
        .unwrap_or_default()
}
fn attributes(line: &str) -> HashMap<&str, &str> {
    ATTR.captures_iter(line)
        .filter_map(|m| Some((m.get(1)?.as_str(), m.get(2)?.as_str())))
        .collect()
}
fn set_header(headers: &mut StreamHeaders, name: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() || value.len() > 512 || HeaderValue::from_str(value).is_err() {
        return;
    }
    match name.trim().to_ascii_lowercase().as_str() {
        "http-user-agent" | "user-agent" => headers.user_agent = Some(value.into()),
        "http-referrer" | "http-referer" | "referer" | "referrer"
            if Url::parse(value).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.username().is_empty()
                    && u.password().is_none()
            }) =>
        {
            headers.referer = Some(value.into())
        }
        _ => {}
    }
}

pub(super) fn playlist(key: &str, base: &Url, document: &str) -> Playlist {
    let mut result = Playlist {
        channels: Vec::new(),
        epg: String::new(),
    };
    let mut pending = None;
    let mut headers = StreamHeaders::default();
    let mut group = "默认分组";
    for line in document
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if line.starts_with("#EXTM3U") {
            let attr = attributes(line);
            if let Some(value) = attr.get("x-tvg-url").or_else(|| attr.get("url-tvg")) {
                result.epg = resolved(base, value.split(',').next().unwrap_or_default());
            }
            continue;
        }
        if line.starts_with("#EXTINF:") {
            let attr = attributes(line);
            let title = line
                .rsplit_once(',')
                .map(|(_, n)| n.trim())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| attr.get("tvg-name").copied().unwrap_or_default());
            headers = StreamHeaders::default();
            pending = Some((title, attr));
            continue;
        }
        if let Some(option) = line.strip_prefix("#EXTVLCOPT:") {
            if let Some((key, value)) = option.split_once('=') {
                set_header(&mut headers, key, value);
            }
            continue;
        }
        if let Some(raw) = line.strip_prefix("#EXTHTTP:") {
            if let Ok(Value::Object(values)) = serde_json::from_str(raw) {
                for (key, value) in values {
                    if let Some(value) = value.as_str() {
                        set_header(&mut headers, &key, value);
                    }
                }
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let options = std::mem::take(&mut headers);
        let m3u = pending.is_some();
        let (name, group, tvg_id, logo, stream) = if let Some((title, attrs)) = pending.take() {
            (
                title,
                attrs.get("group-title").copied().unwrap_or("无分组"),
                attrs.get("tvg-id").copied().unwrap_or_default(),
                attrs.get("tvg-logo").copied().unwrap_or_default(),
                line,
            )
        } else if let Some((title, stream)) = line.split_once(',') {
            if stream.trim() == "#genre#" {
                group = title.trim();
                continue;
            }
            (title.trim(), group, title.trim(), "", stream)
        } else {
            continue;
        };
        for (index, line) in stream.split(|c| !m3u && c == '#').take(32).enumerate() {
            // A plain URL fragment is not a second channel.
            if index > 0
                && !["http://", "https://"]
                    .iter()
                    .any(|s| line.trim_start().starts_with(*s))
            {
                continue;
            }
            let mut headers = options.clone();
            let line = if m3u {
                line
            } else {
                line.split('$').next().unwrap_or_default()
            };
            let address = if let Some((address, fields)) = line.split_once('|') {
                for (name, value) in url::form_urlencoded::parse(fields.as_bytes()) {
                    set_header(&mut headers, &name, &value);
                }
                address
            } else {
                line
            };
            let address = resolved(base, address.trim());
            if !name.is_empty() && !address.is_empty() {
                result.channels.push(Channel {
                    id: format!("{key}-{}", result.channels.len()),
                    tvg_id: tvg_id.into(),
                    name: name.into(),
                    logo: resolved(base, logo),
                    group: group.into(),
                    url: address,
                    headers,
                });
            }
        }
    }
    let mut seen = HashSet::new();
    result.channels.retain(|channel| {
        seen.insert((
            stream_identity(&channel.url).to_owned(),
            channel.headers.clone(),
        ))
    });
    result
}
fn stream_identity(url: &str) -> &str {
    url.split_once('#').map_or(url, |(address, _)| address)
}
pub(super) async fn load(state: &AppState, source: &Source, ttl: Duration) -> Result<Playlist> {
    let base = url(&source.address)?;
    let first = state
        .catalog
        .fetch_from(source, &base, &base, ttl, super::CacheKind::Live)
        .await?;
    // Resolve nested TVBox and playlist references against the final URL of each response.
    let text = decode_text(&first.bytes);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let nested = if text.starts_with('{')
        && let Ok(wrapper) = serde_json::from_str::<Value>(text)
        && let Some(link) = wrapper["lives"]
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item["url"].as_str())
    {
        let result = match first.url.join(link) {
            Ok(endpoint) => {
                state
                    .catalog
                    .fetch_from(source, &base, &endpoint, ttl, super::CacheKind::Live)
                    .await
            }
            Err(_) => Err(super::UPSTREAM),
        };
        match result {
            Ok(child) => Some(child),
            Err(error) => {
                state.catalog.discard(&first).await;
                return Err(error);
            }
        }
    } else {
        None
    };
    let document = nested.as_ref().unwrap_or(&first);
    let raw = if nested.is_some() {
        decode_text(&document.bytes)
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let endpoint = &document.url;
    let mut list = playlist(&source.key, endpoint, &raw);
    if raw.contains("#EXT-X-") && raw.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
        list.channels = vec![Channel {
            id: format!("{}-0", source.key),
            tvg_id: String::new(),
            name: source.name.clone(),
            logo: String::new(),
            group: "无分组".into(),
            url: endpoint.to_string(),
            headers: StreamHeaders::default(),
        }];
    }
    if !source.epg.is_empty() {
        list.epg = source.epg.clone();
    }
    if !list.channels.is_empty() {
        state.catalog.accepted(document).await;
        if nested.is_some() {
            state.catalog.accepted(&first).await;
        }
    } else {
        state.catalog.discard(document).await;
        if nested.is_some() {
            state.catalog.discard(&first).await;
        }
    }
    Ok(list)
}
pub(super) async fn sources(cfg: Sources) -> Result<Json<Value>> {
    Ok(Json(
        json!({"success":true,"data":cfg.lives.iter().map(Source::summary).collect::<Vec<_>>()}),
    ))
}
fn favorite_key(source: &str, channel: &Channel, shared_ids: &HashSet<String>) -> String {
    let (kind, value) = if channel.tvg_id.is_empty() || shared_ids.contains(&channel.tvg_id) {
        ("stream", stream_identity(&channel.url))
    } else {
        ("tvg", channel.tvg_id.as_str())
    };
    let mut hash = Sha256::new();
    hash.update((source.len() as u64).to_be_bytes());
    hash.update(source);
    hash.update(kind);
    hash.update(value);
    if kind == "stream" && channel.headers != StreamHeaders::default() {
        hash.update([0]);
        hash.update(channel.headers.user_agent.as_deref().unwrap_or_default());
        hash.update([0]);
        hash.update(channel.headers.referer.as_deref().unwrap_or_default());
    }
    format!("{:x}", hash.finalize())
}

pub(super) async fn channels(
    State(state): State<AppState>,
    cfg: Sources,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    let site = cfg.live(field(&params, "source")?)?;
    let list = load(&state, site, cfg.ttl).await?;
    let mut known_ids = HashSet::new();
    let mut shared_ids = HashSet::new();
    for channel in &list.channels {
        if !channel.tvg_id.is_empty() && !known_ids.insert(channel.tvg_id.as_str()) {
            shared_ids.insert(channel.tvg_id.clone());
        }
    }
    let channels = list
        .channels
        .into_iter()
        .map(|channel| {
            let playback = state
                .catalog
                .relay
                .live(&cfg, site, &channel.url, &channel.headers);
            let mut data = json!(channel);
            if channel.headers != StreamHeaders::default() {
                data["url"] = json!(playback);
            }
            data["playback_url"] = json!(playback);
            data["favoriteKey"] = json!(favorite_key(&site.key, &channel, &shared_ids));
            data
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({"success":true,"data":channels})))
}
fn stream_line(channel: &Channel) -> String {
    let mut output = String::new();
    if let Some(ua) = &channel.headers.user_agent {
        let _ = writeln!(output, "#EXTVLCOPT:http-user-agent={ua}");
    }
    if let Some(referer) = &channel.headers.referer {
        let _ = writeln!(output, "#EXTVLCOPT:http-referrer={referer}");
    }
    output.push_str(&channel.url);
    output
}

pub(super) async fn merged(
    State(state): State<AppState>,
    cfg: Sources,
) -> Result<([(header::HeaderName, &'static str); 2], String)> {
    let requests = cfg
        .lives
        .iter()
        .map(|source| {
            let task = load(&state, source, cfg.ttl);
            async move { (source, task.await) }
        })
        .collect::<Vec<_>>();
    let mut sources = stream::iter(requests).buffered(4);
    let mut output = String::from("#EXTM3U\n");
    let mut seen = HashSet::new();
    let escape = |s: &str| s.replace(['\r', '\n', '"'], " ");
    while let Some((source, result)) = sources.next().await {
        if let Ok(list) = result {
            for c in list.channels {
                if !seen.insert((stream_identity(&c.url).to_owned(), c.headers.clone())) {
                    continue;
                }
                let group = if c.group == "无分组" {
                    &source.name
                } else {
                    &c.group
                };
                let _ = writeln!(
                    output,
                    "#EXTINF:-1 tvg-id=\"{}\" tvg-logo=\"{}\" group-title=\"{}\",{}\n{}",
                    escape(&c.tvg_id),
                    escape(&c.logo),
                    escape(group),
                    escape(&c.name),
                    stream_line(&c)
                );
            }
        }
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-mpegurl"),
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        output,
    ))
}
fn channel_name(name: &str) -> String {
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:\[[^\]]*\]\s*)?(?:\d+\s+)?").expect("channel prefix"));
    static QUALITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:\s*(?:fhd|uhd|hd|4k)\s*$|\s+(?:fhd|uhd|hd|4k)\s+)")
            .expect("channel quality")
    });
    let name = PREFIX.replace(name.trim(), "");
    QUALITY
        .replace_all(&name, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn schedule(xml: &str, id: &str, name: &str) -> Option<(String, Vec<Value>)> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 250_000,
            ..Default::default()
        },
    )
    .ok()?;
    if !doc.root_element().has_tag_name("tv") {
        return None;
    }
    let channels = || {
        doc.root_element()
            .children()
            .filter(|n| n.has_tag_name("channel"))
    };
    let channel = channels()
        .find(|n| n.attribute("id") == Some(id))
        .or_else(|| {
            let normalized = channel_name(name);
            channels().find(|n| {
                n.children().any(|c| {
                    c.has_tag_name("display-name")
                        && c.text().is_some_and(|s| channel_name(s) == normalized)
                })
            })
        });
    let logo = channel
        .and_then(|n| {
            n.children()
                .find(|c| c.has_tag_name("icon"))?
                .attribute("src")
        })
        .unwrap_or_default()
        .to_owned();
    let mapped = channel.and_then(|n| n.attribute("id")).unwrap_or(id);
    let programs = doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("programme") && n.attribute("channel") == Some(mapped))
        .filter_map(|p| {
            let title = p.children().find(|n| n.has_tag_name("title"))?.text()?;
            Some(json!({"start":p.attribute("start")?, "end":p.attribute("stop")?, "title":title}))
        })
        .collect();
    Some((logo, programs))
}

const GUIDE_UNAVAILABLE: Failure = Failure(StatusCode::BAD_GATEWAY, "节目单暂时无法读取");
const MAX_GUIDE_BYTES: u64 = 32 * 1024 * 1024;
static GUIDE_PARSERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn guide(body: &[u8], id: &str, name: &str) -> Option<(String, Vec<Value>)> {
    let mut inflated = Vec::new();
    let xml = if body.starts_with(&[0x1f, 0x8b]) {
        let len = flate2::read::MultiGzDecoder::new(body)
            .take(MAX_GUIDE_BYTES + 1)
            .read_to_end(&mut inflated)
            .ok()?;
        if len as u64 > MAX_GUIDE_BYTES {
            return None;
        }
        inflated.as_slice()
    } else {
        body
    };
    schedule(std::str::from_utf8(xml).ok()?, id, name)
}
pub(super) async fn epg(
    State(state): State<AppState>,
    cfg: Sources,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    let key = field(&params, "source")?;
    let id = field(&params, "tvgId")?;
    let mut data = json!({"source":key,"tvgId":id,"epgUrl":"","logo":"","programs":[]});
    if let Ok(site) = cfg.live(key) {
        let list = load(&state, site, cfg.ttl)
            .await
            .map_err(|_| GUIDE_UNAVAILABLE)?;
        let name = list
            .channels
            .iter()
            .find(|c| c.tvg_id == id || c.name == id)
            .map(|c| c.name.as_str())
            .unwrap_or(id);
        if !list.epg.is_empty() {
            let endpoint = url(&list.epg).map_err(|_| GUIDE_UNAVAILABLE)?;
            let configured = if site.epg.is_empty() {
                url(&site.address)?
            } else {
                endpoint.clone()
            };
            let document = state
                .catalog
                .fetch_from(
                    site,
                    &configured,
                    &endpoint,
                    cfg.ttl,
                    super::CacheKind::Guide,
                )
                .await
                .map_err(|_| GUIDE_UNAVAILABLE)?;
            let mut display_url = endpoint;
            display_url.set_query(None);
            display_url.set_fragment(None);
            data["epgUrl"] = json!(display_url.as_str());
            let permit = GUIDE_PARSERS
                .acquire()
                .await
                .map_err(|_| GUIDE_UNAVAILABLE)?;
            let (id, name) = (id.to_owned(), name.to_owned());
            let doc = document.bytes.clone();
            let parsed = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                guide(&doc, &id, &name)
            })
            .await
            .map_err(|_| GUIDE_UNAVAILABLE)?;
            let Some((logo, programs)) = parsed else {
                // A transient upstream error can be an HTTP 200 document. Allow a real retry.
                state.catalog.discard(&document).await;
                return Err(GUIDE_UNAVAILABLE);
            };
            state.catalog.accepted(&document).await;
            data["logo"] = json!(logo);
            data["programs"] = json!(programs);
        }
    }
    Ok(Json(json!({"success":true,"data":data})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_gbk_txt_backups_and_keeps_headers_per_stream() {
        let input = "央视频道,#genre#\n新闻,https://tv.test/1|User-Agent=My%20TV&Cookie=secret#https://tv.test/2$备用";
        let bytes = encoding_rs::GBK.encode(input).0;
        let base = Url::parse("https://tv.test").unwrap();
        let list = playlist("news", &base, &decode_text(&bytes));
        assert_eq!(list.channels.len(), 2);
        assert_eq!(list.channels[0].name, "新闻");
        assert_eq!(list.channels[1].group, "央视频道");
        assert_eq!(
            stream_line(&list.channels[0]),
            "#EXTVLCOPT:http-user-agent=My TV\nhttps://tv.test/1"
        );
        assert_eq!(stream_line(&list.channels[1]), "https://tv.test/2");
    }

    #[test]
    fn m3u_header_variants_are_distinct_and_never_leak_to_next_item() {
        let input = r#"#EXTM3U
#EXTINF:-1,Test
#EXTVLCOPT:http-user-agent=One
#EXTHTTP:{"Referer":"https://tv.test/","Authorization":"secret"}
stream.m3u8
#EXTINF:-1,Test
stream.m3u8|User-Agent=Two&Referer=bad%0D%0AX-Test
#EXTINF:-1,Other
other.m3u8
"#;
        let base = Url::parse("https://tv.test").unwrap();
        let list = playlist("test", &base, input);
        assert_eq!(list.channels.len(), 3);
        assert_eq!(
            stream_line(&list.channels[0]),
            "#EXTVLCOPT:http-user-agent=One\n#EXTVLCOPT:http-referrer=https://tv.test/\nhttps://tv.test/stream.m3u8"
        );
        assert_eq!(
            stream_line(&list.channels[1]),
            "#EXTVLCOPT:http-user-agent=Two\nhttps://tv.test/stream.m3u8"
        );
        assert_eq!(list.channels[2].headers, StreamHeaders::default());
        let id = |i| favorite_key("test", &list.channels[i], &HashSet::new());
        assert_ne!(id(0), id(1));
    }

    #[test]
    fn xmltv_maps_names_when_channel_identifiers_differ() {
        let xml = r#"<tv><channel id="guide1"><display-name>News</display-name><icon src="https://tv.test/news.png"/></channel><programme start="20261201090000 +0000" stop="20261201100000 +0000" channel="guide1"><title>早间 &amp; 新闻</title></programme></tv>"#;
        let (logo, programs) = schedule(xml, "01", "News").expect("XMLTV schedule");
        assert!(logo.ends_with("news.png"));
        assert_eq!(programs[0]["title"], "早间 & 新闻");
    }

    #[test]
    fn gzip_guide_matches_channel_quality_labels_and_rejects_invalid_documents() {
        use std::io::Write;
        let xml = r#"<!DOCTYPE tv SYSTEM "xmltv.dtd"><tv><channel id="local"><display-name>World News</display-name></channel><programme start="20261201090000 +0800" stop="20261201100000 +0800" channel="local"><title>Morning news</title></programme></tv>"#;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(xml.as_bytes()).unwrap();
        let bytes = gzip.finish().unwrap();
        let (_, schedule) =
            guide(&bytes, "[TV] 01 World News HD", "[TV] 01 World News HD").unwrap();
        assert_eq!(schedule[0]["title"], "Morning news");
        assert!(guide(&bytes[..5], "local", "local").is_none());
        assert!(guide(b"<html>not a guide</html>", "local", "local").is_none());
        assert!(guide(b"<tv/>", "local", "local").unwrap().1.is_empty());
    }
    #[tokio::test]
    async fn redirected_tvbox_and_channel_list_use_the_final_url_even_on_warm_reads() {
        use axum::{Router, response::Redirect, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/entry", get(|| async { Redirect::temporary("/box/index.json") }))
            .route("/box/index.json", get(|| async { "\u{feff}{\"lives\":[{\"url\":\"channels\"}]}" }))
            .route("/box/channels", get(|| async { Redirect::temporary("/lineup/list.m3u") }))
            .route("/lineup/list.m3u", get(|| async { "#EXTM3U url-tvg=\"epg.xml\"\n#EXTINF:-1 tvg-logo=\"icon.png\",Morning\nvideo.m3u8\n" }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let state = AppState {
            db: crate::storage::connect("sqlite::memory:").await.unwrap(),
            http: reqwest::Client::new(),
            owner: "owner".into(),
            rooms: Default::default(),
            licenses: Default::default(),
            plugins: crate::plugins::Runtime::start().await.unwrap(),
            catalog: Default::default(),
        };
        let source = Source {
            key: "local".into(),
            address: format!("{origin}/entry"),
            ..Default::default()
        };
        for _ in 0..2 {
            let list = load(&state, &source, Duration::from_secs(60))
                .await
                .unwrap();
            assert_eq!(list.channels.len(), 1);
            assert_eq!(list.channels[0].url, format!("{origin}/lineup/video.m3u8"));
            assert_eq!(list.channels[0].logo, format!("{origin}/lineup/icon.png"));
            assert_eq!(list.epg, format!("{origin}/lineup/epg.xml"));
        }
        assert_eq!(state.catalog.cache.lock().await.stats()["live"], 2);
        server.abort();
    }
}
