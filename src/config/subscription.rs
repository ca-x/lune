use super::{
    AppState, Error, Extension, Json, Reply, State, Value, http_url, json, owner, storage, validate,
};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use sea_orm::TransactionTrait;
use serde::Deserialize;
use serde_json::Map;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

const MAX_JSON: usize = 2 * 1024 * 1024;
// Base58 conversion is quadratic. Large subscriptions can be served as plain JSON.
const MAX_BASE58: usize = 64 * 1024;
const MEDIA_KEYS: [&str; 5] = [
    "api_site",
    "pan_sites",
    "lives",
    "custom_category",
    "cache_time",
];

#[derive(Deserialize)]
pub(super) struct Subscription {
    url: Option<String>,
    urls: Option<Vec<String>>,
    draft_media: Option<Value>,
}

pub(super) async fn fetch(
    State(state): State<AppState>,
    Extension(user): Extension<crate::account::User>,
    Json(input): Json<Subscription>,
) -> Reply {
    owner(&user, &state)?;
    let Feed { media, skipped } = if let Some(urls) = input.urls {
        let urls = normalize_urls(urls.iter().map(String::as_str))?;
        if urls.is_empty() {
            return Err(Error::bad("at least one subscription URL is required"));
        }
        download_all(&state.http, &urls).await?
    } else {
        download(&state.http, input.url.as_deref().unwrap_or_default()).await?
    };
    if let Some(mut draft) = input.draft_media {
        let fields = draft
            .as_object_mut()
            .ok_or_else(|| Error::bad("expected a media configuration"))?;
        fields.retain(|key, _| {
            MEDIA_KEYS.contains(&key.as_str())
                || matches!(
                    key.as_str(),
                    "SourceConfig" | "LiveConfig" | "live_sources" | "CustomCategories"
                )
        });
        merge(&mut draft, media);
        validate(&draft)?;
        return Ok(Json(
            json!({"success":true,"skippedSources":skipped,"mergedMedia":draft}),
        ));
    }
    Ok(Json(
        json!({"success":true,"skippedSources":skipped,"configContent":media.to_string()}),
    ))
}

fn url_identity(value: &str) -> Option<String> {
    let mut url = url::Url::parse(value.trim()).ok()?;
    url.set_fragment(None);
    Some(url.into())
}

fn normalize_urls<'a>(urls: impl IntoIterator<Item = &'a str>) -> Result<Vec<String>, Error> {
    let mut unique = HashSet::new();
    let mut result = Vec::new();
    for url in urls {
        if !http_url(url.trim()) {
            return Err(Error::bad("invalid subscription URL"));
        }
        if let Some(key) = url_identity(url)
            && unique.insert(key.clone())
        {
            result.push(key);
        }
    }
    Ok(result)
}

pub(super) fn configured_urls(sub: &Value) -> Result<Vec<String>, Error> {
    if let Some(urls) = sub.get("URLs") {
        let urls = urls
            .as_array()
            .ok_or_else(|| Error::bad("invalid subscription URL"))?;
        return normalize_urls(urls.iter().map(|value| value.as_str().unwrap_or_default()));
    }
    normalize_urls(sub["URL"].as_str().filter(|url| http_url(url.trim())))
}

async fn download_all(client: &reqwest::Client, urls: &[String]) -> Result<Feed, Error> {
    let feeds = stream::iter(
        urls.iter()
            .cloned()
            .enumerate()
            .map(|(index, url)| async move {
                download(client, &url)
                    .await
                    .map_err(|err| Error::bad(format!("subscription {}: {}", index + 1, err.1)))
            }),
    )
    .buffered(4);
    futures_util::pin_mut!(feeds);
    let mut combined = CombinedFeeds::new();
    let mut skipped = 0;
    while let Some(feed) = feeds.try_next().await? {
        skipped += feed.skipped;
        combined.push(feed.media);
    }
    Ok(Feed {
        media: combined.media,
        skipped,
    })
}

struct CombinedFeeds {
    media: Value,
    categories: HashSet<(String, String)>,
}

impl CombinedFeeds {
    fn new() -> Self {
        Self {
            // An absent group in the complete feed set removes former subscription rows.
            media: json!({"api_site":{},"pan_sites":{},"lives":{},"custom_category":[]}),
            categories: HashSet::new(),
        }
    }

