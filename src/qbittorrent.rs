//! Optional out-of-process qBittorrent Web API provider.
pub(crate) mod instances;

use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};

use axum::{
    Router,
    http::{HeaderMap, StatusCode},
};
use futures_util::future::BoxFuture;
use rutis::{Ctx, Plugin};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Semaphore,
    time::timeout,
};

use crate::{
    AppState, Error,
    account::User,
    downloads::{self, DownloadProvider, Instance},
};

pub(crate) struct QBittorrent;

impl Plugin for QBittorrent {
    type Deps = Arc<downloads::Downloads>;

    fn name(&self) -> &str {
        "qbittorrent"
    }

    async fn apply(&self, ctx: &Ctx, _: Self::Deps) -> rutis::Result {
        downloads::install(ctx, Arc::new(QBittorrent))?;
        Ok(())
    }
}

impl DownloadProvider for QBittorrent {
    fn id(&self) -> &'static str {
        "qbittorrent"
    }
    fn name(&self) -> &'static str {
        "qBittorrent"
    }

    fn instances<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        headers: &'a HeaderMap,
    ) -> BoxFuture<'a, Result<Vec<Instance>, Error>> {
        Box::pin(async move {
            let targets = instances::available(state, user, headers).await?;
            if !targets.is_empty() && !adapter_path().is_ok_and(|p| p.is_file()) {
                return Ok(Vec::new());
            }
            Ok(targets)
        })
    }

    fn submit<'a>(
        &'a self,
        state: &'a AppState,
        user: &'a User,
        headers: &'a HeaderMap,
        instance: &'a str,
        magnet: &'a str,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let connection = instances::resolve(state, user, headers, instance).await?;
            dispatch(connection, Operation::Submit { magnet }).await
        })
    }
}

pub(crate) fn routes() -> Router<AppState> {
    instances::routes()
}

async fn test_connection(connection: instances::Connection) -> Result<(), Error> {
    dispatch(connection, Operation::Probe).await
}

fn unavailable() -> Error {
    Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "qbt_adapter_unavailable".into(),
    )
}

fn adapter_path() -> Result<PathBuf, Error> {
    let name = format!("lune-qbittorrent{}", std::env::consts::EXE_SUFFIX);
    Ok(std::env::current_exe()
        .map_err(|_| unavailable())?
        .with_file_name(name))
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Operation<'a> {
    Probe,
    Submit { magnet: &'a str },
}

impl Operation<'_> {
    fn unknown_outcome(self) -> Error {
        match self {
            Self::Probe => unavailable(),
            Self::Submit { .. } => {
                Error(StatusCode::BAD_GATEWAY, "qbt_submission_unconfirmed".into())
            }
        }
    }
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(flatten)]
    operation: Operation<'a>,
    endpoint: &'a str,
    username: &'a str,
    password: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    status: String,
}

async fn dispatch(
    connection: instances::Connection,
    operation: Operation<'_>,
) -> Result<(), Error> {
    // No queue of stale credentials or unbounded subprocesses when a daemon stalls.
    static SLOTS: Semaphore = Semaphore::const_new(16);
    let _permit = SLOTS.try_acquire().map_err(|_| unavailable())?;
    let request = serde_json::to_vec(&Request {
        operation,
        endpoint: &connection.endpoint,
        username: &connection.username,
        password: &connection.password,
    })
    .map_err(|_| unavailable())?;
    let mut child = Command::new(adapter_path()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    let exchange = async {
        let mut input = child.stdin.take().ok_or_else(unavailable)?;
        input
            .write_all(&request)
            .await
            .map_err(|_| operation.unknown_outcome())?;
        drop(input);
        let mut bytes = Vec::new();
        let n = child
            .stdout
            .take()
            .ok_or_else(unavailable)?
            .take(257)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| operation.unknown_outcome())?;
        if n > 256 {
            return Err(operation.unknown_outcome());
        }
        let exit = child
            .wait()
            .await
            .map_err(|_| operation.unknown_outcome())?;
        let reply: Reply =
            serde_json::from_slice(&bytes).map_err(|_| operation.unknown_outcome())?;
        match (operation, exit.code(), reply.status.as_str()) {
            (Operation::Probe, Some(0), "connected")
            | (Operation::Submit { .. }, Some(0), "submitted") => Ok(()),
            (_, Some(1), "login_failed") => {
                Err(Error(StatusCode::BAD_GATEWAY, "qbt_auth_rejected".into()))
            }
            (_, Some(1), "unavailable") => {
                Err(Error(StatusCode::BAD_GATEWAY, "qbt_unreachable".into()))
            }
            (_, Some(1), "timeout") => {
                Err(Error(StatusCode::GATEWAY_TIMEOUT, "qbt_timeout".into()))
            }
            (Operation::Submit { .. }, Some(1), "rejected") => Err(Error(
                StatusCode::BAD_GATEWAY,
                "qbt_submission_rejected".into(),
            )),
            _ => Err(operation.unknown_outcome()),
        }
    };
    timeout(Duration::from_secs(18), exchange)
        .await
        .map_err(|_| match operation {
            Operation::Probe => Error(StatusCode::GATEWAY_TIMEOUT, "qbt_timeout".into()),
            Operation::Submit { .. } => operation.unknown_outcome(),
        })?
}
