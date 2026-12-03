//! Private profile fields use separate library keys so concurrent edits to different fields compose.
use super::{Reply, User, credentials, login_name};
use crate::{
    AppState, Error,
    storage::{
        self,
        entities::{entry, viewer},
    },
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State, rejection::BytesRejection},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, TransactionTrait,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Cursor};
use tokio::sync::Semaphore;

const KIND: &str = "profile";
const PROVIDER_NAME_CONFLICT: &str = "provider_name_conflict";
const FILE_LIMIT: usize = 1024 * 1024;
const INPUT_SIDE: u32 = 1024;
const OUTPUT_SIDE: u32 = 160;
const STORED_LIMIT: usize = 128 * 1024;
const INVALID_IMAGE: &str = "请选择完整的 PNG 或 JPEG 图片，最长边不超过 1024 像素";
static IMAGE_WORKERS: Semaphore = Semaphore::const_new(2);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/user/profile", get(read).patch(nickname))
        .route("/api/user/profile/username", put(login_name::change))
        .route(
            "/api/user/profile/avatar",
            put(upload)
                .delete(remove_avatar)
                .layer(DefaultBodyLimit::max(FILE_LIMIT)),
        )
}

pub(super) fn check_account(headers: &HeaderMap, user: &User) -> Result<(), Error> {
    if let Some(expected) = headers.get("x-lune-account")
        && expected != &super::digest(&user.username)
    {
        return Err(Error(StatusCode::CONFLICT, "登录用户已切换".into()));
    }
    Ok(())
}

async fn read(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Reply {
    let tx = super::read_snapshot(&s.db).await?;
    let viewer = viewer::Entity::find_by_id(&user.username)
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let profile = storage::items(&tx, &user.username, KIND).await?;
    let setup = credentials::can_initialize(&tx, &user, &headers).await?;
    let reconnect = !setup
        && user.role != "owner"
        && user.username.starts_with("ext-")
        && credentials::unconfirmed_provider(&tx, &user.username).await?;
    let can_rename = !matches!(user.role, "owner" | "child")
        && viewer.name_change != viewer::NameChange::SelfService;
    let provider_name_conflict = can_rename
        && viewer.login_name.is_none()
        && profile.get(PROVIDER_NAME_CONFLICT) == Some(&Value::Bool(true));
    let suggestions = if provider_name_conflict {
        login_name::suggestions(&tx).await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    Ok(Json(json!({
        "username": user.username,
        "loginName": viewer.login_name(),
            "canRename": can_rename,
        "providerNameConflict": provider_name_conflict,
        "usernameSuggestions": suggestions,
        "accountKey": super::digest(&user.username),
        "nickname": profile.get("nickname").and_then(Value::as_str).filter(|name| !name.is_empty()),
        "avatar": profile.get("avatar"),
        "canSetPassword": setup,
        "reconnectProvider": reconnect,
    })))
}

pub(super) async fn flag_provider_name_conflict(
    tx: &DatabaseTransaction,
    account: &str,
) -> Result<bool, sea_orm::DbErr> {
    if storage::item(tx, account, KIND, PROVIDER_NAME_CONFLICT)
        .await?
        .is_some()
    {
        return Ok(false);
    }
    storage::put(tx, account, KIND, PROVIDER_NAME_CONFLICT, json!(true)).await?;
    Ok(true)
}

pub(super) async fn seed_provider_nickname(
    tx: &DatabaseTransaction,
    account: &str,
    candidate: &str,
) -> Result<(), sea_orm::DbErr> {
    if let Ok(name) = clean_name(candidate)
        && !name.is_empty()
        && storage::item(tx, account, KIND, "nickname")
            .await?
            .is_none()
    {
        storage::put(tx, account, KIND, "nickname", json!(name)).await?;
    }
    Ok(())
}

pub(super) async fn nicknames(
    tx: &DatabaseTransaction,
) -> Result<HashMap<String, String>, sea_orm::DbErr> {
    Ok(entry::Entity::find()
        .select_only()
        .column(entry::Column::Username)
        .column(entry::Column::Value)
        .filter(entry::Column::Kind.eq(KIND))
        .filter(entry::Column::Key.eq("nickname"))
        .into_tuple::<(String, Value)>()
        .all(tx)
        .await?
        .into_iter()
        .filter_map(|(user, value)| {
            value
                .as_str()
                .filter(|name| !name.is_empty())
                .map(|name| (user, name.to_owned()))
        })
        .collect())
}

async fn save(
    s: AppState,
    user: User,
    headers: HeaderMap,
    field: &str,
    value: Option<Value>,
) -> Reply {
    check_account(&headers, &user)?;
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    // A rotation, ban or deletion may have completed while an uploaded image was decoding.
    super::credentials::lock_live_session(&tx, &user.username, &headers).await?;
    match value {
        Some(value) => storage::put(&tx, &user.username, KIND, field, value).await?,
        None => storage::remove(&tx, &user.username, KIND, Some(field)).await?,
    }
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    nickname: String,
}
pub(super) fn clean_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.chars().count() > 40
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::bad("昵称最多 40 个字符，不能包含控制字符"));
    }
    Ok(name)
}
async fn nickname(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(edit): Json<Edit>,
) -> Reply {
    let name = clean_name(&edit.nickname)?;
    // An empty value records the user's choice to display their login name.
    save(s, user, headers, "nickname", Some(json!(name))).await
}
async fn remove_avatar(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Reply {
    save(s, user, headers, "avatar", None).await
}

fn normalize(bytes: &[u8], max_side: u32) -> Result<String, Error> {
    let invalid = || Error::bad(INVALID_IMAGE);
    let format = match image::guess_format(bytes) {
        Ok(ImageFormat::Png) if bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82") => ImageFormat::Png,
        Ok(ImageFormat::Jpeg) if bytes.ends_with(&[0xff, 0xd9]) => ImageFormat::Jpeg,
        _ => return Err(invalid()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| invalid())?;
    let image = if image.width() > OUTPUT_SIDE || image.height() > OUTPUT_SIDE {
        image.thumbnail(OUTPUT_SIDE, OUTPUT_SIDE)
    } else {
        image
    };
    let mut out = Cursor::new(Vec::new());
    image
        .to_rgba8()
        .write_to(&mut out, ImageFormat::Png)
        .map_err(Error::internal)?;
    Ok(STANDARD.encode(out.into_inner()))
}
async fn upload(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Reply {
    check_account(&headers, &user)?;
    let bytes = bytes.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Error(e.status(), "头像文件最多 1 MiB".into())
        } else {
            Error::bad(INVALID_IMAGE)
        }
    })?;
    let permit = IMAGE_WORKERS.try_acquire().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "图片处理中，请稍后重试".into(),
        )
    })?;
    let avatar = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        normalize(&bytes, INPUT_SIDE)
    })
    .await
    .map_err(Error::internal)??;
    save(s, user, headers, "avatar", Some(json!(avatar))).await
}

