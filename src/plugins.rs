//! Native Rutis services are shared. Their configured sources and opt-outs are resolved per viewer.
pub(crate) mod pages;
pub(crate) mod preferences;
mod smart;

use std::{collections::HashSet, sync::Arc};

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use rutis::{Ctx, Plugin, host::CtxHost};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    AppState, Error, account::User, catalog, discovery::Acceleration, integrations::EmbyProviders,
};
use smart::SmartSource;

struct Builtin<T>(&'static str, T);

impl<T: Clone + Send + Sync + 'static> Plugin for Builtin<T> {
    type Deps = ();

    fn name(&self) -> &str {
        self.0
    }

    async fn apply(&self, ctx: &Ctx, (): ()) -> rutis::Result {
        ctx.provide(self.1.clone())?;
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Runtime {
    ctx: Ctx,
    fixed: Arc<[Entry]>,
    market: crate::plugin_market::Runtime,
}

impl Runtime {
    pub(crate) async fn start() -> anyhow::Result<Self> {
        Self::start_with_cache(crate::player_tools::Cache::default()).await
    }

    pub(crate) async fn start_with_cache(
        cache: crate::player_tools::Cache,
    ) -> anyhow::Result<Self> {
        let ctx = Ctx::root_with(tokio::runtime::Handle::current());
        let mut fixed = Vec::new();
        async fn mount<T: Clone + Send + Sync + 'static>(
            ctx: &Ctx,
            id: &'static str,
            provider: T,
        ) -> anyhow::Result<()> {
            ctx.plugin(Builtin(id, provider)).await?;
            Ok(())
        }
        // Assemble the catalog and resolve every required fiber before serving traffic.
        let assembled = async {
            mount(&ctx, "cms", catalog::CmsProviders).await?;
            mount(&ctx, "iptv", catalog::IptvProviders).await?;
            mount(&ctx, "emby", EmbyProviders).await?;
            mount(&ctx, "downloads", crate::downloads::Downloads::default()).await?;
            ctx.plugin(crate::qbittorrent::QBittorrent).await?;
            ctx.plugin(crate::openlist::OpenListPlugin).await?;
            macro_rules! fixed_service {
                ($id:expr, $kind:ident, $service:expr) => {{
                    mount(&ctx, $id, $service).await?;
                    fixed.push(Entry::new($id.to_owned(), Kind::$kind, None));
                }};
            }
            fixed_service!("nas-library", Playback, crate::nas::NasLibrary::default());
            fixed_service!(
                "magnet-player",
                Playback,
                crate::magnet::MagnetPlayer::default()
            );
            fixed_service!(
                crate::resource_search::PLUGIN_ID,
                Tool,
                crate::resource_search::ResourceSearch::default()
            );
            fixed_service!(
                "remote-backup",
                Tool,
                crate::account::remote_backup::RemoteBackup::default()
            );
            fixed_service!(
                "douban-catalog",
                Metadata,
                crate::discovery::DoubanCatalog::default()
            );
            fixed_service!("douban-data", Metadata, Acceleration::<0>);
            fixed_service!("douban-image", Metadata, Acceleration::<1>);
            fixed_service!("bangumi-data", Metadata, Acceleration::<2>);
            fixed_service!("bangumi-image", Metadata, Acceleration::<3>);
            fixed_service!("smart-source", Tool, SmartSource::default());
            mount(&ctx, crate::player_tools::ARCHIVE_PLUGIN, cache).await?;
            fixed.push(Entry::new(
                crate::player_tools::ARCHIVE_PLUGIN.into(),
                Kind::Tool,
                None,
            ));
            mount(
                &ctx,
                crate::discovery::AI_PLUGIN_ID,
                crate::discovery::AiRecommendations,
            )
            .await?;
            fixed.push(Entry::new(
                crate::discovery::AI_PLUGIN_ID.into(),
                Kind::Tool,
                None,
            ));
            fixed.push(Entry::new(crate::rooms::PLUGIN_ID.into(), Kind::Tool, None));
            fixed.push(Entry::new(
                crate::openlist::XIAOYA.into(),
                Kind::Playback,
                None,
            ));
            for id in [crate::cloud_drives::DROPBOX, crate::cloud_drives::PAN123] {
                fixed.push(Entry::new(id.into(), Kind::Playback, None));
            }
            fixed.push(Entry::new("bing-wallpaper".into(), Kind::Appearance, None));
            anyhow::Ok(())
        }
        .await;
        if let Err(err) = assembled {
            ctx.shutdown().await?;
            return Err(err);
        }
        Ok(Self {
            ctx,
            fixed: fixed.into(),
            market: tokio::task::spawn_blocking(crate::plugin_market::Runtime::load).await?,
        })
    }

    pub(crate) fn market(&self) -> &crate::plugin_market::Runtime {
        &self.market
    }

    #[cfg(test)]
    pub(crate) fn with_test_market(mut self, path: std::path::PathBuf) -> Self {
        self.market = crate::plugin_market::Runtime::load_dir(path);
        self
    }

    pub(crate) fn service<T: Send + Sync + 'static>(&self) -> Result<Arc<T>, Error> {
        self.ctx
            .get::<T>()
            .ok_or_else(|| Error(StatusCode::SERVICE_UNAVAILABLE, "Plugin unavailable".into()))
    }

    pub(crate) async fn shutdown(&self) -> anyhow::Result<()> {
        if let Some(player) = self.ctx.get::<crate::magnet::MagnetPlayer>() {
            player.shutdown().await;
        }
        if let Some(archive) = self.ctx.get::<crate::player_tools::Cache>() {
            archive.shutdown().await;
        }
        self.ctx.shutdown().await?;
        Ok(())
    }

    fn entries(&self, config: &Value, user: &User) -> Result<Vec<Entry>, Error> {
        let mut entries = catalog::plugin_entries(self, config, &user.username)?;
        entries.extend(
            self.service::<EmbyProviders>()?
                .entries(config, &user.username),
        );
        entries.extend(self.service::<crate::downloads::Downloads>()?.plugins());
        let douban = self.service::<crate::discovery::DoubanCatalog>()?;
        entries.extend(
            self.fixed
                .iter()
                .filter(|e| e.id != "douban-catalog" || douban.configured(config))
                .filter(|e| e.id != "remote-backup" || user.role == "owner")
                .cloned(),
        );
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert(entry.id.clone()));
        Ok(entries)
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Playback,
    Metadata,
    Iptv,
    Tool,
    Appearance,
}

