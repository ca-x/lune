use super::{
    AppState, Duration, Failure, Json, Params, Query, Result, Source, Sources, State, StatusCode,
    Value, cms, field, json,
};
use axum::response::{
    IntoResponse, Response, Sse,
    sse::{Event, KeepAlive},
};
use futures_util::{StreamExt, stream};
use pinyin::ToPinyinMulti;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    time::{SystemTime, UNIX_EPOCH},
};
use unicode_normalization::UnicodeNormalization;

async fn from_site(
    state: &AppState,
    cfg: &Sources,
    site: &Source,
    terms: &[String],
    initials: Option<&str>,
    pinyin_rows: &[Value],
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
    let mut matched_rows = pinyin_rows.to_vec();
    if let Some(initials) = initials.filter(|_| rows.is_empty() && matched_rows.is_empty())
        && let Ok(Ok(data)) = tokio::time::timeout(
            Duration::from_millis(1200),
            first_browse_page(state, site, cfg.ttl),
        )
        .await
    {
        matched_rows = matching_pinyin_rows(&data, initials);
    }
    rows.extend(
        matched_rows
            .iter()
            .filter_map(|row| cms::video(site, row, false)),
    );
    if failed && rows.is_empty() {
        return Err(error);
    }
    let mut seen = HashSet::new();
    rows.retain(|row| {
        cfg.permits_item(site, row)
            && seen.insert(row["id"].as_str().unwrap_or_default().to_owned())
    });
    for row in &mut rows {
        cfg.redact_result(site, row);
        state.catalog.relay.personal_poster(cfg, site, row);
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
        let (initials, matches) = pinyin_candidates(&state, &cfg, q, Some(site)).await;
        let mut rows = from_site(
            &state,
            &cfg,
            site,
            &terms,
            initials.as_deref(),
            matches.get(&site.key).map_or(&[], Vec::as_slice),
        )
        .await?;
        cfg.recheck_child(&state).await?;
        rows.retain(|row| kind.is_none_or(|kind| cms::media_type(site, row) == Some(kind)));
        return Ok(Json(
            json!({"results": rows, "failures": 0, "failedSources": []}),
        ));
    }
    let (initials, matches) = pinyin_candidates(&state, &cfg, q, None).await;
    let requests = cfg
        .sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            let initials = (i < 12 && site.child_allowed())
                .then_some(initials.as_deref())
                .flatten();
            let task = from_site(
                &state,
                &cfg,
                site,
                &terms,
                initials,
                matches.get(&site.key).map_or(&[], Vec::as_slice),
            );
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
    let mut rows = from_site(&state, &cfg, site, &cms::variants(q), None, &[]).await?;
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
        let (initials, matches) = pinyin_candidates(&state, &cfg, &query, None).await;
        let mut completed = 0;
        let mut count = 0;
        let requests = cfg.sites.iter().enumerate().map(|(index, site)| {
            let initials = (index < 12 && site.child_allowed()).then_some(initials.as_deref()).flatten();
            let response = from_site(&state, &cfg, site, &terms, initials, matches.get(&site.key).map_or(&[], Vec::as_slice));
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

#[derive(Serialize)]
struct QuickTitle<'a> {
    id: String,
    title: String,
    year: String,
    source: &'a str,
    source_name: &'a str,
}

fn normalized_title(value: &str) -> String {
    fast2s::convert(
        &value
            .nfkc()
            .flat_map(char::to_lowercase)
            .collect::<String>(),
    )
}

fn title_rank(title: &str, query: &str, initials: &str) -> Option<u8> {
    let title = normalized_title(title);
    if title == query {
        return Some(0);
    }
    if title.starts_with(query) {
        return Some(1);
    }
    if title.contains(query) {
        return Some(2);
    }
    if !valid_initials(initials) {
        return None;
    }
    let letters: Vec<_> = title.chars().filter(|c| c.is_alphanumeric()).collect();
    letters
        .windows(initials.len())
        .enumerate()
        .find_map(|(position, part)| {
            let matched = part.iter().zip(initials.bytes()).all(|(c, b)| {
                *c == char::from(b)
                    || c.to_pinyin_multi().is_some_and(|syllables| {
                        syllables
                            .into_iter()
                            .any(|p| p.first_letter().as_bytes() == [b])
                    })
            });
            matched.then_some(if letters.len() == initials.len() {
                3
            } else if position == 0 {
                4
            } else {
                5
            })
        })
}

fn initials_key(query: &str) -> String {
    query.replace(
        |c: char| c.is_whitespace() || matches!(c, '-' | '.' | '_'),
        "",
    )
}

fn valid_initials(initials: &str) -> bool {
    (2..=32).contains(&initials.len())
        && initials.starts_with(|c: char| c.is_ascii_lowercase())
        && initials.bytes().all(|b| b.is_ascii_alphanumeric())
}

async fn first_browse_page(state: &AppState, site: &Source, ttl: Duration) -> Result<Value> {
    cms::payload(state, site, ttl, &[("ac", "videolist"), ("pg", "1")]).await
}

fn ordinary_titles(data: &Value) -> impl Iterator<Item = &Value> {
    let restricted: HashSet<_> = cms::categories(data)
        .as_array()
        .into_iter()
        .flatten()
        .filter(|category| cms::adult_item(category))
        .map(|category| cms::text(category, &["type_id"]))
        .collect();
    cms::items(data).iter().take(100).filter(move |row| {
        !cms::adult_item(row) && !restricted.contains(&cms::text(row, &["type_id"]))
    })
}

fn pinyin_rank(title: &str, initials: &str) -> Option<u8> {
    if title.chars().take(151).count() > 150 {
        return None;
    }
    title_rank(title, initials, initials).filter(|rank| *rank >= 3)
}

fn matching_pinyin_rows(data: &Value, initials: &str) -> Vec<Value> {
    let mut rows = ordinary_titles(data)
        .filter_map(|row| {
            let title = cms::text(row, &["vod_name", "title"]);
            let rank = pinyin_rank(&title, initials)?;
            let id = cms::text(row, &["vod_id", "id"]);
            cms::validate_id(&id).ok()?;
            Some((rank, row))
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(rank, _)| *rank);
    rows.into_iter()
        .take(12)
        .map(|(_, row)| row.clone())
        .collect()
}

async fn pinyin_candidates(
    state: &AppState,
    cfg: &Sources,
    q: &str,
    only: Option<&Source>,
) -> (Option<String>, HashMap<String, Vec<Value>>) {
    let initials = initials_key(&normalized_title(q));
    let mut matches = HashMap::<String, Vec<Value>>::new();
    if cfg.child.is_some() || !valid_initials(&initials) || only.is_some_and(|s| !s.child_allowed())
    {
        return (None, matches);
    }
    let sites = only.map_or(cfg.sites.as_slice(), std::slice::from_ref);
    for (index, bytes) in state.catalog.search_documents(sites, cfg.ttl).await {
        let Ok(data) =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        else {
            continue;
        };
        let rows = matching_pinyin_rows(&data, &initials);
        if !rows.is_empty() {
            matches
                .entry(sites[index].key.clone())
                .or_default()
                .extend(rows);
        }
    }

    // Saved titles are hints. Resolve them through an enabled source before displaying them.
    let personal = async {
        let (favorites, records) = tokio::join!(
            crate::storage::items(&state.db, &cfg.username, "favorite"),
            crate::storage::items(&state.db, &cfg.username, "record"),
        );
        let mut seen = HashSet::new();
        let mut hints = Vec::new();
        for (key, row) in [favorites, records].into_iter().flatten().flatten() {
            let Some((source, id)) = key.split_once('+') else {
                continue;
            };
            let Ok(site) = cfg.site(source) else { continue };
            if !site.child_allowed()
                || only.is_some_and(|only| only.key != site.key)
                || cms::validate_id(id).is_err()
            {
                continue;
            }
            let title = cms::text(&row, &["title"]);
            let Some(rank) = pinyin_rank(&title, &initials) else {
                continue;
            };
            if !seen.insert(key.clone())
                || matches.get(source).is_some_and(|known| {
                    known
                        .iter()
                        .any(|row| cms::text(row, &["vod_id", "id"]) == id)
                })
            {
                continue;
            }
            let stamp = row["save_time"].as_i64().unwrap_or_default();
            hints.push((rank, std::cmp::Reverse(stamp), site, id.to_owned(), title));
        }
        hints.sort_by_key(|(rank, stamp, _, _, _)| (*rank, *stamp));
        let mut tasks = Vec::new();
        for (_, _, site, id, title) in hints.into_iter().take(4) {
            let initials = &initials;
            tasks.push(async move {
                let data =
                    cms::payload(state, site, cfg.ttl, &[("ac", "videolist"), ("wd", &title)])
                        .await
                        .ok()?;
                let row = ordinary_titles(&data).find(|row| {
                    cms::text(row, &["vod_id", "id"]) == id
                        && pinyin_rank(&cms::text(row, &["vod_name", "title"]), initials).is_some()
                })?;
                Some((site, row.clone()))
            });
        }
        let mut requests = stream::iter(tasks).buffer_unordered(4);
        let mut verified = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(900);
        while let Ok(Some(found)) = tokio::time::timeout_at(deadline, requests.next()).await {
            verified.extend(found);
        }
        verified
    };
    for (site, row) in personal.await {
        matches.entry(site.key.clone()).or_default().push(row);
    }
    (Some(initials), matches)
}

pub(super) async fn quick_titles(
    State(state): State<AppState>,
    cfg: Sources,
    Query(query): Query<Params>,
) -> Result<Json<Value>> {
    if cfg.child.is_some() {
        return Err(Failure(StatusCode::FORBIDDEN, "Not allowed in kids mode"));
    }
    let q = field(&query, "q")?.trim();
    if q.chars().take(151).count() > 150 {
        return Err(Failure(StatusCode::BAD_REQUEST, "Search term is too long"));
    }
    let query = normalized_title(q);
    let initials = initials_key(&query);
    // Use the same cache keys as the first library page. Bound cold lookups so
    // opening search cannot fan out across a large subscription.
    let tasks: Vec<_> = cfg
        .sites
        .iter()
        .filter(|site| site.child_allowed())
        .take(12)
        .enumerate()
        .map(|(index, site)| {
            let fetch = first_browse_page(&state, site, cfg.ttl);
            async move { (index, site, fetch.await) }
        })
        .collect();
    let cold = async {
        let mut available = tasks.is_empty();
        let mut requests = stream::iter(tasks).buffer_unordered(6);
        let mut matches = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1800);
        while let Ok(Some((index, site, response))) =
            tokio::time::timeout_at(deadline, requests.next()).await
        {
            let Ok(data) = response else { continue };
            available = true;
            matches.extend(quick_matches(
                site,
                index,
                ordinary_titles(&data),
                &query,
                &initials,
            ));
        }
        (available, matches)
    };
    let ((available, mut matches), (_, cached)) =
        tokio::join!(cold, pinyin_candidates(&state, &cfg, q, None));
    if !available && cached.is_empty() {
        return Err(super::UPSTREAM);
    }
    for (index, site) in cfg.sites.iter().enumerate() {
        if let Some(rows) = cached.get(&site.key) {
            matches.extend(quick_matches(site, index, rows.iter(), &query, &initials));
        }
    }
    matches.sort_unstable_by_key(|(rank, source, position, _)| (*rank, *source, *position));
    let mut seen = HashSet::new();
    let items: Vec<_> = matches
        .into_iter()
        .map(|(_, _, _, item)| item)
        .filter(|item| seen.insert((item.source, item.id.clone())))
        .take(8)
        .collect();
    Ok(Json(json!({"items": items})))
}

fn quick_matches<'a, 'row>(
    site: &'a Source,
    index: usize,
    rows: impl Iterator<Item = &'row Value>,
    query: &str,
    initials: &str,
) -> Vec<(u8, usize, usize, QuickTitle<'a>)> {
    rows.enumerate()
        .filter_map(|(position, row)| {
            let title = cms::text(row, &["vod_name", "title"]);
            if title.chars().take(151).count() > 150 {
                return None;
            }
            let rank = title_rank(&title, query, initials)?;
            let id = cms::text(row, &["vod_id", "id"]);
            cms::validate_id(&id).ok()?;
            Some((
                rank,
                index,
                position,
                QuickTitle {
                    id,
                    title,
                    year: cms::text(row, &["vod_year", "year"]),
                    source: &site.key,
                    source_name: &site.name,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_title_matches_exact_prefix_and_polyphonic_initials() {
        assert_eq!(title_rank("The ddjh film", "ddjh", "ddjh"), Some(2));
        assert_eq!(title_rank("流浪地球 2", "流浪地球", "流浪地球"), Some(1));
        assert_eq!(title_rank("流浪地球", "流浪地球", "流浪地球"), Some(0));
        assert_eq!(title_rank("流浪地球 2", "lldq2", "lldq2"), Some(3));
        assert_eq!(title_rank("重慶森林", "cqsl", "cqsl"), Some(3));
        assert_eq!(title_rank("我在重庆森林", "cqsl", "cqsl"), Some(5));
        assert_eq!(title_rank("重庆森林", "z", "z"), None);
        assert_eq!(normalized_title("ＡＢＣ　重慶"), "abc 重庆");
    }
}
