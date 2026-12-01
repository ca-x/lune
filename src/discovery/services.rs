use super::{
    AppState, Error, Item, Listing, Listings, Provider, Result, input, invalid_response,
    json_with_timeout, link, settings::string, text, upstream_error, web_url,
};
use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

fn endpoint(base: &str, suffix: &str) -> Result<Url> {
    let mut url = web_url(base).ok_or_else(Error::forbidden)?;
    let path = url.path().trim_end_matches('/');
    if !path.ends_with(suffix) {
        url.set_path(&format!("{path}{suffix}"));
    }
    url.set_fragment(None);
    Ok(url)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NetSearch {
    q: String,
}
pub(super) async fn netdisk(
    State(state): State<AppState>,
    Query(params): Query<NetSearch>,
) -> Listings {
    let cfg = Provider::Netdisk.config(&state).await?;
    let net = &cfg["NetDiskConfig"];
    let q = input(&params.q, 160)?;
    let defaults = ["baidu", "aliyun", "quark", "tianyi", "uc"];
    let clouds: Vec<&str> = match net.get("enabledCloudTypes") {
        None => defaults.to_vec(),
        Some(v) => v
            .as_array()
            .ok_or_else(Error::forbidden)?
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .collect(),
    };
    if clouds.is_empty() {
        return Ok(Json(Listing::default()));
    }
    let request = state
        .http
        .post(endpoint(string(net, "pansouUrl"), "/api/search")?)
        .json(&json!({"kw":q,"res":"merge","cloud_types":clouds}));
    let timeout = Duration::from_secs(net["timeout"].as_u64().unwrap_or(30).clamp(1, 90));
    let data = json_with_timeout(request, timeout).await?;
    Ok(Json(pansou_page(&data, &clouds)?))
}
pub(super) fn pansou_page(data: &Value, clouds: &[&str]) -> Result<Listing> {
    if data["code"].as_i64().is_some_and(|n| n != 0 && n != 200) {
        return Err(upstream_error("PanSou rejected the request"));
    }
    let groups = data
        .pointer("/data/merged_by_type")
        .and_then(Value::as_object);
    if groups.is_none() && data.pointer("/data/total").and_then(Value::as_u64) == Some(0) {
        return Ok(Listing::default());
    }
    let mut items = Vec::new();
    for (cloud, links) in groups.ok_or_else(invalid_response)? {
        if !clouds.contains(&cloud.as_str()) {
            continue;
        }
        for v in links.as_array().ok_or_else(invalid_response)? {
            let url = link(&v["url"]);
            if url.is_empty() {
                continue;
            }
            let note = text(&v["note"]);
            items.push(Item {
                title: if note.is_empty() { url.clone() } else { note },
                id: url.clone(),
                url,
                subtitle: cloud.clone(),
                access_code: text(&v["password"]),
                date: text(&v["datetime"]),
                ..Item::default()
            });
        }
    }
    Ok(Listing { items, next: None })
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum Language {
    #[default]
    Zh,
    En,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Prompt {
    prompt: String,
    #[serde(default)]
    lang: Language,
}
#[derive(Serialize)]
pub(super) struct Recommendation {
    text: String,
}
pub(super) async fn recommend(
    State(state): State<AppState>,
    Json(params): Json<Prompt>,
) -> Result<Json<Recommendation>> {
    let cfg = Provider::Ai.config(&state).await?;
    let ai = &cfg["AIRecommendConfig"];
    let prompt = input(&params.prompt, 2000)?;
    let system = match params.lang {
        Language::Zh => {
            "你是月白的观影推荐助手。用中文推荐符合观众要求的真实电影或电视剧，给出片名、年份及简短理由。"
        }
        Language::En => {
            "You recommend films and TV shows for Lune viewers. Write in English. Give real titles, release years and brief reasons tailored to the viewer's request."
        }
    };
    let model = string(ai, "model");
    let mut body = json!({"model":model,"messages":[{"role":"system","content":system},{"role":"user","content":prompt}],"stream":false});
    let max = ai["maxTokens"].as_u64().unwrap_or(1200).clamp(1, 8192);
    if model.starts_with("gpt-5")
        || ["o1", "o3", "o4"]
            .iter()
            .any(|prefix| model.starts_with(prefix))
    {
        body["max_completion_tokens"] = max.into();
    } else {
        body["max_tokens"] = max.into();
        if let Some(t) = ai["temperature"].as_f64() {
            body["temperature"] = t.clamp(0., 2.).into();
        }
    }
    let request = crate::integrations::client()?
        .post(endpoint(string(ai, "apiUrl"), "/chat/completions")?)
        .bearer_auth(string(ai, "apiKey"))
        .json(&body);
    let data = json_with_timeout(request, Duration::from_secs(90)).await?;
    let content = data
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_response)?;
    Ok(Json(Recommendation {
        text: content.to_owned(),
    }))
}
