use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    Value, cms, field, json,
};
use axum::response::{
    IntoResponse, Response, Sse,
    sse::{Event, KeepAlive},
};
use futures_util::{StreamExt, stream};
use std::{
    collections::HashSet,
    convert::Infallible,
    time::{SystemTime, UNIX_EPOCH},
};

fn is_filtered(item: &Value) -> bool {
    const WORDS: &[&str] = &[
        "伦理",
        "倫理",
        "福利",
        "里番动漫",
        "门事件",
        "萝莉少女",
        "制服诱惑",
        "国产传媒",
        "cosplay",
        "黑丝诱惑",
        "无码",
        "有码",
        "SWAG",
        "网红主播",
        "色情片",
        "同性片",
        "写真热舞",
        "理论片",
        "港台三级",
        "电影解说",
    ];
    item["type_name"]
        .as_str()
        .is_some_and(|name| WORDS.iter().any(|word| name.contains(word)))
}
async fn from_site(
    state: &AppState,
    site: &Source,
    terms: &[String],
    ttl: Duration,
    max_pages: usize,
    include_filtered: bool,
) -> Result<Vec<Value>> {
    let first = stream::iter(
        terms
            .iter()
            .map(|term| cms::page(state, site, ttl, term, 1))
            .collect::<Vec<_>>(),
    )
    .buffered(2)
    .collect::<Vec<_>>()
    .await;
    let mut rows = Vec::new();
    let mut pages = 1;
    let mut failed = true;
    let mut error = super::UPSTREAM;
    for (index, result) in first.into_iter().enumerate() {
        match result {
            Ok((items, count)) => {
                if index == 0 {
                    pages = count.min(max_pages);
                }
                failed = false;
                rows.extend(items);
            }
            Err(e) => error = e,
        }
    }
    if failed {
        return Err(error);
    }
    if !rows.is_empty() && pages > 1 {
        let mut fetches = stream::iter(2..=pages)
            .map(|page| cms::page(state, site, ttl, &terms[0], page))
            .buffered(3);
        // Keep successful pages even if another page stops responding.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while let Ok(Some(page)) = tokio::time::timeout_at(deadline, fetches.next()).await {
            if let Ok((items, _)) = page {
                rows.extend(items);
            }
        }
    }
    let mut seen = HashSet::new();
    rows.retain(|row| {
        (include_filtered || !is_filtered(row))
            && seen.insert(row["id"].as_str().unwrap_or_default().to_owned())
    });
    Ok(rows)
}
pub(super) async fn search(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    let Some(q) = query.get("q").filter(|s| !s.trim().is_empty()) else {
        return Ok(Json(json!({"results":[]})));
    };
    let terms = cms::variants(q);
    if let Some(key) = query.get("source").filter(|key| !key.is_empty()) {
        let site = cfg.site(key)?;
        let rows = from_site(
            &state,
            site,
            &terms,
            cfg.ttl,
            cfg.pages,
            cfg.include_filtered,
        )
        .await?;
        return Ok(Json(
            json!({"results": rows, "failures": 0, "failedSources": []}),
        ));
    }
    let requests = cfg
        .sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            let task = from_site(
                &state,
                site,
                &terms,
                cfg.ttl,
                cfg.pages,
                cfg.include_filtered,
            );
            async move { (i, task.await) }
        })
        .collect::<Vec<_>>();
    let mut tasks = stream::iter(requests).buffer_unordered(8);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(22);
    let mut batches = Vec::new();
    let mut succeeded = vec![false; cfg.sites.len()];
    while let Ok(Some((i, result))) = tokio::time::timeout_at(deadline, tasks.next()).await {
        if let Ok(rows) = result {
            succeeded[i] = true;
            batches.push((i, rows));
        }
    }
    batches.sort_by_key(|(i, _)| *i);
    let failed_sources: Vec<_> = cfg
        .sites
        .iter()
        .zip(succeeded)
        .filter_map(|(site, ok)| (!ok).then_some(&site.key))
        .collect();
    Ok(Json(
        json!({"results":batches.into_iter().flat_map(|(_,rows)|rows).collect::<Vec<_>>(), "failures": failed_sources.len(), "failedSources": failed_sources}),
    ))
}
pub(super) async fn one(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Response> {
    let (Ok(q), Ok(key)) = (field(&query, "q"), field(&query, "resourceId")) else {
        return Ok(
            Json(json!({"error":"缺少必要参数: q 或 resourceId","result":null})).into_response(),
        );
    };
    let Ok(site) = cfg.site(key) else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error":format!("未找到指定的视频源: {key}"),"result":null})),
        )
            .into_response());
    };
    let mut rows = from_site(
        &state,
        site,
        &cms::variants(q),
        cfg.ttl,
        cfg.pages,
        cfg.include_filtered,
    )
    .await?;
    rows.retain(|v| v["title"] == q);
    if rows.is_empty() {
        Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"未找到结果","result":null})),
        )
            .into_response())
    } else {
        Ok(Json(json!({"results":rows})).into_response())
    }
}
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn event(mut body: Value) -> std::result::Result<Event, Infallible> {
    body["timestamp"] = json!(now_ms());
    Ok(Event::default().data(body.to_string()))
}
pub(super) async fn progressive(
    State(state): State<AppState>,
    cfg: Sources,
    Query(params): Query<Params>,
) -> Result<Response> {
    let query = field(&params, "q")
        .map_err(|_| Failure(StatusCode::BAD_REQUEST, "搜索关键词不能为空"))?
        .to_owned();
    let messages = async_stream::stream! {
        let total = cfg.sites.len();
        yield event(json!({"type":"start", "query":query, "totalSources":total}));
        let terms = cms::variants(&query);
        let mut completed = 0;
        let mut count = 0;
        let requests = cfg.sites.iter().map(|site| {
            let response = from_site(&state, site, &terms, cfg.ttl, cfg.pages, cfg.include_filtered);
            async move { (site, response.await) }
        }).collect::<Vec<_>>();
        let mut tasks = stream::iter(requests).buffer_unordered(8);
        while let Some((site, result)) = tasks.next().await {
            completed += 1;
            let mut body = json!({
                "source": site.key, "sourceName": site.name,
                "completedSources": completed, "totalSources": total
            });
            match result {
                Ok(rows) => {
                    count += rows.len();
                    body["type"] = json!("source_result");
                    body["results"] = Value::Array(rows);
                }
                Err(err) => {
                    body["type"] = json!("source_error");
                    body["error"] = json!(err.1);
                }
            }
            yield event(body);
        }
        yield event(json!({"type":"complete", "totalResults":count, "completedSources":completed}));
    };
    let mut response = Sse::new(messages)
        .keep_alive(KeepAlive::default())
        .into_response();
    response.headers_mut().insert(
        "x-accel-buffering",
        axum::http::HeaderValue::from_static("no"),
    );
    Ok(response)
}
pub(super) async fn suggestions(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    let (Ok(q), Some(site)) = (field(&query, "q"), cfg.sites.first()) else {
        return Ok(Json(json!({"suggestions":[]})));
    };
    let term = q.trim().to_lowercase();
    let (rows, _) = cms::page(&state, site, cfg.ttl, q.trim(), 1).await?;
    let mut seen = HashSet::new();
    let mut suggestions = Vec::new();
    for row in rows
        .iter()
        .filter(|r| cfg.include_filtered || !is_filtered(r))
    {
        for text in row["title"]
            .as_str()
            .unwrap_or_default()
            .split([' ', '-', ':', '：', '·', '、'])
        {
            let word = text.to_lowercase();
            if text.chars().count() < 2 || !word.contains(&term) || !seen.insert(text) {
                continue;
            }
            let (kind, score) = if word == term {
                ("exact", 20)
            } else if word.starts_with(&term) || word.ends_with(&term) {
                ("related", 18)
            } else {
                ("related", 15)
            };
            suggestions.push((
                score,
                json!({"text":text,"type":kind,"score":f64::from(score)/10.}),
            ));
        }
    }
    suggestions.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    Ok(Json(
        json!({"suggestions":suggestions.into_iter().take(8).map(|(_,v)|v).collect::<Vec<_>>()}),
    ))
}
