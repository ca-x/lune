// Modified by the Lune project, 2026-12-02. See ../../../README.md.
//! Lune extension for a single magnet submission via the qBittorrent Web API.

use crate::client::{bounded_body, bounded_body_with_limit, content_type_is};
use crate::{QBittorrentClient, Status};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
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

#[derive(Serialize)]
pub struct Directory {
    root: String,
    directories: Vec<String>,
    next: bool,
}

#[derive(Deserialize)]
struct Folder {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

fn component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 512
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

fn destination(root: &str, relative: &str) -> Result<String, MagnetError> {
    if relative.is_empty() {
        return Ok(root.to_owned());
    }
    if relative.len() > 2048 || !relative.split('/').all(component) {
        return Err(MagnetError::Rejected);
    }
    Ok(format!("{}/{relative}", root.trim_end_matches('/')))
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
    pub async fn add_magnet(
        &self,
        magnet: &str,
        directory: Option<&str>,
    ) -> Result<(), MagnetError> {
        self.authenticate().await?;
        let path = if let Some(relative) = directory {
            let path = timeout(Duration::from_secs(6), async {
                let root = self.default_root().await?.ok_or(MagnetError::Rejected)?;
                let path = destination(&root, relative)?;
                if self.folders(&path).await?.is_none() {
                    return Err(MagnetError::Rejected);
                }
                Ok(path)
            })
            .await
            .map_err(|_| MagnetError::Timeout)??;
            Some(path)
        } else {
            None
        };
        timeout(
            Duration::from_secs(10),
            self.send_magnet(magnet, path.as_deref()),
        )
        .await
        .map_err(|_| MagnetError::Unconfirmed)?
    }

    async fn default_root(&self) -> Result<Option<String>, MagnetError> {
        let reply = self
            .request(Method::GET, "/app/defaultSavePath", ())
            .await
            .map_err(|_| MagnetError::Connection)?;
        if reply.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if reply.status() != StatusCode::OK || !content_type_is(&reply, "text/plain") {
            return Err(MagnetError::Connection);
        }
        let root = String::from_utf8(
            bounded_body(reply)
                .await
                .map_err(|_| MagnetError::Connection)?,
        )
        .map_err(|_| MagnetError::Connection)?;
        let root = root.trim_end_matches(['\r', '\n']).replace('\\', "/");
        if root.len() > 2048
            || root.chars().any(char::is_control)
            || !(root.starts_with('/') || root.as_bytes().get(1..3) == Some(b":/"))
        {
            return Err(MagnetError::Connection);
        }
        Ok(Some(root))
    }

    async fn folders(&self, path: &str) -> Result<Option<Vec<String>>, MagnetError> {
        let reply = self
            .request(
                Method::GET,
                "/app/getDirectoryContent",
                [
                    ("dirPath", path),
                    ("mode", "dirs"),
                    ("withMetadata", "true"),
                ],
            )
            .await
            .map_err(|_| MagnetError::Connection)?;
        if reply.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if reply.status() != StatusCode::OK || !content_type_is(&reply, "application/json") {
            return Err(MagnetError::Connection);
        }
        let body = bounded_body_with_limit(reply, 512 * 1024)
            .await
            .map_err(|_| MagnetError::Connection)?;
        let data: Vec<Folder> =
            serde_json::from_slice(&body).map_err(|_| MagnetError::Connection)?;
        let mut names: Vec<_> = data
            .into_iter()
            .filter(|entry| entry.kind == "dir" && component(&entry.name))
            .map(|entry| entry.name)
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(Some(names))
    }

    pub async fn directories(
        &self,
        relative: &str,
        page: usize,
    ) -> Result<Option<Directory>, MagnetError> {
        self.authenticate().await?;
        let offset = page
            .checked_sub(1)
            .filter(|&page| page < 10000)
            .ok_or(MagnetError::Rejected)?
            * 60;
        timeout(Duration::from_secs(8), async {
            let Some(root) = self.default_root().await? else {
                return Ok(None);
            };
            let path = destination(&root, relative)?;
            let Some(entries) = self.folders(&path).await? else {
                return if relative.is_empty() {
                    Ok(None)
                } else {
                    Err(MagnetError::Rejected)
                };
            };
            let next = entries.len() > offset + 60;
            Ok(Some(Directory {
                root,
                directories: entries.into_iter().skip(offset).take(60).collect(),
                next,
            }))
        })
        .await
        .map_err(|_| MagnetError::Timeout)?
    }

    async fn send_magnet(&self, magnet: &str, path: Option<&str>) -> Result<(), MagnetError> {
        let mut fields = vec![("urls", magnet)];
        if let Some(path) = path {
            fields.extend([("savepath", path), ("autoTMM", "false")]);
        }
        let response = self
            .request(Method::POST, "/torrents/add", fields)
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
