use super::{
    AppState, Error, Extension, Json, Reply, State, Value, http_url, json, owner, storage, validate,
};
use chrono::{DateTime, Utc};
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
const MEDIA_KEYS: [&str; 4] = ["api_site", "lives", "custom_category", "cache_time"];

#[derive(Deserialize)]
pub(super) struct Subscription {
    url: String,
    draft_media: Option<Value>,
}

pub(super) async fn fetch(
    State(state): State<AppState>,
    Extension(user): Extension<crate::account::User>,
    Json(input): Json<Subscription>,
) -> Reply {
    owner(&user, &state)?;
    let media = download(&state.http, &input.url).await?;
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
        return Ok(Json(json!({"success":true,"mergedMedia":draft})));
    }
    Ok(Json(
        json!({"success":true,"configContent":media.to_string()}),
    ))
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Value, Error> {
    if !http_url(url) {
        return Err(Error::bad("invalid subscription URL"));
    }
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| Error::bad("subscription request failed"))?;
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
    tokio::task::spawn_blocking(move || decode(&bytes))
        .await
        .map_err(Error::internal)?
}

fn decode(bytes: &[u8]) -> Result<Value, Error> {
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
    Ok(parsed)
}

fn due(config: &Value) -> Option<&str> {
    let sub = &config["ConfigSubscribtion"];
    if sub["AutoUpdate"] != true {
        return None;
    }
    let last = sub["LastCheck"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    if last.is_some_and(|t| Utc::now().signed_duration_since(t).num_hours() < 24) {
        return None;
    }
    sub["URL"].as_str().filter(|url| http_url(url))
}

fn merge(config: &mut Value, mut remote: Value) {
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
        for (id, mut entry) in std::mem::take(incoming) {
            if let Some(old) = sources.get_mut(&id).and_then(Value::as_object_mut) {
                let fields: &[&str] = if key == "api_site" {
                    &["name", "api", "detail"]
                } else {
                    &["name", "url", "ua", "epg"]
                };
                for &field in fields {
                    if let Some(value) = entry.get(field) {
                        old.insert(field.into(), value.clone());
                    } else {
                        old.shift_remove(field);
                    }
                }
                old.entry("from").or_insert_with(|| Value::from("custom"));
            } else {
                entry["from"] = Value::from("config");
                sources.insert(id, entry);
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
    let Some(url) = due(&snapshot) else {
        return Ok(());
    };
    let remote = download(&state.http, url).await?;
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
        merge(&mut current, remote);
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
        current["custom_category"][1]["disabled"] = true.into();
        merge(
            &mut current,
            json!({"custom_category":[{"type":"movie", "name":"Classics", "query":"classics"}]}),
        );
        assert_eq!(current["custom_category"].as_array().unwrap().len(), 2);
        assert_eq!(current["custom_category"][0]["name"], "Local");
        assert_eq!(current["custom_category"][1]["name"], "Classics");
        assert_eq!(current["custom_category"][1]["disabled"], true);
        assert_eq!(current["api_site"]["movies"]["type"], "shortdrama");
        assert_eq!(current["lives"]["news"]["channelNumber"], 17);
    }
    #[test]
    fn automatic_refresh_obeys_saved_time_and_opt_in() {
        let mut config =
            json!({"ConfigSubscribtion":{"URL":"https://example.org/feed","AutoUpdate":true}});
        assert!(due(&config).is_some());
        config["ConfigSubscribtion"]["LastCheck"] = Utc::now().to_rfc3339().into();
        assert!(due(&config).is_none());
        config["ConfigSubscribtion"]["LastCheck"] = "2020-01-01T01:00:00Z".into();
        assert!(due(&config).is_some());
        config["ConfigSubscribtion"]["AutoUpdate"] = false.into();
        assert!(due(&config).is_none());
    }
}
