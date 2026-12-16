//! Lune serves its embedded web client and media APIs from one HTTP listener.
mod account;
mod assets;
mod catalog;
mod cloud_drives;
mod config;
mod discovery;
mod downloads;
mod integrations;
mod magnet;
mod metrics;
mod nas;
mod openlist;
mod player_tools;
mod plugin_market;
mod plugins;
mod qbittorrent;
mod request_origin;
mod resource_search;
mod rooms;
mod storage;
mod wallpaper;

use std::{env, path::PathBuf, time::Duration};

use anyhow::Context;
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use sea_orm::{DatabaseConnection, DbErr};
use serde_json::{Value, json};
use tower_http::{compression::CompressionLayer, set_header::SetResponseHeaderLayer};

#[derive(Clone)]
struct AppState {
    db: DatabaseConnection,
    http: reqwest::Client,
    owner: String,
    catalog: catalog::Catalog,
    rooms: rooms::Rooms,
    plugins: plugins::Runtime,
    licenses: account::licensing::Licenses,
}

#[derive(Debug)]
struct Error(StatusCode, String);

impl Error {
    fn bad(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    fn unauthorized() -> Self {
        Self(StatusCode::UNAUTHORIZED, "Unauthorized".into())
    }
    fn forbidden() -> Self {
        Self(StatusCode::FORBIDDEN, "Forbidden".into())
    }
    fn upstream(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_GATEWAY, msg.into())
    }
    fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!(error = %err, "request failed");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error".into(),
        )
    }
}
impl From<DbErr> for Error {
    fn from(err: DbErr) -> Self {
        // Driver messages can include the failed row, including account hashes or provider keys.
        use sea_orm::{RuntimeErr, SqlxError};
        let category = match &err {
            DbErr::ConnectionAcquire(_) | DbErr::Conn(_) => "connection",
            DbErr::Exec(_) => "execution",
            DbErr::Query(_) => "query",
            _ => "model",
        };
        let code = match &err {
            DbErr::Exec(RuntimeErr::SqlxError(error))
            | DbErr::Query(RuntimeErr::SqlxError(error)) => match error.as_ref() {
                SqlxError::Database(error) => error.code(),
                _ => None,
            },
            _ => None,
        };
        tracing::error!(category, code = code.as_deref(), "database request failed");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error".into(),
        )
    }
}
impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        match err.downcast::<DbErr>() {
            Ok(db) => db.into(),
            Err(other) => Self::internal(other),
        }
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

async fn health() -> Json<Value> {
    Json(json!({"status":"ok", "version": env!("CARGO_PKG_VERSION")}))
}

fn app(state: AppState) -> Router {
    let private = account::routes()
        .merge(config::routes())
        .merge(catalog::routes())
        .merge(discovery::routes())
        .merge(integrations::routes())
        .merge(rooms::routes())
        .merge(player_tools::routes())
        .merge(plugins::routes())
        .merge(plugin_market::routes())
        .merge(nas::routes())
        .merge(magnet::routes())
        .merge(downloads::routes())
        .merge(qbittorrent::routes())
        .merge(openlist::routes())
        .merge(resource_search::routes())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            account::require_user,
        ));
    let api = private
        .merge(account::public_routes())
        .merge(wallpaper::routes())
        .merge(integrations::public_routes())
        .route("/api/health", get(health))
        .route("/api/server-config", get(config::public))
        .route("/api/license/site", get(account::licensing::public_status))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            account::licensing::enforce_domain,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            account::guard_restore,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            request_origin::protect,
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        ));
    Router::new()
        .merge(api)
        .route("/healthz", get(health))
        .fallback(assets::serve)
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(middleware::from_fn_with_state(
            state.catalog.metrics.clone(),
            metrics::observe,
        ))
        .with_state(state)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "lune=info".into()),
        )
        .init();
    let deployment = account::Deployment::from_env()?;
    let redis = catalog::RedisCache::from_env()?;
    let port: u16 = env::var("PORT")
        .unwrap_or_else(|_| "3000".into())
        .parse()
        .context("parse PORT")?;
    let bind = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".into());
    let listener = tokio::net::TcpListener::bind((bind.as_str(), port))
        .await
        .context("bind HTTP listener")?;
    let data_dir = PathBuf::from(env::var_os("DATA_DIR").unwrap_or_else(|| "data".into()));
    let db_url = if let Ok(url) = env::var("DATABASE_URL") {
        url
    } else {
        tokio::fs::create_dir_all(&data_dir)
            .await
            .context("create data directory")?;
        format!(
            "sqlite://{}?mode=rwc",
            data_dir.join("lune.sqlite3").display()
        )
    };
    let db = storage::connect(&db_url)
        .await
        .context("open application database")?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("Lune/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(20))
        .build()?;
    let catalog = catalog::Catalog::initialize(&db, redis).await?;
    let plugins = plugins::Runtime::start().await?;
    let site = env::var("SITE_BASE").ok();
    let licenses = account::licensing::Licenses::load(&data_dir, site.as_deref()).await;
    let mut state = AppState {
        plugins: plugins.clone(),
        db,
        http,
        owner: String::new(),
        catalog,
        rooms: Default::default(),
        licenses,
    };
    config::initialize(&state).await?;
    state.owner = deployment.resolve(&state).await?;
    let tracking = account::tracking::start(state.clone());
    let backups = account::remote_backup::start(state.clone());
    tokio::spawn(state.licenses.clone().renew());
    let subscriptions = tokio::spawn(config::refresh_subscriptions(state.clone()));
    let plugin_updates = tokio::spawn(plugin_market::updates::run(state.clone()));
    let content_subscriptions =
        tokio::spawn(plugin_market::content::refresh_subscriptions(state.clone()));
    if let Ok(cache) = state.plugins.service::<player_tools::Cache>()
        && let Err(error) = cache.resume(&state).await
    {
        tracing::warn!(error = %error.1, "could not resume unfinished cache jobs");
    }
    if let Ok(cache) = state.plugins.service::<player_tools::Cache>() {
        cache.start_sweeper(&state);
    }
    tracing::info!(address=%listener.local_addr()?, "listening");
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app(state))
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .into_future();
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result?,
        () = shutdown() => {
            tracking.abort();
            backups.abort();
            subscriptions.abort();
            plugin_updates.abort();
            content_subscriptions.abort();
            let _ = stop.send(());
            // Live streams can be open indefinitely. Give ordinary writes a chance to finish.
            match tokio::time::timeout(Duration::from_secs(5), server).await {
                Ok(result) => result?,
                Err(_) => tracing::info!("closing remaining connections at shutdown deadline"),
            }
        }
    }
    plugins.shutdown().await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