/// Restores run this before acquiring database locks. Apply the same pixel-only storage contract.
pub(super) fn normalize_backup(entries: &mut [entry::Model]) -> Result<(), Error> {
    for item in entries.iter_mut().filter(|item| item.kind == KIND) {
        if item.key == PROVIDER_NAME_CONFLICT && item.value == true {
            continue;
        }
        let input = item
            .value
            .as_str()
            .ok_or_else(|| Error::bad("用户记录无效"))?;
        item.value = match item.key.as_str() {
            "nickname" => json!(clean_name(input)?),
            "avatar" if input.len() <= STORED_LIMIT.div_ceil(3) * 4 => {
                let bytes = STANDARD
                    .decode(input)
                    .map_err(|_| Error::bad(INVALID_IMAGE))?;
                json!(normalize(&bytes, OUTPUT_SIDE)?)
            }
            _ => return Err(Error::bad("用户记录无效")),
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn raster(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        ImageBuffer::from_pixel(width, height, Rgb([17u8, 27, 83]))
            .write_to(&mut file, format)
            .unwrap();
        file.into_inner()
    }

    #[test]
    fn avatars_are_bounded_pixels_in_portable_backups() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let input = raster(800, 400, format);
            let output = normalize(&input, INPUT_SIDE).unwrap();
            let decoded = STANDARD.decode(&output).unwrap();
            assert_eq!(image::guess_format(&decoded).unwrap(), ImageFormat::Png);
            assert_eq!(
                ImageReader::new(Cursor::new(&decoded))
                    .with_guessed_format()
                    .unwrap()
                    .into_dimensions()
                    .unwrap(),
                (160, 80)
            );
            assert!(normalize(&input[..input.len() / 2], INPUT_SIDE).is_err());
            let mut item = entry::Model {
                username: "viewer".into(),
                kind: KIND.into(),
                key: "avatar".into(),
                value: json!(output),
            };
            normalize_backup(std::slice::from_mut(&mut item)).unwrap();
            assert_eq!(item.value, output);
            for invalid in [
                json!("https://example.com/avatar"),
                json!(STANDARD.encode(b"<svg/>")),
                json!({"url":"extension"}),
            ] {
                item.value = invalid;
                assert!(normalize_backup(std::slice::from_mut(&mut item)).is_err());
            }
        }
        assert!(normalize(&raster(INPUT_SIDE + 1, 1, ImageFormat::Png), INPUT_SIDE).is_err());
    }
}
