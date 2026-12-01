//! Owner-only, unsaved connection checks for the legacy discovery configuration.
use super::{Result, client, http_url, read_json_response};
use crate::{AppState, Error, account::User, discovery::DoubanCatalog};
use axum::{Extension, Json, extract::State, http::StatusCode};
use reqwest::{RequestBuilder, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Draft {
    Youtube {
        key: String,
    },
    Tmdb {
        key: String,
    },
    Ai {
        url: String,
        key: String,
        model: String,
    },
    Pansou {
        url: String,
    },
    Douban {
        cookie: String,
    },
}

fn secret(raw: &str) -> Result<HeaderValue> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 16_384 {
        return Err(Error::bad("Enter a credential"));
    }
    let mut value = HeaderValue::from_str(raw).map_err(|_| Error::bad("Invalid credential"))?;
    value.set_sensitive(true);
    Ok(value)
}

async fn read(request: RequestBuilder) -> Result<Value> {
    let response = request
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| Error(StatusCode::BAD_GATEWAY, "Provider is unreachable".into()))?;
    if !response.status().is_success() {
        return Err(Error(
            StatusCode::BAD_GATEWAY,
            format!(
                "Provider check returned HTTP {}",
                response.status().as_u16()
            ),
        ));
    }
    read_json_response(response).await.map_err(|_| invalid())
}

fn invalid() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Unexpected provider response".into(),
    )
}

// Only an explicit authentication challenge on the identical anonymous operation
// distinguishes a protected resource from a compatible endpoint that ignores keys.
pub(super) async fn requires_credentials(request: RequestBuilder) -> bool {
    request
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .is_ok_and(|r| matches!(r.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN))
}

fn base(raw: &str, operation: &str) -> Result<Url> {
    let mut url = http_url(raw).ok_or_else(|| Error::bad("Enter an HTTP(S) API base address"))?;
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix(operation).unwrap_or(path).to_owned();
    url.set_path(&path);
    Ok(url)
}

fn model_url(mut base: Url, model: &str) -> Result<Url> {
    if model.trim().is_empty()
        || model.len() > 256
        || matches!(model, "." | "..")
        || model.chars().any(char::is_control)
    {
        return Err(Error::bad("Enter a model ID"));
    }
    base.path_segments_mut()
        .map_err(|_| Error::bad("Invalid model API address"))?
        .pop_if_empty()
        .extend(["models", model]);
    Ok(base)
}

const YOUTUBE: &str = "https://www.googleapis.com/youtube/v3/videos";
const TMDB: &str = "https://api.themoviedb.org/3/authentication";
const DOUBAN: &str = "https://movie.douban.com/j/search_subjects";

pub(super) async fn test_draft(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(draft): Json<Draft>,
) -> Result<Json<Value>> {
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    let config = state.config().await?;
    if matches!(draft, Draft::Douban { .. }) {
        state
            .plugins
            .service::<DoubanCatalog>()?
            .require(&state, &user.username, &config)
            .await?;
    }
    let result = check(&draft, &config, YOUTUBE, TMDB, DOUBAN).await?;
    Ok(Json(json!({"ok":true,"result":result})))
}