    fn push(&mut self, mut feed: Value) {
        for key in ["api_site", "lives", "pan_sites"] {
            if let (Some(sources), Some(incoming)) =
                (self.media[key].as_object_mut(), feed[key].as_object_mut())
            {
                for (id, source) in std::mem::take(incoming) {
                    sources.entry(id).or_insert(source);
                }
            }
        }
        if let (Some(rows), Some(incoming)) = (
            self.media["custom_category"].as_array_mut(),
            feed["custom_category"].as_array_mut(),
        ) {
            for row in std::mem::take(incoming) {
                let key = (row["type"].to_string(), row["query"].to_string());
                if self.categories.insert(key) {
                    rows.push(row);
                }
            }
        }
        if self.media.get("cache_time").is_none()
            && let Some(ttl) = feed.get_mut("cache_time")
        {
            self.media["cache_time"] = ttl.take();
        }
    }
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Feed, Error> {
    if !http_url(url) {
        return Err(Error::bad("invalid subscription URL"));
    }
    let response = client
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| Error::bad("subscription request failed"))?;
    let bytes = read_payload(response).await?;
    tokio::task::spawn_blocking(move || decode_feed(&bytes))
        .await
        .map_err(Error::internal)?
}

pub(crate) async fn read_payload(mut response: reqwest::Response) -> Result<Vec<u8>, Error> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_JSON as u64)
    {
        return Err(Error::bad("subscription is too large"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Error::bad("subscription download interrupted"))?
    {
        if bytes.len() + chunk.len() > MAX_JSON {
            return Err(Error::bad("subscription is too large"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

struct Feed {
    media: Value,
    skipped: usize,
}

fn cupo_source(row: &Value, field: &str, directory: bool) -> Option<(String, Value)> {
    use sha2::{Digest, Sha256};

    let raw = row
        .get(field)
        .or_else(|| (field == "api").then(|| &row["apiUrl"]))?
        .as_str()?
        .trim();
    if !http_url(raw) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    let path = url.path().to_ascii_lowercase();
    if [".jar", ".js", ".xml", ".html"]
        .iter()
        .any(|suffix| path.ends_with(suffix))
    {
        return None;
    }
    if field == "api" && !directory {
        let supported = match &row["type"] {
            Value::Number(n) => matches!(n.as_u64(), Some(1 | 4)),
            Value::String(s) => matches!(s.trim(), "1" | "4" | "cmsJson"),
            Value::Null => path.contains("/provide/vod"),
            _ => false,
        };
        if !supported {
            return None;
        }
    }
    let key = row["key"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('+') && s.chars().count() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let hash = Sha256::digest(url.as_str());
            format!("cupo_{field}_{hash:.24x}")
        });
    let name = row["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&key);
    let mut entry = json!({"name":name, (field):raw});
    if row["disabled"] == true
        || row["disabled"] == 1
        || row["enabled"] == false
        || row["enabled"] == 0
    {
        entry["disabled"] = true.into();
    }
    if row["is_adult"] == true || row["is_adult"] == 1 {
        entry["is_adult"] = true.into();
    }
    if field == "url" {
        for key in ["ua", "epg"] {
            if let Some(value) = row[key].as_str() {
                entry[key] = value.into();
            }
        }
    }
    Some((key, entry))
}

fn normalize_cupo(obj: &mut Map<String, Value>) -> Result<usize, Error> {
    let mut skipped = 0;
    let mut converted = false;
    for (input, output, field) in [("sites", "api_site", "api"), ("lives", "lives", "url")] {
        let Some(rows) = obj.get_mut(input).and_then(Value::as_array_mut) else {
            continue;
        };
        converted = true;
        let rows = std::mem::take(rows);
        obj.shift_remove(input);
        obj.entry(output).or_insert_with(|| json!({}));
        for row in rows {
            let directory = field == "api"
                && (row["type"] == 2
                    || matches!(row["type"].as_str(), Some("2" | "pan_html" | "panHtml")));
            let sources = obj
                .entry(if directory { "pan_sites" } else { output })
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| Error::bad("invalid subscription sources"))?;
            if let Some((key, entry)) = cupo_source(&row, field, directory)
                && !sources.contains_key(&key)
            {
                sources.insert(key, entry);
            } else {
                skipped += 1;
            }
        }
    }
    if converted
        && !["api_site", "lives", "pan_sites"].iter().any(|key| {
            obj.get(*key)
                .and_then(Value::as_object)
                .is_some_and(|map| !map.is_empty())
        })
    {
        return Err(Error::bad(
            "subscription has no supported CMS sites, cloud directories or live playlists",
        ));
    }
    Ok(skipped)
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Value, Error> {
    Ok(decode_feed(bytes)?.media)
}

fn decode_feed(bytes: &[u8]) -> Result<Feed, Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::bad("invalid subscription encoding"))?
        .trim()
        .trim_start_matches('\u{feff}')
        .trim();
    let decoded;
    let payload = if text.starts_with('{') {
        text.as_bytes()
    } else {
        if text.len() > MAX_BASE58 {
            return Err(Error::bad(
                "Base58 subscription is too large; serve it as JSON",
            ));
        }
        decoded = bs58::decode(text)
            .into_vec()
            .map_err(|_| Error::bad("invalid Base58 subscription"))?;
        &decoded
    };
    let mut parsed: Value =
        serde_json::from_slice(payload).map_err(|_| Error::bad("invalid subscription JSON"))?;
    let obj = parsed
        .as_object_mut()
        .ok_or_else(|| Error::bad("expected a subscription object"))?;
    if let Some(lives) = obj.shift_remove("live_sources") {
        obj.entry("lives").or_insert(lives);
    }
    if let Some(categories) = obj.shift_remove("CustomCategories") {
        obj.insert("custom_category".into(), categories);
    }
    let skipped = normalize_cupo(obj)?;
    obj.retain(|key, _| MEDIA_KEYS.contains(&key.as_str()));
    if obj.is_empty() {
        return Err(Error::bad("subscription has no media configuration"));
    }
    if let Some(categories) = obj.get_mut("custom_category") {
        let rows = categories
            .as_array_mut()
            .ok_or_else(|| Error::bad("custom_category must be an array"))?;
        if rows.len() > 1024
            || rows.iter().any(|row| {
                ["type", "query"]
                    .iter()
                    .any(|k| !row[k].as_str().is_some_and(|s| !s.trim().is_empty()))
            })
        {
            return Err(Error::bad("invalid subscription categories"));
        }
        for row in rows {
            if !row["name"].as_str().is_some_and(|s| !s.trim().is_empty()) {
                row["name"] = row["query"].clone();
            }
        }
    }
    validate(&parsed)?;
    Ok(Feed {
        media: parsed,
        skipped,
    })
}

fn due(config: &Value) -> Result<Vec<String>, Error> {
    let sub = &config["ConfigSubscribtion"];
    if sub["AutoUpdate"] != true {
        return Ok(vec![]);
    }
    let last = sub["LastCheck"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    if last.is_some_and(|t| Utc::now().signed_duration_since(t).num_hours() < 24) {
        return Ok(vec![]);
    }
    configured_urls(sub)
}

fn merge(config: &mut Value, mut remote: Value) {
    if let Some(directories) = remote.get_mut("pan_sites") {
        config["pan_sites"] = directories.take();
    }
    for (key, legacy) in [("api_site", "SourceConfig"), ("lives", "LiveConfig")] {
        let Some(incoming) = remote[key].as_object_mut() else {
            continue;
        };
        // Match the catalog's precedence when reading old backups.
        let mut sources: Map<String, Value> = if let Some(rows) = config[legacy].as_array() {
            rows.iter()
                .filter_map(|v| Some((v["key"].as_str()?.to_owned(), v.clone())))
                .collect()
        } else if key == "lives"
            && let Some(old) = config["live_sources"].as_object()
        {
            old.clone()
        } else {
            config[key].as_object().cloned().unwrap_or_default()
        };
        sources.retain(|id, old| old["from"] != "config" || incoming.contains_key(id));
        let priority: Vec<_> = incoming.keys().cloned().collect();
        for (id, mut entry) in std::mem::take(incoming) {
            if let Some(old) = sources.get_mut(&id).and_then(Value::as_object_mut) {
                let fields: &[&str] = if key == "api_site" {
                    &["name", "api", "detail"]
                } else {
                    &["name", "url", "ua", "epg"]
                };
                for &field in fields {
                    if key == "lives"
                        && field == "name"
                        && old.get("custom_name") == Some(&Value::Bool(true))
                    {
                        continue;
                    }
                    if let Some(value) = entry.get(field) {
                        old.insert(field.into(), value.clone());
                    } else {
                        old.shift_remove(field);
                    }
                }
                old.entry("from").or_insert_with(|| Value::from("custom"));
            } else {
                if key == "lives"
                    && let Some(record) = entry.as_object_mut()
                {
                    record.shift_remove("custom_name");
                }
                entry["from"] = Value::from("config");
                sources.insert(id, entry);
            }
        }
        let endpoint = if key == "api_site" { "api" } else { "url" };
        let mut seen: HashSet<_> = sources
            .values()
            .filter(|entry| entry["from"] != "config")
            .filter_map(|entry| url_identity(entry[endpoint].as_str()?))
            .collect();
        for id in priority {
            if let Some(entry) = sources.get(&id)
                && entry["from"] == "config"
                && let Some(url) = entry[endpoint].as_str().and_then(url_identity)
                && !seen.insert(url)
            {
                sources.shift_remove(&id);
            }
        }
        if let Some(map) = config.as_object_mut() {
            map.shift_remove(legacy);
            if key == "lives" {
                map.shift_remove("live_sources");
            }
        }
        config[key] = Value::Object(sources);
    }
    if let Some(incoming) = remote["custom_category"].as_array() {
        let mut items = super::category_rows(config).to_vec();
        if let Some(map) = config.as_object_mut() {
            map.shift_remove("CustomCategories");
        }
        fn identity(row: &Value) -> Option<(&str, &str)> {
            Some((row["type"].as_str()?, row["query"].as_str()?))
        }
        let keys: HashSet<_> = incoming.iter().filter_map(identity).collect();
        items.retain(|row| {
            row["from"] != "config" || identity(row).is_some_and(|k| keys.contains(&k))
        });
        let mut positions: HashMap<_, _> = items
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let (kind, query) = identity(row)?;
                Some(((kind.to_owned(), query.to_owned()), i))
            })
            .collect();
        for row in incoming {
            if let Some((kind, query)) = identity(row) {
                let i = *positions
                    .entry((kind.to_owned(), query.to_owned()))
                    .or_insert(items.len());
                if let Some(existing) = items.get_mut(i) {
                    existing["name"] = row["name"].clone();
                } else {
                    let mut item = row.clone();
                    item["from"] = Value::from("config");
                    items.push(item);
                }
            }
        }
        config["custom_category"] = items.into();
    }
    if let Some(ttl) = remote.get("cache_time") {
        config["cache_time"] = ttl.clone();
    }
}

async fn refresh(state: &AppState) -> Result<(), Error> {
    let _writer = crate::account::background_write().await;
    let snapshot = state.config().await?;
    let urls = due(&snapshot)?;
    if urls.is_empty() {
        return Ok(());
    }
    let remote = if snapshot["ConfigSubscribtion"].get("URLs").is_some() {
        download_all(&state.http, &urls).await?
    } else {
        download(&state.http, &urls[0]).await?
    };
    let tx = state.db.begin().await?;
    let mut current = storage::locked_config(&tx).await?;
    if current["ConfigSubscribtion"] == snapshot["ConfigSubscribtion"]
        && MEDIA_KEYS
            .iter()
            .chain(
                [
                    "SourceConfig",
                    "LiveConfig",
                    "live_sources",
                    "CustomCategories",
                ]
                .iter(),
            )
            .all(|key| current[*key] == snapshot[*key])
    {
        merge(&mut current, remote.media);
        current["ConfigSubscribtion"]["LastCheck"] = Utc::now().to_rfc3339().into();
        validate(&current)?;
        storage::save_config(&tx, &current).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn refresh_subscriptions(state: AppState) {
    loop {
        if let Err(err) = refresh(&state).await {
            tracing::warn!(reason = %err.1, "subscription refresh failed");
        }
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cupo_import_filters_unsupported_sources_and_preserves_local_settings() {
        let mut data = json!({
            "sites":[
                {"key":"a","name":"A","type":1,"api":"https://a.test/vod","enabled":false,"is_adult":true,"from":"custom"},
                {"key":"a","type":"4","api":"https://duplicate.test/"},
                {"type":"pan_html","api":"https://pan.test"},
                {"type":0,"api":"https://xml.test/provide/vod"},
                {"type":3,"api":"csp_demo"},
                {"type":1,"api":"file:///tmp/test"},
                {"type":"cmsJson","apiUrl":"https://b.test/feed"}
            ],
            "lives":[{"name":"TV","url":"https://tv.test/live.m3u","ua":"test"}],
            "SiteConfig":{"AllowRegister":true}
        });
        let Feed { media, skipped } = decode_feed(data.to_string().as_bytes()).unwrap();
        assert_eq!(skipped, 4);
        assert_eq!(media["pan_sites"].as_object().unwrap().len(), 1);
        assert_eq!(media["api_site"].as_object().unwrap().len(), 2);
        assert_eq!(
            media["api_site"]["a"],
            json!({"api":"https://a.test/vod","name":"A","is_adult":true,"disabled":true})
        );
        assert!(media.get("SiteConfig").is_none());
        let key = media["lives"]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone();
        assert_eq!(media["lives"][&key]["ua"], "test");
        let mut local = json!({});
        merge(&mut local, media);
        local["lives"][&key]["disabled"] = true.into();
        data["lives"][0]["name"] = "TV2".into();
        data["sites"].as_array_mut().unwrap().swap(0, 6);
        merge(&mut local, decode(data.to_string().as_bytes()).unwrap());
        assert_eq!(local["lives"][&key]["name"], "TV2");
        assert_eq!(local["lives"][&key]["disabled"], true);
        assert_eq!(local["api_site"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn cupo_rejects_empty_refresh_and_accepts_mixed_native_feeds() {
        for sites in [json!([]), json!([{"type":3,"api":"https://pan.test"}])] {
            assert!(decode(json!({"sites":sites,"lives":[]}).to_string().as_bytes()).is_err());
        }
        let data = json!({"api_site":{"native":{"api":"https://native.test"}},
            "sites":[{"key":"b","api":"https://b.test/provide/vod"}],
            "lives":{"tv":{"url":"https://tv.test/live.txt"}}});
        let media = decode(data.to_string().as_bytes()).unwrap();
        assert_eq!(media["api_site"].as_object().unwrap().len(), 2);
        assert_eq!(media["lives"], data["lives"]);
    }

    #[test]
    fn remote_configuration_updates_only_media_and_preserves_local_controls() {
        let external = json!({"api_site":{"a":{"name":"updated","api":"https://a.test","disabled":false}},"SiteConfig":{"SiteName":"new"},"UserConfig":{"AllowRegister":true},"ConfigSubscribtion":{"URL":"https://new.test"}});
        let encoded = bs58::encode(external.to_string()).into_string();
        let media = decode(encoded.as_bytes()).unwrap();
        assert!(media.get("SiteConfig").is_none());
        let mut current = json!({"SiteConfig":{"SiteName":"home"},"SourceConfig":[{"key":"a","disabled":true,"api":"https://old.test"},{"key":"b","api":"https://b.test"}]});
        merge(&mut current, media);
        assert_eq!(current["SiteConfig"]["SiteName"], "home");
        assert_eq!(current["api_site"]["a"]["disabled"], true);
        assert_eq!(current["api_site"]["a"]["name"], "updated");
        assert_eq!(current["api_site"]["b"]["api"], "https://b.test");
        assert!(current.get("SourceConfig").is_none());
        merge(
            &mut current,
            json!({"api_site":{"c":{"api":"https://new.test"}}}),
        );
        merge(&mut current, json!({"api_site":{}}));
        assert!(current["api_site"].get("c").is_none());
        assert!(current["api_site"].get("a").is_some());
        assert!(decode(&vec![b'1'; MAX_BASE58 + 1]).is_err());
    }
    #[test]
    fn refreshes_reconcile_remote_categories_and_preserve_local_source_controls() {
        let mut current = json!({"api_site":{"movies":{"api":"https://old.test", "type":"shortdrama"}},"lives":{"news":{"url":"https://old.test", "channelNumber":17}},"custom_category":[{"type":"tv", "name":"Local", "query":"home"}]});
        let media = decode(br#"{"api_site":{"movies":{"api":"https://new.test"}},"lives":{"news":{"url":"https://new.test"}},"custom_category":[{"type":"movie","query":"classics"},{"type":"tv","query":"retiring"}]}"#).unwrap();
        merge(&mut current, media);
        assert_eq!(current["custom_category"][1]["name"], "classics");
        assert_eq!(current["custom_category"][1]["from"], "config");
        current["lives"]["news"]["name"] = "Living room".into();
        current["lives"]["news"]["custom_name"] = true.into();
        current["custom_category"][1]["disabled"] = true.into();
        merge(
            &mut current,
            json!({"custom_category":[{"type":"movie", "name":"Classics", "query":"classics"}],"lives":{
                "news":{"url":"https://news.test","name":"Feed news"},
                "music":{"url":"https://music.test","name":"Feed music","custom_name":true}
            }}),
        );
        assert_eq!(current["custom_category"].as_array().unwrap().len(), 2);
        assert_eq!(current["custom_category"][0]["name"], "Local");
        assert_eq!(current["custom_category"][1]["name"], "Classics");
        assert_eq!(current["custom_category"][1]["disabled"], true);
        assert_eq!(current["api_site"]["movies"]["type"], "shortdrama");
        assert_eq!(current["lives"]["news"]["channelNumber"], 17);
        assert_eq!(current["lives"]["news"]["url"], "https://news.test");
        assert_eq!(current["lives"]["news"]["name"], "Living room");
        assert!(current["lives"]["music"].get("custom_name").is_none());
    }
    #[test]
    fn automatic_refresh_obeys_saved_time_and_opt_in() {
        let mut config =
            json!({"ConfigSubscribtion":{"URL":"https://example.org/feed","AutoUpdate":true}});
        assert_eq!(due(&config).unwrap().len(), 1);
        config["ConfigSubscribtion"]["LastCheck"] = Utc::now().to_rfc3339().into();
        assert!(due(&config).unwrap().is_empty());
        config["ConfigSubscribtion"]["LastCheck"] = "2020-01-01T01:00:00Z".into();
        assert_eq!(due(&config).unwrap().len(), 1);
        config["ConfigSubscribtion"]["AutoUpdate"] = false.into();
        assert!(due(&config).unwrap().is_empty());
    }

    #[test]
    fn accepts_more_than_sixteen_subscription_urls_and_deduplicates_them() {
        let mut addresses: Vec<_> = (0..32)
            .map(|i| format!("https://feeds.example/{i}"))
            .collect();
        addresses.push("https://FEEDS.example:443/0#hash".into());
        let urls = configured_urls(&json!({ "URLs": addresses })).unwrap();
        assert_eq!(urls.len(), 32);
        assert!(urls[0].ends_with("/0") && urls[31].ends_with("/31"));
    }

    #[test]
    fn multiple_feeds_reconcile_once_and_prefer_the_first_matching_source() {
        let urls = configured_urls(&json!({"URLs":[
            "https://EXAMPLE.test/a#fragment", "https://example.test:443/a",
            "https://example.test/b"
        ], "URL":"https://unused.test"}))
        .unwrap();
        assert_eq!(urls, ["https://example.test/a", "https://example.test/b"]);
        let feeds = vec![
            json!({"api_site": {
                "first":{"api":"https://same.test/catalog","name":"First"},
                "manual_copy":{"api":"https://manual.test/catalog"}
            },"custom_category":[{"type":"tv","query":"drama","name":"First"}]}),
            json!({"api_site": {
                "first":{"api":"https://example.test/conflict"},
                "duplicate":{"api":"https://SAME.test:443/catalog#item"},
                "other":{"api":"https://other.test/catalog"}
            },"custom_category":[{"type":"tv","query":"drama","name":"Second"}]}),
        ];
        let mut current = json!({"api_site": {
            "duplicate":{"api":"https://same.test/catalog","from":"config"},
            "first":{"api":"https://same.test/catalog","from":"config","disabled":true},
            "manual":{"api":"https://manual.test/catalog","name":"Manual"},
            "retired":{"api":"https://retired.test/catalog","from":"config"}
        },"lives":{"old":{"url":"https://old.test","from":"config"},"local":{"url":"https://local.test"}}});
        let mut combined = CombinedFeeds::new();
        for feed in feeds {
            combined.push(feed);
        }
        let remote = combined.media;
        merge(&mut current, remote.clone());
        assert_eq!(current["api_site"].as_object().unwrap().len(), 3);
        assert_eq!(current["api_site"]["first"]["name"], "First");
        assert_eq!(current["api_site"]["first"]["disabled"], true);
        assert_eq!(current["api_site"]["manual"]["name"], "Manual");
        assert_eq!(current["lives"].as_object().unwrap().len(), 1);
        assert_eq!(current["custom_category"].as_array().unwrap().len(), 1);
        assert_eq!(current["custom_category"][0]["name"], "First");
        let previous = current.clone();
        merge(&mut current, remote);
        assert_eq!(current, previous);
    }
}
