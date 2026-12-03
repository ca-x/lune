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

async fn from_site(
    state: &AppState,
    cfg: &Sources,
    site: &Source,
    terms: &[String],
) -> Result<Vec<Value>> {
    let first = stream::iter(
        terms
            .iter()
            .map(|term| cms::page(state, site, cfg.ttl, term, 1))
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
                    pages = count.min(cfg.pages);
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
            .map(|page| cms::page(state, site, cfg.ttl, &terms[0], page))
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
        cfg.permits_item(site, row)
            && seen.insert(row["id"].as_str().unwrap_or_default().to_owned())
    });
    for row in &mut rows {
        cfg.redact_result(row);
    }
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
    cfg.check_search(q)?;
    let kind = cms::child_type(&cfg, &query)?;
    let terms = cms::variants(q);
    if let Some(key) = query.get("source").filter(|key| !key.is_empty()) {
        let site = cfg.site(key)?;
        let mut rows = from_site(&state, &cfg, site, &terms).await?;
        cfg.recheck_child(&state).await?;
        rows.retain(|row| kind.is_none_or(|kind| cms::media_type(site, row) == Some(kind)));
        return Ok(Json(
            json!({"results": rows, "failures": 0, "failedSources": []}),
        ));
    }
    let requests = cfg
        .sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            let task = from_site(&state, &cfg, site, &terms);
            async move { (i, task.await) }
        })
        .collect::<Vec<_>>();
    let mut tasks = stream::iter(requests).buffer_unordered(8);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(22);
    let mut batches = Vec::new();
    let mut succeeded = vec![false; cfg.sites.len()];
    while let Ok(Some((i, result))) = tokio::time::timeout_at(deadline, tasks.next()).await {
        if let Ok(mut rows) = result {
            rows.retain(|row| {
                kind.is_none_or(|kind| cms::media_type(&cfg.sites[i], row) == Some(kind))
            });
            succeeded[i] = true;
            batches.push((i, rows));
        }
    }
    cfg.recheck_child(&state).await?;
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
    cfg.check_search(q)?;
    let Ok(site) = cfg.site(key) else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error":format!("未找到指定的视频源: {key}"),"result":null})),
        )
            .into_response());
    };
    let mut rows = from_site(&state, &cfg, site, &cms::variants(q)).await?;
    cfg.recheck_child(&state).await?;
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
    cfg.check_search(&query)?;
    let messages = async_stream::stream! {
        let total = cfg.sites.len();
        yield event(json!({"type":"start", "query":query, "totalSources":total}));
        let terms = cms::variants(&query);
        let mut completed = 0;
        let mut count = 0;
        let requests = cfg.sites.iter().map(|site| {
            let response = from_site(&state, &cfg, site, &terms);
            async move { (site, response.await) }
        }).collect::<Vec<_>>();
        let mut tasks = stream::iter(requests).buffer_unordered(8);
        while let Some((site, result)) = tasks.next().await {
            if let Err(error) = cfg.recheck_child(&state).await {
                yield event(json!({"type":"error", "error":error.1}));
                return;
            }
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
    let Ok(q) = field(&query, "q") else {
        return Ok(Json(json!({"suggestions":[]})));
    };
    cfg.check_search(q)?;
    let Some(site) = cfg.sites.first() else {
        return Ok(Json(json!({"suggestions":[]})));
    };
    let term = q.trim().to_lowercase();
    let (rows, _) = cms::page(&state, site, cfg.ttl, q.trim(), 1).await?;
    cfg.recheck_child(&state).await?;
    let mut seen = HashSet::new();
    let mut suggestions = Vec::new();
    for row in rows.iter().filter(|r| cfg.permits_item(site, r)) {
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