async fn check(
    draft: &Draft,
    config: &Value,
    youtube: &str,
    tmdb: &str,
    douban: &str,
) -> Result<&'static str> {
    let http = client()?;
    match draft {
        Draft::Youtube { key } => {
            let data = read(
                http.get(youtube)
                    .header("x-goog-api-key", secret(key)?)
                    .query(&[
                        ("part", "id"),
                        ("chart", "mostPopular"),
                        ("maxResults", "1"),
                        ("fields", "kind,items(id)"),
                    ]),
            )
            .await?;
            if data["kind"] != "youtube#videoListResponse" || !data["items"].is_array() {
                return Err(invalid());
            }
            Ok("verified")
        }
        Draft::Tmdb { key } => {
            secret(key)?;
            let data = read(http.get(tmdb).query(&[("api_key", key.trim())])).await?;
            if data["success"] != true || data["status_code"] != 1 {
                return Err(invalid());
            }
            Ok("verified")
        }
        Draft::Ai { url, key, model } => {
            let endpoint = base(url, "/chat/completions")?;
            let saved = &config["AIRecommendConfig"];
            if saved["apiKey"]
                .as_str()
                .is_some_and(|old| old.trim() == key.trim())
                && saved["apiUrl"]
                    .as_str()
                    .and_then(|s| base(s, "/chat/completions").ok())
                    .as_ref()
                    != Some(&endpoint)
            {
                return Err(Error::bad("Enter a new key for the changed model endpoint"));
            }
            let model = model.trim();
            let target = model_url(endpoint, model)?;
            let auth = secret(key)?;
            let data = read(
                http.get(target.clone())
                    .bearer_auth(auth.to_str().map_err(|_| Error::bad("Invalid API key"))?),
            )
            .await?;
            if data["id"] != model || data["object"] != "model" {
                return Err(invalid());
            }
            Ok(if requires_credentials(http.get(target)).await {
                "verified"
            } else {
                "modelReadable"
            })
        }
        Draft::Pansou { url } => {
            let mut url = base(url, "/api/search")?;
            url.path_segments_mut()
                .map_err(|_| Error::bad("Invalid search address"))?
                .pop_if_empty()
                .extend(["api", "search"]);
            let data = read(
                http.post(url)
                    .json(&json!({"kw":"LUNE","res":"merge","cloud_types":["quark"]})),
            )
            .await?;
            if data["code"].as_i64().is_some_and(|v| v != 0 && v != 200)
                || !(data["data"]["merged_by_type"].is_object()
                    || data["data"]["total"].as_u64() == Some(0))
            {
                return Err(invalid());
            }
            Ok("searchReadable")
        }
        Draft::Douban { cookie } => {
            let data = read(
                http.get(douban)
                    .header("cookie", secret(cookie)?)
                    .header("referer", "https://movie.douban.com/")
                    .query(&[
                        ("type", "movie"),
                        ("tag", "热门"),
                        ("page_limit", "1"),
                        ("page_start", "0"),
                    ]),
            )
            .await?;
            if !data["subjects"].is_array() {
                return Err(invalid());
            }
            Ok("catalogReadable")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        extract::Query,
        http::HeaderMap,
        routing::{get, post},
    };
    use std::collections::HashMap;

    #[tokio::test]
    async fn reads_provider_specific_results_and_distinguishes_public_access() {
        let peer = Router::new()
            .route(
                "/videos",
                get(
                    async |h: HeaderMap, Query(q): Query<HashMap<String, String>>| {
                        assert_eq!(h["x-goog-api-key"], "local-key");
                        assert_eq!(q["maxResults"], "1");
                        Json(json!({"kind":"youtube#videoListResponse","items":[]}))
                    },
                ),
            )
            .route(
                "/authentication",
                get(async |Query(q): Query<HashMap<String, String>>| {
                    let ok = q["api_key"] == "local-key";
                    Json(json!({"success":ok,"status_code":if ok { 1 } else { 7 }}))
                }),
            )
            .route(
                "/subjects",
                get(async |h: HeaderMap| {
                    assert_eq!(h["cookie"], "demo=fixture");
                    Json(json!({"subjects":[]}))
                }),
            )
            .route(
                "/v1/models/{model}",
                get(
                    async |axum::extract::Path(model): axum::extract::Path<String>,
                           Query(q): Query<HashMap<String, String>>,
                           h: HeaderMap| {
                        assert_eq!(q["version"], "1");
                        if model != "public"
                            && h.get("authorization")
                                .is_none_or(|k| k != "Bearer local-key")
                        {
                            return Err(StatusCode::UNAUTHORIZED);
                        }
                        Ok(Json(json!({"id":model,"object":"model"})))
                    },
                ),
            )
            .route(
                "/pan/api/search",
                post(async |Json(query): Json<Value>| {
                    assert_eq!(query["res"], "merge");
                    Json(json!({"data":{"total":0}}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, peer).await.unwrap() });
        let ai = |model: &str, key: &str| Draft::Ai {
            url: format!("{origin}/v1/chat/completions?version=1"),
            key: key.into(),
            model: model.into(),
        };
        let (yt, tm, db) = (
            format!("{origin}/videos"),
            format!("{origin}/authentication"),
            format!("{origin}/subjects"),
        );
        let empty = Value::Null;
        for (draft, expected) in [
            (
                Draft::Youtube {
                    key: "local-key".into(),
                },
                "verified",
            ),
            (
                Draft::Tmdb {
                    key: "local-key".into(),
                },
                "verified",
            ),
            (ai("protected", "local-key"), "verified"),
            (ai("public", "unverified"), "modelReadable"),
            (
                Draft::Pansou {
                    url: format!("{origin}/pan/api/search"),
                },
                "searchReadable",
            ),
            (
                Draft::Douban {
                    cookie: "demo=fixture".into(),
                },
                "catalogReadable",
            ),
        ] {
            assert_eq!(
                check(&draft, &empty, &yt, &tm, &db).await.unwrap(),
                expected
            );
        }
        let rejected = check(&ai("protected", "unknown"), &empty, &yt, &tm, &db)
            .await
            .unwrap_err();
        assert_eq!(rejected.1, "Provider check returned HTTP 401");
        assert!(
            check(
                &Draft::Tmdb {
                    key: "unknown".into()
                },
                &empty,
                &yt,
                &tm,
                &db
            )
            .await
            .is_err()
        );
        let saved =
            json!({"AIRecommendConfig":{"apiUrl":format!("{origin}/other"),"apiKey":"local-key"}});
        assert_eq!(
            check(&ai("protected", "local-key"), &saved, &yt, &tm, &db)
                .await
                .unwrap_err()
                .0,
            StatusCode::BAD_REQUEST
        );
        task.abort();
    }
}