#[derive(Clone, Serialize)]
pub(crate) struct Entry {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    adult: bool,
    #[serde(rename = "downloadManager", skip_serializing_if = "std::ops::Not::not")]
    download_manager: bool,
    #[serde(rename = "providerPlugin", skip_serializing_if = "Option::is_none")]
    provider_plugin: Option<&'static str>,
    enabled: bool,
}

impl Entry {
    pub(crate) fn tool(id: &str, name: &str) -> Self {
        Self::new(id.to_owned(), Kind::Tool, Some(name.to_owned()))
    }

    pub(crate) fn download_manager(id: &str, name: &str) -> Self {
        let mut entry = Self::tool(id, name);
        entry.download_manager = true;
        entry
    }

    fn new(id: String, kind: Kind, name: Option<String>) -> Self {
        Self {
            id,
            kind,
            name,
            adult: false,
            download_manager: false,
            provider_plugin: None,
            page: None,
            enabled: true,
        }
    }

    pub(crate) fn cms(key: &str, name: &str, adult: bool) -> Self {
        let mut entry = Self::new(format!("cms:{key}"), Kind::Playback, Some(name.to_owned()));
        entry.adult = adult;
        entry
    }

    pub(crate) fn iptv(key: &str, name: &str, adult: bool) -> Self {
        let mut entry = Self::new(format!("iptv:{key}"), Kind::Iptv, Some(name.to_owned()));
        entry.adult = adult;
        entry
    }

    pub(crate) fn emby(key: &str, name: &str, adult: bool) -> Self {
        let mut entry = Self::new(format!("emby:{key}"), Kind::Playback, Some(name.to_owned()));
        entry.adult = adult;
        entry
    }
}

pub(crate) async fn disabled(state: &AppState, username: &str) -> Result<HashSet<String>, Error> {
    Ok(preferences::disabled(&state.db, username).await?)
}

