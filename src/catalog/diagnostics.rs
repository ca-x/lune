use super::{
    AppState, CacheKind, Duration, Failure, Json, Params, Query, Result, Source, Sources, State,
    StatusCode, Value, cms, field, json, live,
};
use crate::account::User;
use axum::Extension;
use futures_util::{StreamExt, stream};
use std::time::Instant;

fn admin(user: &User) -> Result<()> {
    if user.admin {
        Ok(())
    } else {
        Err(Failure(StatusCode::FORBIDDEN, "需要管理员权限"))
    }
}
fn owner(user: &User, state: &AppState) -> Result<()> {
    if user.username == state.owner {
        Ok(())
    } else {
        Err(Failure(StatusCode::FORBIDDEN, "需要站长权限"))
    }
}
async fn configured(state: &AppState) -> Result<Vec<Source>> {
    let value = state
        .config()
        .await
        .map_err(|_| Failure(StatusCode::INTERNAL_SERVER_ERROR, "读取配置失败"))?;
    Ok(Source::load(&value, &["SourceConfig", "api_site"], "api"))
}
pub(super) async fn weights(cfg: Sources) -> Json<Value> {
    let weights = cfg
        .sites
        .iter()
        .map(|s| (s.key.clone(), json!(s.weight)))
        .collect::<serde_json::Map<_, _>>();
    Json(json!({"weights":weights}))
}
pub(super) async fn sources(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    admin(&user)?;
    Ok(Json(
        json!({"sources":configured(&state).await?.into_iter().map(|s|json!({"key":s.key,"name":s.name,"disabled":s.disabled})).collect::<Vec<_>>()}),
    ))
}
pub(super) async fn probe(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    admin(&user)?;
    let q = field(&params, "q")?;
    let key = field(&params, "source")?;
    let source = configured(&state)
        .await?
        .into_iter()
        .find(|s| s.key == key)
        .ok_or(Failure(StatusCode::NOT_FOUND, "未找到源"))?;
    let start = Instant::now();
    let data = cms::payload(
        &state,
        &source,
        Duration::ZERO,
        &[("ac", "videolist"), ("wd", q)],
    )
    .await?;
    if !data.is_object()
        || data
            .get("code")
            .is_some_and(|v| v != 1 && v != "1" && !v.is_null())
    {
        return Err(Failure(StatusCode::BAD_GATEWAY, "上游搜索接口返回错误"));
    }
    let list = cms::items(&data);
    let term = q.to_lowercase();
    let matches = list
        .iter()
        .filter_map(|v| v["vod_name"].as_str().or_else(|| v["title"].as_str()))
        .filter(|s| s.to_lowercase().contains(&term))
        .collect::<Vec<_>>();
    let rate = if list.is_empty() {
        0.
    } else {
        matches.len() as f64 / list.len() as f64
    };
    Ok(Json(
        json!({"success":true,"source":source.key,"sourceName":source.name,"results":list,"total":list.len(),"resultCount":list.len(),"matchRate":rate,"topMatches":matches.into_iter().take(3).collect::<Vec<_>>(),"durationMs":start.elapsed().as_millis(),"disabled":source.disabled}),
    ))
}
pub(super) async fn refresh(
    State(state): State<AppState>,
    cfg: Sources,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    admin(&user)?;
    state
        .catalog
        .cache
        .lock()
        .await
        .clear(Some(CacheKind::Live));
    let tasks = cfg
        .lives
        .iter()
        .map(|s| {
            let req = live::load(&state, s, cfg.ttl);
            async move { (s.key.as_str(), req.await) }
        })
        .collect::<Vec<_>>();
    let mut stream = stream::iter(tasks).buffered(4);
    let mut sources = Vec::new();
    while let Some((key, r)) = stream.next().await {
        sources.push(match r {
            Ok(playlist) => json!({"key":key,"channelNumber":playlist.channels.len()}),
            Err(e) => json!({"key":key,"error":e.1}),
        });
    }
    Ok(Json(
        json!({"success":true,"sources":sources,"message":"直播源刷新完成"}),
    ))
}
pub(super) async fn stats(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    owner(&user, &state)?;
    let data = state.catalog.cache.lock().await.stats();
    Ok(Json(json!({"success":true,"data":data})))
}
pub(super) async fn clear(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    owner(&user, &state)?;
    let kind = field(&params, "type")?;
    let mut cache = state.catalog.cache.lock().await;
    let count = match kind {
        "all" => cache.clear(None),
        "search" => cache.clear(Some(CacheKind::Search)),
        "live" => cache.clear(Some(CacheKind::Live)),
        "vod" => cache.clear(Some(CacheKind::Vod)),
        "expired" => cache.remove_expired(),
        _ => return Err(Failure(StatusCode::BAD_REQUEST, "无效的缓存类型")),
    };
    Ok(Json(
        json!({"success":true,"data":{"clearedCount":count,"message":format!("已清理 {count} 个缓存项")}}),
    ))
}

pub(super) async fn performance(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>> {
    admin(&user)?;
    Ok(Json(
        json!({"ok":true,"data":state.catalog.metrics.snapshot()}),
    ))
}
