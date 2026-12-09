//! Optional playback integrations. The catalog's existing grants carry media downloads.
mod cache;
mod danmu;
pub(crate) use cache::{
    Cache, KIND as ARCHIVE_KIND, PLUGIN as ARCHIVE_PLUGIN, playback_cache, valid_cache_quality_name,
};

use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};

use crate::{AppState, Error};

type Reply = Result<Json<Value>, Error>;

/// Mount inside the authenticated API router.
pub(crate) fn routes() -> Router<crate::AppState> {
    Router::new()
        .merge(cache::routes())
        .route("/api/player-tools/capabilities", get(capabilities))
        .route("/api/danmu-external/search", get(danmu::search))
        .route("/api/danmu-external/episodes", get(danmu::episodes))
        .route("/api/danmu-external", get(danmu::comments))
        .route("/api/admin/danmu-api/test", get(danmu::test))
}

async fn capabilities(State(state): State<AppState>) -> Reply {
    let config = state.config().await?;
    let download = config
        .get("DownloadConfig")
        .is_none_or(|c| c["enabled"] == true);
    Ok(Json(
        json!({"danmu": danmu::Provider::configured(&config).is_some(), "download": download}),
    ))
}

#[cfg(test)]
mod tests;
