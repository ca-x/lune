use super::{
    AppState, CacheKind, Duration, Failure, Json, Params, Query, Result, Sources, State,
    StatusCode, Value, cms, field, json, live,
};
use crate::{Error, account::User, integrations::EmbyProviders};
use axum::Extension;
use futures_util::{StreamExt, stream};
use std::{collections::HashSet, time::Instant};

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
pub(super) async fn weights(cfg: Sources) -> Json<Value> {
    Json(json!({"weights":super::plugins::weights(&cfg.sites)}))
}
pub(super) async fn sources(cfg: Sources, Extension(user): Extension<User>) -> Result<Json<Value>> {
    admin(&user)?;
    Ok(Json(
        json!({"sources":cfg.sites.iter().filter(|s|s.personal_revision.is_none()).map(|s|json!({"key":s.key,"name":s.name,"disabled":s.disabled})).collect::<Vec<_>>()}),
    ))
}

pub(super) async fn assignable_sources(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> std::result::Result<Json<Value>, Error> {
    admin(&user)?;
    let config = state.config().await?;
    Ok(Json(playback_options(&state, &config)?))
}

pub(crate) fn playback_options(
    state: &AppState,
    config: &Value,
) -> std::result::Result<Value, Error> {
    let mut seen = HashSet::new();
    let cms: Vec<_> = super::Source::load(config, &["SourceConfig", "api_site"], "api")
        .into_iter()
        .filter(|source| seen.insert(source.key.clone()))
        .map(|source| {
            json!({"key":source.key,"name":source.name,"disabled":source.disabled,"adult":source.adult})
        })
        .collect();
    let emby = state
        .plugins
        .service::<EmbyProviders>()?
        .source_options(config);
    Ok(json!({"cms":cms,"emby":emby}))
}
pub(super) async fn probe(
    State(state): State<AppState>,
    cfg: Sources,
    Extension(user): Extension<User>,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    admin(&user)?;
    let q = field(&params, "q")?;
    let key = field(&params, "source")?;
    let source = cfg.site(key)?;
    if source.personal_revision.is_some() {
        return Err(super::BAD_SOURCE);
    }
    let start = Instant::now();
    let data = cms::payload(
        &state,
        source,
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
        .clear_kind(&state.db, Some(CacheKind::Live))
        .await
        .map_err(|_| Failure(StatusCode::SERVICE_UNAVAILABLE, "清理缓存失败"))?;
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
    let data = state.catalog.stats().await;
    Ok(Json(json!({"success":true,"data":data})))
}
pub(super) async fn clear(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    owner(&user, &state)?;
    let kind = field(&params, "type")?;
    let group = match kind {
        "all" | "expired" => None,
        "search" => Some(CacheKind::Search),
        "live" => Some(CacheKind::Live),
        "vod" => Some(CacheKind::Vod),
        _ => return Err(Failure(StatusCode::BAD_REQUEST, "无效的缓存类型")),
    };
    let count = if kind == "expired" {
        state.catalog.cache.lock().await.remove_expired()
    } else {
        state
            .catalog
            .clear_kind(&state.db, group)
            .await
            .map_err(|_| Failure(StatusCode::SERVICE_UNAVAILABLE, "清理缓存失败"))?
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