pub(crate) async fn enabled(state: &AppState, username: &str, id: &str) -> Result<bool, Error> {
    Ok(preferences::enabled(&state.db, username, id).await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewerCheck {
    expected_user: Option<String>,
}
impl ViewerCheck {
    pub(crate) fn verify(&self, viewer: &User) -> Result<(), Error> {
        if self
            .expected_user
            .as_ref()
            .is_some_and(|name| name != &viewer.username)
        {
            Err(Error(StatusCode::CONFLICT, "Active account changed".into()))
        } else {
            Ok(())
        }
    }
}

async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Value>, Error> {
    check.verify(&user)?;
    let (config, exceptions) = tokio::try_join!(state.config(), async {
        Ok(preferences::exceptions(&state.db, &user.username).await?)
    })?;
    let personal = catalog::personal::plugin_sources(&state, &config, &user).await?;
    let mut entries = state.plugins.entries(&config, &user)?;
    if user.role == "owner" && managed_plugin(&state, crate::account::parental::PLUGIN_ID) {
        entries.push(Entry::new(
            crate::account::parental::PLUGIN_ID.into(),
            Kind::Tool,
            None,
        ));
    }
    if user.role != "child" && managed_plugin(&state, crate::plugin_market::CONTENT) {
        entries.push(Entry::new(
            crate::plugin_market::CONTENT.into(),
            Kind::Playback,
            None,
        ));
    }
    if let Some(filter) = crate::plugin_market::module(&state, crate::plugin_market::HLS) {
        entries.push(Entry::new(
            crate::plugin_market::HLS.into(),
            Kind::Playback,
            None,
        ));
        if filter.supports_learning() {
            entries.push(Entry::new(
                crate::plugin_market::hls::OPTION.into(),
                Kind::Playback,
                None,
            ));
        }
    }
    entries.extend(personal.iter().map(|source| {
        let mut entry = Entry::cms(&source.key, &source.name, source.adult);
        entry.provider_plugin = source.provider_plugin();
        entry
    }));
    for entry in &mut entries {
        entry.enabled = preferences::default_enabled(&entry.id) != exceptions.contains(&entry.id);
    }
    let entries = pages::attach(&state, &user, entries).await?;
    Ok(Json(json!({
        "plugins": entries,
        "configVersion": catalog::personal::catalog_version(&config, &personal),
    })))
}

#[derive(Deserialize, Serialize)]
struct Choice {
    id: String,
    enabled: bool,
}

fn managed_plugin(state: &AppState, id: &str) -> bool {
    crate::plugin_market::module(state, id).is_some()
}

async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(choice): Json<Choice>,
) -> Result<Json<Choice>, Error> {
    check.verify(&user)?;
    let config = state.config().await?;
    let site_plugin = state
        .plugins
        .entries(&config, &user)?
        .iter()
        .any(|e| e.id == choice.id)
        || ((choice.id == crate::plugin_market::HLS
            || (choice.id == crate::plugin_market::CONTENT && user.role != "child")
            || (choice.id == crate::account::parental::PLUGIN_ID && user.role == "owner"))
            && managed_plugin(&state, &choice.id))
        || (choice.id == crate::plugin_market::hls::OPTION
            && crate::plugin_market::module(&state, crate::plugin_market::HLS)
                .is_some_and(|filter| filter.supports_learning()));
    let private_source = if choice.id.starts_with("cms:personal-cms-")
        || choice.id.starts_with("cms:content-source:")
    {
        catalog::personal::plugin_sources(&state, &config, &user)
            .await?
            .iter()
            .any(|source| choice.id.strip_prefix("cms:") == Some(source.key.as_str()))
    } else {
        false
    };
    if !site_plugin && !private_source {
        return Err(Error(StatusCode::NOT_FOUND, "Plugin unavailable".into()));
    }
    let db = state.db.clone();
    let username = user.username;
    let owner = username.clone();
    let id = choice.id.clone();
    let enabled = choice.enabled;
    let persist =
        async move { preferences::set_enabled(&db, &owner, &id, enabled, &headers).await };
    if choice.id == "magnet-player" {
        state
            .plugins
            .service::<crate::magnet::MagnetPlayer>()?
            .change_preference(username, enabled, persist)
            .await?;
    } else {
        persist.await?;
        if choice.id == crate::rooms::PLUGIN_ID && !choice.enabled {
            state.rooms.disconnect(&username);
        }
    }
    Ok(Json(choice))
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins", get(list).put(update))
        .merge(pages::routes())
        .merge(smart::routes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn server_shutdown_releases_the_native_services() {
        let runtime = Runtime::start().await.unwrap();
        assert!(runtime.service::<catalog::CmsProviders>().is_ok());
        assert!(runtime.service::<Acceleration<3>>().is_ok());
        assert!(runtime.service::<SmartSource>().is_ok());
        runtime.shutdown().await.unwrap();
        assert!(runtime.service::<catalog::CmsProviders>().is_err());
        assert!(runtime.service::<Acceleration<3>>().is_err());
        assert!(runtime.service::<SmartSource>().is_err());
    }
}
