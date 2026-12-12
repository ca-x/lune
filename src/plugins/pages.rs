use super::{AppState, Error, User, preferences};
use crate::storage::{self, entities::viewer};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use sea_orm::{EntityTrait, QuerySelect, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    io::Read,
    path::{Path as Directory, PathBuf},
};

pub(crate) const KIND: &str = "plugin_settings";
const LIMIT: usize = 64 * 1024;

#[derive(rust_embed::RustEmbed)]
#[folder = "src/plugins/builtins/"]
struct Builtins;

fn builtin(id: &str, directory: Option<&Directory>) -> Option<String> {
    if !valid_id(id) {
        return None;
    }
    let shared = match id {
        crate::openlist::XIAOYA => crate::openlist::ID,
        crate::cloud_drives::PAN123 => crate::cloud_drives::DROPBOX,
        "douban-image" | "bangumi-data" | "bangumi-image" => "douban-data",
        other => other,
    };
    let path = format!("{shared}/index.html");
    let fallback = Builtins::get(&path)?;
    if let Some(directory) = directory {
        let individual = directory.join(id).join("index.html");
        let file = if id != shared && !individual.exists() {
            directory.join(path)
        } else {
            individual
        };
        let mut html = String::new();
        if file.is_file()
            && let Ok(input) = std::fs::File::open(file)
            && input
                .take((LIMIT + 1) as u64)
                .read_to_string(&mut html)
                .is_ok()
            && html.len() <= LIMIT
            && !html.trim().is_empty()
        {
            return Some(html);
        }
    }
    String::from_utf8(fallback.data.into_owned()).ok()
}

pub(super) async fn attach(
    state: &AppState,
    user: &User,
    mut entries: Vec<super::Entry>,
) -> Result<Vec<super::Entry>, Error> {
    if user.role == "child" {
        return Ok(entries);
    }
    let owner = user.role == "owner";
    let market = state.plugins.market().clone();
    let professional = state.licenses.professional_plugins();
    tokio::task::spawn_blocking(move || {
        let directory = std::env::var_os("LUNE_PLUGIN_PAGES")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        for entry in &mut entries {
            if !valid_id(&entry.id)
                || matches!(
                    entry.id.as_str(),
                    "douban-catalog" | crate::discovery::AI_PLUGIN_ID
                )
                || ((entry.download_manager
                    || matches!(entry.id.as_str(), crate::openlist::XIAOYA | "nas-library"))
                    && !owner)
            {
                continue;
            }
            entry.page = market
                .page(&entry.id, professional)
                .or_else(|| builtin(&entry.id, directory.as_deref()));
        }
        entries
    })
    .await
    .map_err(Error::internal)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(crate) fn valid_backup(id: &str, value: &Value) -> bool {
    valid_id(id)
        && serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= LIMIT)
        && Settings::deserialize(value)
            .is_ok_and(|settings| settings.revision > 0 && settings.revision < 1 << 53)
}

