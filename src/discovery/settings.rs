use crate::account::User;
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use super::{AppState, Error, Result, web_url};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Provider {
    Youtube,
    Bilibili,
    Bangumi,
    Douban,
    Tmdb,
    Netdisk,
    Ai,
    Acg,
    Shortdrama,
}
use Provider::{Acg, Ai, Bangumi, Bilibili, Douban, Netdisk, Shortdrama, Tmdb, Youtube};
const ALL: [Provider; 9] = [
    Youtube, Bilibili, Bangumi, Douban, Tmdb, Netdisk, Ai, Acg, Shortdrama,
];

pub(super) fn string<'a>(block: &'a Value, key: &str) -> &'a str {
    block[key].as_str().unwrap_or_default().trim()
}
fn flag(block: &Value, key: &str, default: bool) -> bool {
    block
        .get(key)
        .map_or(default, |v| v.as_bool() == Some(true))
}
pub(super) fn actor_enabled(site: &Value) -> bool {
    flag(site, "EnableTMDBActorSearch", false)
}
pub(super) fn releases_enabled(site: &Value) -> bool {
    flag(site, "EnableTMDBReleases", true)
}
pub(super) fn regions(block: &Value) -> Vec<String> {
    block["enabledRegions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| region_code(s))
        .map(str::to_ascii_uppercase)
        .collect()
}
pub(super) fn region_code(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic())
}

pub(super) struct DramaSource {
    pub key: String,
    pub name: String,
    pub url: Url,
    pub include_adult_categories: bool,
}

pub(super) async fn drama_sources(
    state: &AppState,
    config: &Value,
    username: &str,
) -> Result<Vec<DramaSource>> {
    let allow_mixed = crate::catalog::mixed_adult_categories(config)
        && crate::catalog::SourceAccess::new(config, username).permits_adult();
    Ok(crate::catalog::cms_for_user(state, config, username)
        .await?
        .into_iter()
        .filter(|s| s.short_drama)
        .filter_map(|s| {
            Some(DramaSource {
                url: web_url(&s.address)?,
                include_adult_categories: s.adult || allow_mixed,
                key: s.key,
                name: s.name,
            })
        })
        .collect())
}

impl Provider {
    fn block(self) -> &'static str {
        match self {
            Youtube => "YouTubeConfig",
            Bilibili => "BilibiliConfig",
            Bangumi => "BangumiConfig",
            Douban => "DoubanConfig",
            Tmdb => "SiteConfig",
            Netdisk => "NetDiskConfig",
            Ai => "AIRecommendConfig",
            Acg => "AcgConfig",
            Shortdrama => "ShortDramaConfig",
        }
    }
    pub(super) fn reason(self, config: &Value) -> Option<&'static str> {
        let v = &config[self.block()];
        let default = !matches!(self, Youtube | Netdisk | Ai);
        if !matches!(self, Tmdb) && !flag(v, "enabled", default) {
            return Some("disabled");
        }
        let configured = match self {
            Youtube if flag(v, "enableDemo", false) => return Some("demo"),
            Youtube => !string(v, "apiKey").is_empty(),
            Tmdb if !actor_enabled(v) && !releases_enabled(v) => return Some("disabled"),
            Tmdb => !string(v, "TMDBApiKey").is_empty(),
            Netdisk => web_url(string(v, "pansouUrl")).is_some(),
            Ai => {
                web_url(string(v, "apiUrl")).is_some()
                    && !string(v, "model").is_empty()
                    && !string(v, "apiKey").is_empty()
            }
            _ => true,
        };
        (!configured).then_some("unconfigured")
    }
    pub(super) async fn config(self, state: &AppState) -> Result<Value> {
        let config = state.config().await?;
        if self.reason(&config).is_some() {
            return Err(Error::forbidden());
        }
        Ok(config)
    }
}
#[derive(Serialize)]
pub(super) struct Status {
    id: Provider,
    available: bool,
    reason: Option<&'static str>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Providers {
    providers: Vec<Status>,
    tmdb_actor: bool,
    tmdb_releases: bool,
    youtube_regions: Vec<String>,
}
impl Providers {
    pub(super) fn from_config(config: &Value, has_drama: bool) -> Self {
        let providers = ALL
            .into_iter()
            .map(|id| {
                let reason = id
                    .reason(config)
                    .or_else(|| (matches!(id, Shortdrama) && !has_drama).then_some("unconfigured"));
                Status {
                    id,
                    available: reason.is_none(),
                    reason,
                }
            })
            .collect();
        let site = &config["SiteConfig"];
        let keyed = !string(site, "TMDBApiKey").is_empty();
        Self {
            providers,
            tmdb_actor: keyed && actor_enabled(site),
            tmdb_releases: keyed && releases_enabled(site),
            youtube_regions: regions(&config["YouTubeConfig"]),
        }
    }
}
pub(super) async fn providers(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<crate::plugins::ViewerCheck>,
) -> Result<Json<Providers>> {
    viewer.verify(&user)?;
    let config = state.config().await?;
    let has_drama = !drama_sources(&state, &config, &user.username)
        .await?
        .is_empty();
    let mut providers = Providers::from_config(&config, has_drama);
    for (provider, plugin) in [(Douban, "douban-catalog"), (Ai, super::AI_PLUGIN_ID)] {
        if !crate::plugins::enabled(&state, &user.username, plugin).await?
            && let Some(status) = providers.providers.iter_mut().find(|p| p.id == provider)
        {
            status.available = false;
            status.reason = Some("disabled");
        }
    }
    Ok(Json(providers))
}
