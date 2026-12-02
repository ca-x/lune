// SPDX-License-Identifier: AGPL-3.0-only
use std::{
    io::{self, Read, Write},
    process::ExitCode,
    sync::mpsc,
    thread,
    time::Duration,
};

use qbittorrent_api::{
    QBittorrentClientFactory, QBittorrentClientOptions,
    add_magnet::{Directory, MagnetError},
};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Probe,
    Submit,
    Directories,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: Operation,
    endpoint: String,
    username: String,
    password: String,
    magnet: Option<String>,
    directory: Option<String>,
    page: Option<usize>,
}

#[derive(Serialize)]
struct Reply {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    directories: Option<Directory>,
}

impl Reply {
    fn status(status: &'static str) -> Self {
        Self {
            status,
            directories: None,
        }
    }
}

fn valid_magnet(raw: &str) -> bool {
    if raw.len() > 8192 || raw.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    url.scheme() == "magnet"
        && url.path().is_empty()
        && !url.has_host()
        && url.query_pairs().any(|(key, value)| {
            if key != "xt" {
                return false;
            }
            let value = value.to_ascii_lowercase();
            if let Some(hash) = value.strip_prefix("urn:btih:") {
                return (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                    || (hash.len() == 32
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)));
            }
            value
                .strip_prefix("urn:btmh:1220")
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}

fn read_request() -> Option<Request> {
    const MAX_INPUT: u64 = 128 * 1024;
    // A detached reader allows the process to exit on deadline even if stdin stays open.
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut input = Vec::new();
        if matches!(io::stdin().lock().take(MAX_INPUT + 1).read_to_end(&mut input), Ok(n) if n as u64 <= MAX_INPUT)
        {
            let _ = tx.send(serde_json::from_slice(&input).ok());
        }
    });
    rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
}

async fn run() -> Reply {
    let Some(request) = read_request() else {
        return Reply::status("invalid");
    };
    let Ok(url) = Url::parse(&request.endpoint) else {
        return Reply::status("invalid");
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Reply::status("invalid");
    }
    let client = QBittorrentClientFactory {
        options: QBittorrentClientOptions {
            host: url
                .as_str()
                .strip_suffix('/')
                .unwrap_or(url.as_str())
                .to_owned(),
            username: request.username,
            password: request.password,
            ..Default::default()
        },
    }
    .create();
    let result = match (request.operation, request.magnet) {
        (Operation::Probe, None) if request.directory.is_none() && request.page.is_none() => client
            .check_connection()
            .await
            .map(|()| Reply::status("connected")),
        (Operation::Submit, Some(magnet)) if valid_magnet(&magnet) => client
            .add_magnet(&magnet, request.directory.as_deref())
            .await
            .map(|()| Reply::status("submitted")),
        (Operation::Directories, None) => client
            .directories(
                request.directory.as_deref().unwrap_or_default(),
                request.page.unwrap_or(1),
            )
            .await
            .map(|directories| Reply {
                status: "listed",
                directories,
            }),
        _ => return Reply::status("invalid"),
    };
    match result {
        Ok(status) => status,
        Err(MagnetError::Connection) => Reply::status("unavailable"),
        Err(MagnetError::Timeout) => Reply::status("timeout"),
        Err(MagnetError::Login) => Reply::status("login_failed"),
        Err(MagnetError::Rejected) => Reply::status("rejected"),
        Err(MagnetError::Unconfirmed) => Reply::status("unconfirmed"),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let reply = run().await;
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &reply).is_ok()
        && out.flush().is_ok()
        && matches!(reply.status, "connected" | "submitted" | "listed")
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
