// Modified by the Lune project, 2026-12-02. See ../../../README.md.
//! Lune extension for a single magnet submission via the qBittorrent Web API.

use crate::client::{bounded_body, content_type_is};
use crate::{QBittorrentClient, Status};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::timeout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MagnetError {
    Connection,
    Login,
    Timeout,
    Rejected,
    Unconfirmed,
}

#[derive(Deserialize)]
struct AddResult {
    success_count: u32,
    failure_count: u32,
    pending_count: u32,
}

impl QBittorrentClient {
    async fn authenticate(&self) -> Result<(), MagnetError> {
        match timeout(Duration::from_secs(5), self.login()).await {
            Ok(Ok(Status::Success)) => Ok(()),
            Ok(Ok(Status::Failure)) => Err(MagnetError::Login),
            Ok(_) => Err(MagnetError::Connection),
            Err(_) => Err(MagnetError::Timeout),
        }
    }

    /// Validate the session using the Web API version endpoint. Only a status leaves this client.
    pub async fn check_connection(&self) -> Result<(), MagnetError> {
        self.authenticate().await?;
        let probe = async {
            let response = self
                .request(Method::GET, "/app/webapiVersion", ())
                .await
                .map_err(|_| MagnetError::Connection)?;
            if matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                return Err(MagnetError::Login);
            }
            if response.status() != StatusCode::OK || !content_type_is(&response, "text/plain") {
                return Err(MagnetError::Connection);
            }
            let bytes = bounded_body(response)
                .await
                .map_err(|_| MagnetError::Connection)?;
            let version = std::str::from_utf8(&bytes)
                .map_err(|_| MagnetError::Connection)?
                .trim();
            if (2..=4).contains(&version.split('.').count())
                && version
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            {
                Ok(())
            } else {
                Err(MagnetError::Connection)
            }
        };
        timeout(Duration::from_secs(5), probe)
            .await
            .map_err(|_| MagnetError::Timeout)?
    }

    /// Authenticate, then submit exactly once. A lost acknowledgement leaves the outcome unknown.
    pub async fn add_magnet(&self, magnet: &str) -> Result<(), MagnetError> {
        self.authenticate().await?;
        timeout(Duration::from_secs(10), self.send_magnet(magnet))
            .await
            .map_err(|_| MagnetError::Unconfirmed)?
    }

    async fn send_magnet(&self, magnet: &str) -> Result<(), MagnetError> {
        let response = self
            .request(Method::POST, "/torrents/add", [("urls", magnet)])
            .await
            .map_err(|_| MagnetError::Unconfirmed)?;
        let status = response.status();
        if status.is_client_error() {
            return Err(MagnetError::Rejected);
        }
        if !matches!(status, StatusCode::OK | StatusCode::ACCEPTED) {
            return Err(MagnetError::Unconfirmed);
        }
        let json = content_type_is(&response, "application/json");
        let text = content_type_is(&response, "text/plain");
        let bytes = bounded_body(response)
            .await
            .map_err(|_| MagnetError::Unconfirmed)?;
        if text && status == StatusCode::OK {
            return match std::str::from_utf8(&bytes).map(str::trim) {
                Ok("Ok.") => Ok(()),
                Ok("Fails.") => Err(MagnetError::Rejected),
                _ => Err(MagnetError::Unconfirmed),
            };
        }
        // Since 5.2 qBittorrent reports per-request counts for accepted magnets.
        if json && let Ok(result) = serde_json::from_slice::<AddResult>(&bytes) {
            return match (
                result.success_count,
                result.pending_count,
                result.failure_count,
            ) {
                (1, 0, 0) | (0, 1, 0) => Ok(()),
                (0, 0, 1) => Err(MagnetError::Rejected),
                _ => Err(MagnetError::Unconfirmed),
            };
        }
        Err(MagnetError::Unconfirmed)
    }
}
