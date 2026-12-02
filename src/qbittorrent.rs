//! Optional out-of-process qBittorrent Web API provider.
pub(crate) mod instances;

use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use futures_util::future::BoxFuture;
use rutis::{Ctx, Plugin};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Semaphore,
    time::timeout,
};

use crate::{
    AppState, Error,
    account::User,
    downloads::{self, Attempt, Delivery, DownloadProvider, Instance, Origin},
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
        delivery: Delivery<'a>,
    ) -> BoxFuture<'a, Result<Attempt, Error>> {
        Box::pin(async move {
            if delivery.directory.is_some() && user.username != state.owner {
                return Err(Error::forbidden());
            }
            let (instance, connection) =
                instances::resolve(state, user, headers, delivery.origin, delivery.instance)
                    .await?;
            Ok(Attempt {
                instance,
                result: dispatch(
                    connection,
                    Operation::Submit {
                        magnet: delivery.magnet,
                        directory: delivery.directory,
                    },
                )
                .await
                .map(|_| ()),
            })
        })
    }
}

pub(crate) fn routes() -> Router<AppState> {
    instances::routes().route("/api/downloads/qbittorrent/directories", get(directories))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryScope {
    expected_user: String,
    instance: String,
    #[serde(default)]
    path: String,
    page: Option<usize>,
}

async fn directories(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(scope): Query<DirectoryScope>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    if user.username != scope.expected_user {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    if user.username != state.owner {
        return Err(Error::forbidden());
    }
    let page = scope.page.unwrap_or(1);
    if scope.path.len() > 2048 || !(1..=10000).contains(&page) {
        return Err(Error::bad("Invalid directory page"));
    }
    let (name, connection) =
        instances::resolve(&state, &user, &headers, Origin::Direct, &scope.instance).await?;
    let reply = dispatch(
        connection.clone(),
        Operation::Directories {
            directory: &scope.path,
            page,
        },
    )
    .await?;
    if (name, connection)
        != instances::resolve(&state, &user, &headers, Origin::Direct, &scope.instance).await?
    {
        return Err(Error(
            StatusCode::NOT_FOUND,
            "Download instance changed".into(),
        ));
    }
    Ok(Json(
        reply
            .directories
            .unwrap_or_else(|| json!({"supported":false})),
    ))
}

async fn test_connection(connection: instances::Connection) -> Result<(), Error> {
    dispatch(connection, Operation::Probe).await.map(|_| ())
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
    Submit {
        magnet: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        directory: Option<&'a str>,
    },
    Directories {
        directory: &'a str,
        page: usize,
    },
}

impl Operation<'_> {
    fn unknown_outcome(self) -> Error {
        match self {
            Self::Probe | Self::Directories { .. } => unavailable(),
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
    directories: Option<Value>,
}

async fn dispatch(
    connection: instances::Connection,
    operation: Operation<'_>,
) -> Result<Reply, Error> {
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
        let max = if matches!(operation, Operation::Directories { .. }) {
            65536
        } else {
            256
        };
        let n = child
            .stdout
            .take()
            .ok_or_else(unavailable)?
            .take(max + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| operation.unknown_outcome())?;
        if n as u64 > max {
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
            | (Operation::Submit { .. }, Some(0), "submitted")
            | (Operation::Directories { .. }, Some(0), "listed")
            | (Operation::Directories { .. }, Some(1), "invalid") => Ok(reply),
            (_, Some(1), "login_failed") => {
                Err(Error(StatusCode::BAD_GATEWAY, "qbt_auth_rejected".into()))
            }
            (_, Some(1), "unavailable") => {
                Err(Error(StatusCode::BAD_GATEWAY, "qbt_unreachable".into()))
            }
            (_, Some(1), "timeout") => {
                Err(Error(StatusCode::GATEWAY_TIMEOUT, "qbt_timeout".into()))
            }
            (Operation::Submit { .. } | Operation::Directories { .. }, Some(1), "rejected") => Err(
                Error(StatusCode::BAD_GATEWAY, "qbt_submission_rejected".into()),
            ),
            _ => Err(operation.unknown_outcome()),
        }
    };
    timeout(
        Duration::from_secs(
            if matches!(
                operation,
                Operation::Submit {
                    directory: Some(_),
                    ..
                }
            ) {
                23
            } else {
                18
            },
        ),
        exchange,
    )
    .await
    .map_err(|_| match operation {
        Operation::Probe | Operation::Directories { .. } => {
            Error(StatusCode::GATEWAY_TIMEOUT, "qbt_timeout".into())
        }
        Operation::Submit { .. } => operation.unknown_outcome(),
    })?
}
