// Modified by the Lune project, 2026-12-02. See ../../../README.md.
//! Core HTTP client with rate-limited request handling and automatic login.

use async_trait::async_trait;
use std::path::PathBuf;

use crate::add_torrent::{AddTorrentAction, AddTorrentOptions};
use crate::get_torrents::{FilterOptions, Torrent};
#[cfg(test)]
use crate::{QBittorrentClientFactory, QBittorrentClientOptions};
use crate::{QBittorrentClientTrait, Response, Status};
use colored::Colorize;
use log::*;
use reqwest::cookie::Jar;
use reqwest::{Client, Method};
use rogue_logging::Failure;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use std::time::SystemTime;
use thiserror::Error;
use tokio::sync::Mutex;
use tower::limit::RateLimit;
use tower::{Service, ServiceExt};

/// A client for the qBittorrent API
///
/// Created by a [`QBittorrentClientFactory`]
pub struct QBittorrentClient {
    /// API host URL.
    pub(crate) host: String,
    /// `WebUI` username.
    pub(crate) username: String,
    /// `WebUI` password.
    pub(crate) password: String,
    /// Cookie jar for session persistence.
    pub(crate) cookies: Arc<Jar>,
    /// Rate-limited HTTP client.
    pub(crate) client: Mutex<RateLimit<Client>>,
}

impl QBittorrentClient {
    /// Create a client from options using default factory settings.
    #[cfg(test)]
    pub(crate) fn from_options(options: QBittorrentClientOptions) -> QBittorrentClient {
        let factory = QBittorrentClientFactory { options };
        factory.create()
    }

    /// Send a rate-limited request to the qBittorrent API.
    pub(crate) async fn request<T: Serialize>(
        &self,
        method: Method,
        endpoint: &str,
        data: T,
    ) -> Result<reqwest::Response, Failure<ClientAction>> {
        trace!("{} request {method} {endpoint}", "Sending".bold());
        let url = format!("{}/api/v2{endpoint}", self.host);
        let mut client = self.client.lock().await;
        let request_builder = client.get_ref().request(method.clone(), url.clone());
        let request = match method {
            Method::GET => Ok(request_builder.query(&data)),
            Method::POST => Ok(request_builder.form(&data)),
            _ => {
                return Err(Failure::from_action(ClientAction::BuildRequest)
                    .with("method", method.to_string())
                    .with("endpoint", endpoint));
            }
        }?;
        let request = request
            .build()
            .map_err(Failure::wrap(ClientAction::BuildRequest))?;
        let start = SystemTime::now();
        let result = client
            .ready()
            .await
            .expect("rate limiter should be available")
            .call(request)
            .await;
        let elapsed = start
            .elapsed()
            .expect("elapsed should not fail")
            .as_secs_f64();
        trace!("{} response after {elapsed:.3}", "Received".bold());
        result.map_err(Failure::wrap(ClientAction::SendRequest))
    }

    /// Make a request with automatic login
    ///
    /// - Logs in if no session cookie exists
    /// - On 403, logs the response and retries after a fresh login
    /// - On second failure, returns the error
    pub(crate) async fn request_with_login<T: Serialize>(
        &self,
        method: Method,
        endpoint: &str,
        data: &T,
    ) -> Result<reqwest::Response, Failure<ClientAction>> {
        self.ensure_login().await?;
        let response = self.request(method.clone(), endpoint, data).await?;
        if response.status().as_u16() == 403 {
            debug!(
                "{} 403 response for {method} {endpoint}, re-authenticating",
                "Received".bold()
            );
            let status = self.login().await?;
            if status != Status::Success {
                return Err(
                    Failure::from_action(ClientAction::Login).with("status", format!("{status:?}"))
                );
            }
            return self.request(method, endpoint, data).await;
        }
        Ok(response)
    }
}

/// Read the response body and parse it as a [`Status`].
///
/// - v5.2.0+ returns 204 on successful login
/// - Prior versions return 200 with `Ok.` as the body
pub(crate) async fn handle_status_response(
    method: &Method,
    endpoint: &str,
    response: reqwest::Response,
) -> Result<Status, Failure<ClientAction>> {
    let status_code = response.status().as_u16();
    if status_code == 204 {
        return Ok(Status::Success);
    }
    if matches!(status_code, 401 | 403) {
        return Ok(Status::Failure);
    }
    if status_code != 200 || !content_type_is(&response, "text/plain") {
        return Err(Failure::from_action(ClientAction::ValidateResponse));
    }
    let bytes = bounded_body(response).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        Failure::from_action(ClientAction::ReadResponseBody)
            .with("method", method.to_string())
            .with("endpoint", endpoint)
    })?;
    Ok(Status::from(text.trim()))
}

pub(crate) fn content_type_is(response: &reqwest::Response, mime: &str) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(';').next())
        .is_some_and(|h| h.trim().eq_ignore_ascii_case(mime))
}

pub(crate) async fn bounded_body(
    response: reqwest::Response,
) -> Result<Vec<u8>, Failure<ClientAction>> {
    bounded_body_with_limit(response, 4096).await
}

pub(crate) async fn bounded_body_with_limit(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, Failure<ClientAction>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(Failure::wrap(ClientAction::ReadResponseBody))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(Failure::from_action(ClientAction::ValidateResponse));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Read the response body and deserialize it as JSON into a [`Response<T>`].
pub(crate) async fn deserialize_response<T: DeserializeOwned>(
    method: &Method,
    endpoint: &str,
    response: reqwest::Response,
) -> Result<Response<T>, Failure<ClientAction>> {
    let status_code = response.status().as_u16();
    let json = response.text().await.map_err(|e| {
        Failure::new(ClientAction::ReadResponseBody, e)
            .with("method", method.to_string())
            .with("endpoint", endpoint)
            .with("status_code", status_code.to_string())
    })?;
    match serde_json::from_str::<T>(&json) {
        Ok(result) => Ok(Response {
            status_code: Some(status_code),
            result: Some(result),
        }),
        Err(e) => {
            trace!("{json}");
            Err(Failure::new(ClientAction::DeserializeResponse, e)
                .with("method", method.to_string())
                .with("endpoint", endpoint)
                .with("status_code", status_code.to_string()))
        }
    }
}

#[async_trait]
impl QBittorrentClientTrait for QBittorrentClient {
    async fn get_torrents(
        &self,
        filters: FilterOptions,
    ) -> Result<Response<Vec<Torrent>>, Failure<ClientAction>> {
        QBittorrentClient::get_torrents(self, filters).await
    }
    async fn add_torrent(
        &self,
        options: AddTorrentOptions,
        torrent: PathBuf,
    ) -> Result<Response<bool>, Failure<AddTorrentAction>> {
        QBittorrentClient::add_torrent(self, options, torrent).await
    }
    async fn add_torrents(
        &self,
        options: AddTorrentOptions,
        torrents: Vec<PathBuf>,
    ) -> Result<Response<bool>, Failure<AddTorrentAction>> {
        QBittorrentClient::add_torrents(self, options, torrents).await
    }
}

/// Errors returned by [`QBittorrentClient`] request operations
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ClientAction {
    #[error("build request")]
    BuildRequest,
    #[error("send request")]
    SendRequest,
    #[error("read response body")]
    ReadResponseBody,
    #[error("deserialize response")]
    DeserializeResponse,
    #[error("validate response")]
    ValidateResponse,
    #[error("login")]
    Login,
}
