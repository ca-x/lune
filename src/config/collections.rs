use super::{
    AppState, Error, Extension, Json, Reply, Router, State, User, Value, edit, json, owner, post,
};
use serde_json::Map;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/admin/source", post(source))
        .route("/api/admin/live", post(live))
        .route("/api/admin/category", post(category))
}

async fn source(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    owner(&user, &state)?;
    edit(&state, |v| {
        change_sources(v, &body, "api_site", "SourceConfig")
    })
    .await
}
async fn live(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    owner(&user, &state)?;
    edit(&state, |v| change_sources(v, &body, "lives", "LiveConfig")).await
}
fn required<'a>(body: &'a Value, name: &str) -> Result<&'a str, Error> {
    body[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::bad(format!("missing {name}")))
}
fn strings(value: &Value) -> Result<Vec<&str>, Error> {
    value
        .as_array()
        .ok_or_else(|| Error::bad("expected an array"))?
        .iter()
        .map(|v| v.as_str().ok_or_else(|| Error::bad("expected string keys")))
        .collect()
}
fn change_sources(
    config: &mut Value,
    body: &Value,
    group: &str,
    legacy: &str,
) -> Result<(), Error> {
    let action = required(body, "action")?;
    let mut sources: Map<String, Value> = if let Some(entries) = config[legacy].as_array() {
        entries
            .iter()
            .filter_map(|v| Some((v["key"].as_str()?.to_owned(), v.clone())))
            .collect()
    } else if group == "lives"
        && let Some(live) = config["live_sources"].as_object()
    {
        live.clone()
    } else {
        config[group].as_object().cloned().unwrap_or_default()
    };
    match action {
        "add" | "update" => {
            let key = required(body, "key")?;
            if (action == "add") == sources.contains_key(key) {
                return Err(Error::bad("source key already exists or is missing"));
            }
            let item = sources.entry(key).or_insert_with(|| json!({}));
            for field in [
                "name", "api", "detail", "url", "ua", "epg", "disabled", "is_adult", "weight",
                "type",
            ] {
                if let Some(v) = body.get(field) {
                    item[field] = v.clone();
                }
            }
            required(item, "name")?;
        }
        "sort" => {
            let mut sorted = Map::new();
            for key in strings(&body["order"])? {
                if let Some(v) = sources.shift_remove(key) {
                    sorted.insert(key.to_owned(), v);
                }
            }
            sorted.extend(sources);
            sources = sorted;
        }
        _ => {
            let keys = if action.starts_with("batch_") {
                strings(&body["keys"])?
            } else {
                vec![required(body, "key")?]
            };
            for key in keys {
                let source = sources
                    .get_mut(key)
                    .ok_or_else(|| Error::bad("source not found"))?;
                match action.trim_start_matches("batch_") {
                    "disable" => source["disabled"] = true.into(),
                    "enable" => source["disabled"] = false.into(),
                    "mark_adult" => source["is_adult"] = true.into(),
                    "unmark_adult" => source["is_adult"] = false.into(),
                    "update_adult" => {
                        source["is_adult"] = body["is_adult"]
                            .as_bool()
                            .ok_or_else(|| Error::bad("expected is_adult"))?
                            .into()
                    }
                    "mark_shortdrama" => source["type"] = "shortdrama".into(),
                    "mark_vod" => source["type"] = "vod".into(),
                    "delete" => {
                        sources.shift_remove(key);
                    }
                    _ => return Err(Error::bad("unknown source action")),
                }
            }
        }
    }
    let config = config
        .as_object_mut()
        .ok_or_else(|| Error::bad("expected site configuration"))?;
    config.shift_remove(legacy);
    if group == "lives" {
        config.shift_remove("live_sources");
    }
    config.insert(group.to_string(), Value::Object(sources));
    Ok(())
}
async fn category(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    owner(&user, &state)?;
    edit(&state, |cfg| {
        let mut list = super::category_rows(cfg).to_vec();
        let action = required(&body, "action")?;
        if action == "sort" {
            let order = body["order"]
                .as_array()
                .ok_or_else(|| Error::bad("expected order"))?;
            list.sort_by_key(|c| {
                order
                    .iter()
                    .position(|o| {
                        (o["query"] == c["query"] && o["type"] == c["type"])
                            || o.as_str() == c["query"].as_str()
                    })
                    .unwrap_or(usize::MAX)
            });
        } else {
            let query = required(&body, "query")?;
            let kind = required(&body, "type")?;
            let index = list
                .iter()
                .position(|v| v["type"] == kind && v["query"] == query);
            match (action, index) {
                ("add", None) => {
                    list.push(json!({"name":required(&body,"name")?,"query":query,"type":kind}))
                }
                ("update", Some(i)) => list[i]["name"] = required(&body, "name")?.into(),
                ("delete", Some(i)) => {
                    list.remove(i);
                }
                ("enable" | "disable", Some(i)) => {
                    list[i]["disabled"] = (action == "disable").into()
                }
                _ => return Err(Error::bad("unknown category or invalid action")),
            }
        }
        if let Some(map) = cfg.as_object_mut() {
            map.shift_remove("CustomCategories");
        }
        cfg["custom_category"] = Value::Array(list);
        Ok(())
    })
    .await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_legacy_sources_preserves_sort_order_and_credentials() {
        let mut cfg = json!({"SourceConfig":[{"key":"a","api":"https://a.test","name":"A"},{"key":"b","api":"https://b.test","name":"B"}],"SiteConfig":{"other":123}});
        change_sources(
            &mut cfg,
            &json!({"action":"sort","order":["b"]}),
            "api_site",
            "SourceConfig",
        )
        .unwrap();
        assert_eq!(
            cfg["api_site"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(cfg["SiteConfig"]["other"], 123);
    }
}
