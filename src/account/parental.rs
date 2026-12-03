//! Local child accounts are governed by the site owner's opt-in.

mod backup;
mod playback;
#[cfg(test)]
mod tests;

pub(super) use backup::Archive;
pub(crate) use playback::remaining_for_media;

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, put},
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction,
    DbBackend, EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use super::{User, hash_secret, kdf_error, validate_name, validate_secret};
use crate::{
    AppState, Error,
    plugins::{ViewerCheck, preferences},
    storage::{
        self,
        entities::{session, viewer},
        parental::{profile, watch},
    },
};

pub(crate) const PLUGIN_ID: &str = "parental-control";
pub(super) const COOKIE_PREFIX: &str = "c.";
// Adult login, federation and backup restore all check this reserved shadow credential.
pub(super) const CHILD_VIEWER: &str = "lune:managed-child";
pub(crate) const SEARCH_DENIED: &str = "这个关键词暂时不能搜索";
pub(crate) const QUOTA_EXHAUSTED: &str = "今天的观看时间用完了";

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/parental-control/children", get(children).post(create))
        .route(
            "/api/parental-control/children/{username}",
            put(edit).delete(remove),
        )
        .route("/api/parental-control/time", get(playback::time))
        .route(
            "/api/parental-control/playback",
            axum::routing::post(playback::update),
        )
}

pub(super) fn public_routes() -> Router<AppState> {
    Router::new().route(
        "/api/parental-control/login",
        get(login_options).post(login),
    )
}

// Keep capabilities explicit so a new adult-only route cannot become part of the child app.
pub(super) fn allows(path: &str) -> bool {
    matches!(
        path,
        "/api/sources"
            | "/api/source-browser/sites"
            | "/api/source-browser/categories"
            | "/api/source-browser/list"
            | "/api/source-browser/search"
            | "/api/detail"
            | "/api/search"
            | "/api/search/one"
            | "/api/search/ws"
            | "/api/search/suggestions"
            | "/api/search/resources"
            | "/api/searchhistory"
            | "/api/favorites"
            | "/api/playrecords"
            | "/api/episode-skip-config"
            | "/api/parental-control/time"
            | "/api/parental-control/playback"
    ) || path.starts_with("/api/media/relay/")
}

pub(super) async fn enabled(db: &impl ConnectionTrait, owner: &str) -> Result<bool, Error> {
    Ok(preferences::enabled(db, owner, PLUGIN_ID).await?)
}

async fn login_options(State(state): State<AppState>) -> Result<Json<Value>, Error> {
    let tx = super::read_snapshot(&state.db).await?;
    let enabled = enabled(&tx, &state.owner).await?;
    let names = if enabled {
        profile::Entity::find()
            .select_only()
            .column(profile::Column::SelectionId)
            .column(profile::Column::DisplayName)
            .order_by_asc(profile::Column::DisplayName)
            .into_tuple::<(String, String)>()
            .all(&tx)
            .await?
    } else {
        vec![]
    };
    tx.commit().await?;
    let children = names
        .into_iter()
        .map(|(id, name)| json!({"id":id,"displayName":name}))
        .collect::<Vec<_>>();
    Ok(Json(json!({"enabled": enabled, "children": children})))
}

async fn lock_site(tx: &DatabaseTransaction, owner: &str) -> Result<(), Error> {
    if tx.get_database_backend() == DbBackend::Postgres {
        viewer::Entity::find_by_id(owner)
            .lock_shared()
            .one(tx)
            .await?
            .ok_or_else(Error::forbidden)?;
    } else {
        // SQLite WAL cannot promote a read snapshot after another process commits a write.
        tx.execute_unprepared("UPDATE viewers SET created=created WHERE 0")
            .await?;
    }
    Ok(())
}