#[derive(Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
enum Command {
    #[serde(rename = "host.info")]
    Info,
    #[serde(rename = "settings.read")]
    Read,
    #[serde(rename = "settings.write")]
    Write {
        revision: u64,
        values: Map<String, Value>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    expected_user: String,
    command: Command,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    revision: u64,
    values: Map<String, Value>,
}

impl Settings {
    fn replace(&mut self, revision: u64, values: Map<String, Value>) -> Result<(), Error> {
        if self.revision != revision {
            return Err(Error(
                StatusCode::CONFLICT,
                "Plugin settings changed".into(),
            ));
        }
        self.revision = revision
            .checked_add(1)
            .filter(|next| *next < 1 << 53)
            .ok_or_else(|| Error::bad("Invalid revision"))?;
        self.values = values;
        Ok(())
    }
}

async fn invoke(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Json<Value>, Error> {
    if request.expected_user != user.username {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    if user.role == "child" || !valid_id(&id) {
        return Err(Error::forbidden());
    }
    let entries = state.plugins.entries(&state.config().await?, &user)?;
    let installed = crate::plugin_market::module(&state, &id).is_some();
    if !(installed || entries.iter().any(|entry| entry.id == id))
        || id == crate::account::parental::PLUGIN_ID && user.role != "owner"
    {
        return Err(Error::forbidden());
    }
    let tx = state.db.begin().await?;
    let viewer = viewer::Entity::find_by_id(&user.username)
        .lock_exclusive()
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    if viewer.banned || !preferences::enabled(&tx, &user.username, &id).await? {
        return Err(Error::forbidden());
    }
    crate::account::lock_live_session(&tx, &user.username, &headers).await?;
    if matches!(request.command, Command::Info) {
        tx.commit().await?;
        return Ok(Json(
            json!({"api":1,"version":env!("CARGO_PKG_VERSION"),"plugin":id}),
        ));
    }
    let mut settings: Settings = storage::item(&tx, &user.username, KIND, &id)
        .await?
        .map(serde_json::from_value)
        .transpose()
        .map_err(Error::internal)?
        .unwrap_or_default();
    if let Command::Write { revision, values } = request.command {
        settings.replace(revision, values)?;
        storage::put(
            &tx,
            &user.username,
            KIND,
            &id,
            serde_json::to_value(&settings).map_err(Error::internal)?,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(json!(settings)))
}

async fn admin_page(
    Extension(user): Extension<User>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    if user.role != "owner"
        || !matches!(
            id.as_str(),
            "douban-catalog" | crate::discovery::AI_PLUGIN_ID
        )
    {
        return Err(Error::forbidden());
    }
    let page = tokio::task::spawn_blocking(move || {
        let directory = std::env::var_os("LUNE_PLUGIN_PAGES")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        builtin(&id, directory.as_deref())
    })
    .await
    .map_err(Error::internal)?;
    Ok(Json(json!({"page":page})))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/{id}/admin-page", get(admin_page))
        .route("/api/plugins/{id}/host/v1", post(invoke))
        .layer(DefaultBodyLimit::max(LIMIT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_page_can_upgrade_and_roll_back_without_rebuilding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let page = root.join("smart-source/index.html");
        std::fs::create_dir(root.join("smart-source")).unwrap();
        let original = builtin("smart-source", None).unwrap();
        for html in ["<h1>v1</h1>", "<h1>v2</h1>"] {
            std::fs::write(&page, html).unwrap();
            assert_eq!(builtin("smart-source", Some(root)).as_deref(), Some(html));
        }
        assert!(builtin("../smart-source", Some(root)).is_none());
        for bytes in [vec![0xff], vec![b'x'; LIMIT + 1], vec![]] {
            std::fs::write(&page, bytes).unwrap();
            assert_eq!(builtin("smart-source", Some(root)).unwrap(), original);
        }
        std::fs::remove_file(page).unwrap();
        assert_eq!(builtin("smart-source", Some(root)).unwrap(), original);
    }

    #[test]
    fn shared_pages_can_be_overridden_individually() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for id in ["douban-data", "bangumi-image", "unknown"] {
            std::fs::create_dir(root.join(id)).unwrap();
            std::fs::write(root.join(id).join("index.html"), id).unwrap();
        }
        assert_eq!(
            builtin("bangumi-data", Some(root)).as_deref(),
            Some("douban-data")
        );
        assert_eq!(
            builtin("bangumi-image", Some(root)).as_deref(),
            Some("bangumi-image")
        );
        assert!(builtin("unknown", Some(root)).is_none());
    }

    #[test]
    fn stale_writer_cannot_replace_newer_settings() {
        let mut settings = Settings::default();
        let values = Map::from_iter([("enabled".into(), Value::Bool(true))]);
        assert!(settings.replace(0, values.clone()).is_ok());
        assert!(matches!(
            settings.replace(0, Map::new()),
            Err(Error(StatusCode::CONFLICT, _))
        ));
        assert_eq!(settings.values, values);
        assert_eq!(settings.revision, 1);
    }

    #[test]
    fn command_cannot_select_a_principal_or_arbitrary_resource() {
        for command in [
            json!({"method":"settings.write","revision":0,"values":{},"plugin":"other"}),
            json!({"method":"settings.write","revision":0,"values":{},"username":"other"}),
            json!({"method":"http.fetch"}),
        ] {
            assert!(serde_json::from_value::<Command>(command).is_err());
        }
    }
}