async fn require_enabled(db: &impl ConnectionTrait, owner: &str) -> Result<(), Error> {
    if enabled(db, owner).await? {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}

fn owner(user: &User, check: &ViewerCheck) -> Result<(), Error> {
    check.verify(user)?;
    if user.role == "owner" {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}

async fn owner_write(
    state: &AppState,
    user: &User,
    headers: &HeaderMap,
) -> Result<DatabaseTransaction, Error> {
    let tx = state.db.begin().await?;
    lock_site(&tx, &state.owner).await?;
    super::lock_live_session(&tx, &user.username, headers).await?;
    require_enabled(&tx, &state.owner).await?;
    Ok(tx)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChildLogin {
    profile_id: String,
    #[serde(rename = "password")]
    secret: String,
}

async fn login(
    State(state): State<AppState>,
    Json(input): Json<ChildLogin>,
) -> Result<Response, Error> {
    if !super::valid_login_fields(&input.profile_id, &input.secret)
        || !enabled(&state.db, &state.owner).await?
    {
        return Err(Error::unauthorized());
    }
    let profile = profile::Entity::find()
        .filter(profile::Column::SelectionId.eq(&input.profile_id))
        .one(&state.db)
        .await?
        .ok_or_else(Error::unauthorized)?;
    if !super::verify(input.secret, profile.hash.clone())
        .await
        .map_err(kdf_error)?
    {
        return Err(Error::unauthorized());
    }
    let tx = state.db.begin().await?;
    lock_site(&tx, &state.owner).await?;
    if !enabled(&tx, &state.owner).await? {
        return Err(Error::unauthorized());
    }
    let name = &profile.username;
    storage::lock_viewer(&tx, name).await?;
    let current = viewer::Entity::find_by_id(name).one(&tx).await?;
    let unchanged = profile::Entity::find_by_id(name)
        .filter(profile::Column::Hash.eq(profile.hash))
        .filter(profile::Column::SelectionId.eq(input.profile_id))
        .one(&tx)
        .await?
        .is_some();
    if !unchanged || current.is_none_or(|row| row.banned || row.hash != CHILD_VIEWER) {
        return Err(Error::unauthorized());
    }
    let token = super::issue_session(&tx, name, COOKIE_PREFIX).await?;
    tx.commit().await?;
    super::with_cookie(json!({"ok":true}), &token, super::SESSION_SECONDS)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    display_name: String,
    daily_minutes: i32,
    blocked_keywords: Vec<String>,
}

impl Rules {
    fn validate(mut self) -> Result<Self, Error> {
        self.display_name = self.display_name.trim().to_owned();
        if self.display_name.is_empty()
            || self.display_name.chars().count() > 40
            || self.display_name.chars().any(char::is_control)
        {
            return Err(Error::bad("昵称需要 1 到 40 个字符"));
        }
        if !(0..=1440).contains(&self.daily_minutes) {
            return Err(Error::bad("每日观看时长需要在 0 到 1440 分钟之间"));
        }
        if self.blocked_keywords.len() > 80
            || self
                .blocked_keywords
                .iter()
                .any(|word| word.chars().count() > 80)
        {
            return Err(Error::bad("最多设置 80 个关键词，每个不超过 80 个字符"));
        }
        let mut seen = std::collections::HashSet::new();
        self.blocked_keywords = self
            .blocked_keywords
            .into_iter()
            .filter_map(|word| {
                let word = word.trim();
                let normalized = normalized(word);
                (!normalized.is_empty() && seen.insert(normalized)).then(|| word.to_owned())
            })
            .collect();
        Ok(self)
    }

    fn apply(self, model: &mut profile::ActiveModel) {
        model.display_name = Set(self.display_name);
        model.daily_minutes = Set(self.daily_minutes);
        model.blocked_keywords = Set(json!(self.blocked_keywords));
    }
}

fn normalized(input: &str) -> String {
    let input: String = input.nfkc().flat_map(char::to_lowercase).filter(|c| {
        !c.is_whitespace() && !c.is_control() && !matches!(c,
            '\u{00ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
    }).collect();
    fast2s::convert(&input)
}

pub(crate) struct SearchRules(Vec<String>);

impl SearchRules {
    pub(crate) async fn load(state: &AppState, user: &str) -> Result<Self, Error> {
        let profile = profile::Entity::find_by_id(user)
            .one(&state.db)
            .await?
            .ok_or_else(Error::unauthorized)?;
        let keywords: Vec<String> =
            serde_json::from_value(profile.blocked_keywords).map_err(Error::internal)?;
        Ok(Self(
            keywords
                .into_iter()
                .map(|word| normalized(&word))
                .filter(|word| !word.is_empty())
                .collect(),
        ))
    }

    pub(crate) fn blocks(&self, input: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let term = normalized(input);
        self.0.iter().any(|word| term.contains(word))
    }
}

#[derive(Deserialize)]
struct NewChild {
    username: String,
    #[serde(rename = "password")]
    secret: String,
    #[serde(flatten)]
    rules: Rules,
}

#[derive(Deserialize)]
struct EditChild {
    #[serde(rename = "password")]
    secret: Option<String>,
    #[serde(flatten)]
    rules: Rules,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Child {
    username: String,
    display_name: String,
    daily_minutes: i32,
    blocked_keywords: Value,
    remaining_seconds: i64,
}

async fn children(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Value>, Error> {
    owner(&user, &check)?;
    let tx = super::read_snapshot(&state.db).await?;
    require_enabled(&tx, &state.owner).await?;
    let usage: std::collections::HashMap<_, _> = watch::Entity::find()
        .all(&tx)
        .await?
        .into_iter()
        .map(|watch| (watch.username.clone(), watch))
        .collect();
    let profiles = profile::Entity::find()
        .order_by_asc(profile::Column::Username)
        .all(&tx)
        .await?;
    tx.commit().await?;
    let now = super::now();
    let children = profiles
        .into_iter()
        .map(|row| {
            let remaining_seconds =
                playback::remaining(usage.get(&row.username).cloned(), row.daily_minutes, now);
            Child {
                username: row.username,
                display_name: row.display_name,
                daily_minutes: row.daily_minutes,
                blocked_keywords: row.blocked_keywords,
                remaining_seconds,
            }
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({"children": children})))
}

async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<NewChild>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let name = input.username.trim();
    validate_name(name)?;
    validate_secret(&input.secret)?;
    let rules = input.rules.validate()?;
    let hash = hash_secret(input.secret).await.map_err(kdf_error)?;
    let tx = owner_write(&state, &user, &headers).await?;
    if let Err(err) = super::create(&tx, name, CHILD_VIEWER.into()).await {
        if matches!(
            err.sql_err(),
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
        ) {
            return Err(Error(StatusCode::CONFLICT, "这个账号名已被使用".into()));
        }
        return Err(err.into());
    }
    let mut child = profile::ActiveModel {
        username: Set(name.to_owned()),
        hash: Set(hash),
        selection_id: Set(super::library_revision::random()),
        ..Default::default()
    };
    rules.apply(&mut child);
    child.insert(&tx).await.map_err(nickname_error)?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn edit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(input): Json<EditChild>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let rules = input.rules.validate()?;
    let hash = if let Some(secret) = input.secret {
        validate_secret(&secret)?;
        Some(hash_secret(secret).await.map_err(kdf_error)?)
    } else {
        None
    };
    let tx = owner_write(&state, &user, &headers).await?;
    storage::lock_viewer(&tx, &name).await?;
    let mut child: profile::ActiveModel = profile::Entity::find_by_id(&name)
        .one(&tx)
        .await?
        .ok_or_else(|| Error(StatusCode::NOT_FOUND, "儿童账号不存在".into()))?
        .into();
    let stop = hash.is_some() || rules.daily_minutes == 0;
    if let Some(hash) = hash {
        child.hash = Set(hash);
        super::revoke(&tx, &name).await?;
    }
    if stop {
        playback::finish(&tx, &name, None).await?;
    }
    rules.apply(&mut child);
    child.update(&tx).await.map_err(nickname_error)?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn nickname_error(err: sea_orm::DbErr) -> Error {
    if matches!(
        err.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    ) {
        Error(StatusCode::CONFLICT, "这个昵称已被使用".into())
    } else {
        err.into()
    }
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let tx = owner_write(&state, &user, &headers).await?;
    storage::lock_viewer(&tx, &name).await?;
    let row = viewer::Entity::find_by_id(&name)
        .one(&tx)
        .await?
        .filter(|row| row.hash == CHILD_VIEWER)
        .ok_or_else(|| Error(StatusCode::NOT_FOUND, "儿童账号不存在".into()))?;
    storage::remove_viewer(&tx, row).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn revoke_all(tx: &DatabaseTransaction) -> Result<(), Error> {
    let profiles = profile::Entity::find().all(tx).await?;
    for profile in profiles {
        storage::lock_viewer(tx, &profile.username).await?;
        playback::finish(tx, &profile.username, None).await?;
        super::revoke(tx, &profile.username).await?;
    }
    Ok(())
}

pub(super) async fn logout(state: &AppState, digest: String) -> Result<(), Error> {
    let tx = state.db.begin().await?;
    lock_site(&tx, &state.owner).await?;
    if let Some(current) = session::Entity::find_by_id(&digest).one(&tx).await? {
        storage::lock_viewer(&tx, &current.username).await?;
        playback::finish(&tx, &current.username, Some(&digest)).await?;
        session::Entity::delete_by_id(digest).exec(&tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
