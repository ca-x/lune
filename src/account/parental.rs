//! Local child accounts are governed by the site owner's opt-in.

mod backup;
mod exhaustion;
mod playback;
mod schedule;
#[cfg(test)]
mod tests;

pub(super) use backup::{Archive, ScheduleArchive};
use exhaustion::Action;
pub(super) use exhaustion::check_session;
pub(crate) use playback::viewing_time;

use std::collections::{HashMap, HashSet};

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
    sea_query::OnConflict,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(test)]
use unicode_normalization::UnicodeNormalization;

use super::{User, hash_secret, kdf_error, validate_name, validate_secret};
use crate::{
    AppState, Error,
    plugin_market::Module,
    plugins::{ViewerCheck, preferences},
    storage::{
        self,
        entities::{session, viewer},
        parental::{profile, settings, time_policy, watch},
    },
};

pub(crate) const PLUGIN_ID: &str = "parental-control";
pub(super) const COOKIE_PREFIX: &str = "c.";
// Adult login, federation and backup restore all check this reserved shadow credential.
pub(super) const CHILD_VIEWER: &str = "lune:managed-child";
pub(crate) const SEARCH_DENIED: &str = "这个关键词暂时不能搜索";
pub(crate) const QUOTA_EXHAUSTED: &str = "今天的观看时间用完了";
pub(crate) const VIEWING_BLACKOUT: &str = "现在是休息时间，暂时不能播放";

pub(super) fn module(state: &AppState) -> Option<std::sync::Arc<Module>> {
    crate::plugin_market::module(state, PLUGIN_ID)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/parental-control/children", get(children).post(create))
        .route(
            "/api/parental-control/children/{username}",
            put(edit).patch(edit_section).delete(remove),
        )
        .route("/api/parental-control/time", get(playback::time))
        .route("/api/parental-control/content", get(content))
        .route(
            "/api/parental-control/playback",
            axum::routing::post(playback::update),
        )
        .merge(schedule::routes())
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
            | "/api/parental-control/content"
            | "/api/parental-control/movies"
    ) || path.starts_with("/api/media/relay/")
}

pub(super) async fn enabled(db: &impl ConnectionTrait, owner: &str) -> Result<bool, Error> {
    Ok(preferences::enabled(db, owner, PLUGIN_ID).await?)
}

async fn login_options(State(state): State<AppState>) -> Result<Json<Value>, Error> {
    let tx = super::read_snapshot(&state.db).await?;
    let enabled = module(&state).is_some() && enabled(&tx, &state.owner).await?;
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

pub(super) async fn lock_site(tx: &DatabaseTransaction, owner: &str) -> Result<(), Error> {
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
    if module(state).is_none() {
        return Err(Error::forbidden());
    }
    let tx = state.db.begin().await?;
    // Rule and policy writes serialize with assignment, heartbeat and plugin disable.
    if tx.get_database_backend() == DbBackend::Postgres {
        storage::lock_viewer(&tx, &state.owner).await?;
    } else {
        lock_site(&tx, &state.owner).await?;
    }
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
        || module(&state).is_none()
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
    if module(&state).is_none() || !enabled(&tx, &state.owner).await? {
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
    if exhaustion::refresh(&tx, name, None, super::now()).await? {
        tx.commit().await?;
        return Err(Error(StatusCode::FORBIDDEN, QUOTA_EXHAUSTED.into()));
    }
    let token = super::issue_session(&tx, name, COOKIE_PREFIX).await?;
    tx.commit().await?;
    super::with_cookie(json!({"ok":true}), &token, super::SESSION_SECONDS)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    display_name: String,
    daily_minutes: Option<i32>,
    exhaustion_action: Option<Action>,
    blocked_keywords: Vec<String>,
    viewing: Option<ViewingRules>,
}

impl Rules {
    fn validate(mut self, normalization: Option<&Module>) -> Result<Self, Error> {
        self.display_name = display_name(self.display_name)?;
        if let Some(minutes) = self.daily_minutes {
            schedule::validate_minutes(minutes)?;
        }
        self.blocked_keywords = keywords(self.blocked_keywords, normalization)?;
        self.viewing = self
            .viewing
            .map(|rules| rules.validate(normalization))
            .transpose()?;
        Ok(self)
    }

    fn apply(self, model: &mut profile::ActiveModel) {
        model.display_name = Set(self.display_name);
        if let Some(minutes) = self.daily_minutes {
            model.daily_minutes = Set(minutes);
        }
        model.blocked_keywords = Set(json!(self.blocked_keywords));
    }
}

fn display_name(mut name: String) -> Result<String, Error> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 40 || trimmed.chars().any(char::is_control) {
        return Err(Error::bad("昵称需要 1 到 40 个字符"));
    }
    if trimmed.len() != name.len() {
        name = trimmed.to_owned();
    }
    Ok(name)
}

fn keywords(words: Vec<String>, normalization: Option<&Module>) -> Result<Vec<String>, Error> {
    if words.len() > 80 || words.iter().any(|word| word.chars().count() > 80) {
        return Err(Error::bad("每组最多设置 80 个关键词，每个不超过 80 个字符"));
    }
    let mut seen = HashSet::new();
    let mut accepted = Vec::new();
    for word in &words {
        let word = word.trim();
        let key = match normalization {
            Some(module) => module
                .normalize(word)
                .ok_or_else(|| Error::bad("关键词包含不支持的字符"))?,
            None => word.to_owned(),
        };
        if !key.is_empty() && seen.insert(key) {
            accepted.push(word.to_owned());
        }
    }
    Ok(accepted)
}

#[cfg(test)]
fn normalized(input: &str) -> String {
    let input: String = input.nfkc().flat_map(char::to_lowercase).filter(|c| {
        !c.is_whitespace() && !c.is_control() && !matches!(c,
            '\u{00ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
    }).collect();
    fast2s::convert(&input)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum MediaType {
    Movie,
    Series,
    Animation,
    ShortDrama,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct ViewingRules {
    time_policy_id: Option<String>,
    allowed_types: Vec<MediaType>,
    suggested_keywords: Vec<String>,
}

impl Default for ViewingRules {
    fn default() -> Self {
        Self {
            time_policy_id: None,
            allowed_types: vec![MediaType::Movie],
            suggested_keywords: vec![],
        }
    }
}

impl ViewingRules {
    fn validate(mut self, normalization: Option<&Module>) -> Result<Self, Error> {
        deduplicate_types(&mut self.allowed_types);
        self.suggested_keywords = keywords(self.suggested_keywords, normalization)?;
        Ok(self)
    }

    fn load(row: Option<&settings::Model>) -> Result<Self, Error> {
        let Some(row) = row else {
            return Ok(Self::default());
        };
        Ok(Self {
            time_policy_id: row.time_policy_id.clone(),
            allowed_types: serde_json::from_value(row.allowed_types.clone())
                .map_err(Error::internal)?,
            suggested_keywords: serde_json::from_value(row.suggested_keywords.clone())
                .map_err(Error::internal)?,
        })
    }

    async fn store(
        self,
        db: &impl ConnectionTrait,
        user: &str,
        revision: String,
    ) -> Result<(), Error> {
        settings::Entity::insert(settings::ActiveModel {
            username: Set(user.to_owned()),
            time_policy_id: Set(self.time_policy_id),
            allowed_types: Set(json!(self.allowed_types)),
            suggested_keywords: Set(json!(self.suggested_keywords)),
            content_revision: Set(revision),
        })
        .on_conflict(
            OnConflict::column(settings::Column::Username)
                .update_columns([
                    settings::Column::TimePolicyId,
                    settings::Column::AllowedTypes,
                    settings::Column::SuggestedKeywords,
                    settings::Column::ContentRevision,
                ])
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
        Ok(())
    }
}

fn deduplicate_types(types: &mut Vec<MediaType>) {
    types.sort_unstable();
    types.dedup();
}

pub(crate) struct SearchRules {
    blocked: Vec<String>,
    viewing: ViewingRules,
    revision: String,
    normalization: std::sync::Arc<crate::plugin_market::Module>,
}

impl SearchRules {
    pub(crate) async fn load(state: &AppState, user: &str) -> Result<Self, Error> {
        let (profile, settings) = profile::Entity::find_by_id(user)
            .find_also_related(settings::Entity)
            .one(&state.db)
            .await?
            .ok_or_else(Error::unauthorized)?;
        let keywords: Vec<String> =
            serde_json::from_value(profile.blocked_keywords).map_err(Error::internal)?;
        let normalization = module(state).ok_or_else(Error::unauthorized)?;
        Ok(Self {
            blocked: keywords
                .into_iter()
                .map(|word| normalization.normalize(&word).ok_or_else(Error::forbidden))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|word| !word.is_empty())
                .collect(),
            viewing: ViewingRules::load(settings.as_ref())?,
            revision: settings.map_or_else(String::new, |row| row.content_revision),
            normalization,
        })
    }

    pub(crate) fn blocks(&self, input: &str) -> bool {
        if self.blocked.is_empty() {
            return false;
        }
        self.normalization
            .normalize(input)
            .is_none_or(|term| self.blocked.iter().any(|word| term.contains(word)))
    }

    pub(crate) fn permits(&self, kind: MediaType) -> bool {
        self.viewing.allowed_types.contains(&kind)
    }

    pub(crate) fn has_types(&self) -> bool {
        !self.viewing.allowed_types.is_empty()
    }

    pub(crate) async fn verify_current(
        &self,
        state: &AppState,
        username: &str,
        session: &str,
    ) -> Result<(), Error> {
        if module(state).is_none() {
            return Err(Error::unauthorized());
        }
        let tx = super::read_snapshot(&state.db).await?;
        self.verify_in(&tx, &state.owner, username, session).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn verify_in(
        &self,
        db: &impl ConnectionTrait,
        owner: &str,
        username: &str,
        session: &str,
    ) -> Result<(), Error> {
        let viewer = super::session_viewer(db, owner, session).await?;
        if viewer.username != username || viewer.role != "child" {
            return Err(Error::unauthorized());
        }
        let settings = settings::Entity::find_by_id(username).one(db).await?;
        let revision = settings.as_ref().map_or("", |row| &row.content_revision);
        if self.revision != revision {
            return Err(Error(
                StatusCode::CONFLICT,
                "儿童片库设置已更新，请刷新".into(),
            ));
        }
        Ok(())
    }
}

async fn content(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Value>, Error> {
    check.verify(&user)?;
    if user.role != "child" {
        return Err(Error::forbidden());
    }
    let rules = SearchRules::load(&state, &user.username).await?;
    let suggestions = rules
        .viewing
        .suggested_keywords
        .iter()
        .filter(|word| !rules.blocks(word))
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "allowedTypes": rules.viewing.allowed_types,
        "suggestedKeywords": suggestions,
        "revision": rules.revision,
    })))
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

#[derive(Deserialize)]
#[serde(
    tag = "section",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum EditSection {
    Account {
        display_name: String,
        #[serde(rename = "password")]
        secret: Option<String>,
    },
    Time {
        #[serde(deserialize_with = "Deserialize::deserialize")]
        time_policy_id: Option<String>,
        exhaustion_action: Option<Action>,
    },
    Content {
        blocked_keywords: Vec<String>,
        allowed_types: Vec<MediaType>,
        suggested_keywords: Vec<String>,
    },
}

#[derive(Default)]
struct Changes {
    display_name: Option<String>,
    secret: Option<String>,
    daily_minutes: Option<i32>,
    exhaustion_action: Option<Action>,
    blocked_keywords: Option<Vec<String>>,
    viewing: Option<ViewingChange>,
}

enum ViewingChange {
    Full(ViewingRules),
    Time(Option<String>),
    Content {
        allowed_types: Vec<MediaType>,
        suggested_keywords: Vec<String>,
    },
}

impl ViewingChange {
    fn apply(self, next: &mut ViewingRules) {
        match self {
            Self::Full(viewing) => *next = viewing,
            Self::Time(policy) => next.time_policy_id = policy,
            Self::Content {
                allowed_types,
                suggested_keywords,
            } => {
                next.allowed_types = allowed_types;
                next.suggested_keywords = suggested_keywords;
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Child {
    username: String,
    display_name: String,
    daily_minutes: i32,
    legacy_daily_minutes: i32,
    exhaustion_action: Action,
    blocked_keywords: Value,
    viewing: ViewingRules,
    used_seconds: i64,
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
    let mut usage: HashMap<_, _> = watch::Entity::find()
        .all(&tx)
        .await?
        .into_iter()
        .map(|watch| (watch.username.clone(), watch))
        .collect();
    let profiles = profile::Entity::find()
        .order_by_asc(profile::Column::Username)
        .find_also_related(settings::Entity)
        .all(&tx)
        .await?;
    let policies = schedule::list(&tx).await?;
    let logout = exhaustion::list(&tx).await?;
    tx.commit().await?;
    let now = super::now();
    let minutes: HashMap<_, _> = policies
        .iter()
        .map(|policy| (policy.id.as_str(), policy.today(now)))
        .collect();
    let children = profiles
        .into_iter()
        .map(|(row, settings)| {
            let viewing = ViewingRules::load(settings.as_ref())?;
            let daily_minutes = viewing
                .time_policy_id
                .as_deref()
                .and_then(|id| minutes.get(id).copied())
                .unwrap_or(row.daily_minutes);
            let (used_seconds, remaining_seconds) =
                playback::usage(usage.remove(&row.username), daily_minutes, now);
            Ok(Child {
                exhaustion_action: Action::from_logout(logout.contains_key(&row.username)),
                username: row.username,
                display_name: row.display_name,
                daily_minutes,
                legacy_daily_minutes: row.daily_minutes,
                blocked_keywords: row.blocked_keywords,
                viewing,
                used_seconds,
                remaining_seconds,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(Json(
        json!({"children": children, "timePolicies": policies, "exhaustionActionSupported": true}),
    ))
}

async fn check_assignment(db: &impl ConnectionTrait, viewing: &ViewingRules) -> Result<(), Error> {
    if let Some(id) = &viewing.time_policy_id
        && time_policy::Entity::find_by_id(id).one(db).await?.is_none()
    {
        return Err(Error::bad("请选择已存在的时间策略"));
    }
    Ok(())
}

async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    site: super::licensing::RequestSite,
    headers: HeaderMap,
    Json(input): Json<NewChild>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let name = input.username.trim();
    validate_name(name)?;
    validate_secret(&input.secret)?;
    let normalization = module(&state).ok_or_else(Error::forbidden)?;
    let mut rules = input.rules.validate(Some(&normalization))?;
    let viewing = rules.viewing.take().unwrap_or_default();
    let hash = hash_secret(input.secret).await.map_err(kdf_error)?;
    let tx = owner_write(&state, &user, &headers).await?;
    check_assignment(&tx, &viewing).await?;
    state
        .licenses
        .reserve_child(&tx, &state.owner, &site)
        .await?;
    if let Err(err) = super::insert_viewer(&tx, name, CHILD_VIEWER.into()).await {
        if super::login_name::is_conflict(&err) {
            return Err(Error(StatusCode::CONFLICT, "这个账号名已被使用".into()));
        }
        return Err(err.into());
    }
    let mut child = profile::ActiveModel {
        username: Set(name.to_owned()),
        hash: Set(hash),
        selection_id: Set(super::library_revision::random()),
        daily_minutes: Set(schedule::DEFAULT_MINUTES),
        ..Default::default()
    };
    let action = rules.exhaustion_action;
    rules.apply(&mut child);
    child.insert(&tx).await.map_err(nickname_error)?;
    viewing
        .store(&tx, name, super::library_revision::random())
        .await?;
    if action == Some(Action::Logout) {
        exhaustion::refresh(&tx, name, action, super::now()).await?;
    }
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
    let normalization = module(&state).ok_or_else(Error::forbidden)?;
    let rules = input.rules.validate(Some(&normalization))?;
    let changes = Changes {
        display_name: Some(rules.display_name),
        secret: input.secret,
        daily_minutes: rules.daily_minutes,
        exhaustion_action: rules.exhaustion_action,
        blocked_keywords: Some(rules.blocked_keywords),
        viewing: rules.viewing.map(ViewingChange::Full),
    };
    update_child(state, user, name, headers, changes).await
}

async fn edit_section(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(input): Json<EditSection>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let changes = match input {
        EditSection::Account {
            display_name: name,
            secret,
        } => Changes {
            display_name: Some(display_name(name)?),
            secret,
            ..Default::default()
        },
        EditSection::Time {
            time_policy_id,
            exhaustion_action,
        } => Changes {
            exhaustion_action,
            viewing: Some(ViewingChange::Time(time_policy_id)),
            ..Default::default()
        },
        EditSection::Content {
            blocked_keywords,
            mut allowed_types,
            suggested_keywords,
        } => {
            let normalization = module(&state).ok_or_else(Error::forbidden)?;
            deduplicate_types(&mut allowed_types);
            Changes {
                blocked_keywords: Some(keywords(blocked_keywords, Some(&normalization))?),
                viewing: Some(ViewingChange::Content {
                    allowed_types,
                    suggested_keywords: keywords(suggested_keywords, Some(&normalization))?,
                }),
                ..Default::default()
            }
        }
    };
    update_child(state, user, name, headers, changes).await
}

async fn update_child(
    state: AppState,
    user: User,
    name: String,
    headers: HeaderMap,
    changes: Changes,
) -> Result<StatusCode, Error> {
    let hash = if let Some(secret) = changes.secret {
        validate_secret(&secret)?;
        Some(hash_secret(secret).await.map_err(kdf_error)?)
    } else {
        None
    };
    let tx = owner_write(&state, &user, &headers).await?;
    storage::lock_viewer(&tx, &name).await?;
    let (row, settings) = profile::Entity::find_by_id(&name)
        .find_also_related(settings::Entity)
        .one(&tx)
        .await?
        .ok_or_else(|| Error(StatusCode::NOT_FOUND, "儿童账号不存在".into()))?;
    let previous = ViewingRules::load(settings.as_ref())?;
    let mut viewing = previous.clone();
    if let Some(change) = changes.viewing {
        change.apply(&mut viewing);
    }
    check_assignment(&tx, &viewing).await?;
    let blocked_keywords = changes.blocked_keywords.map(|words| json!(words));
    let changed = previous.allowed_types != viewing.allowed_types
        || blocked_keywords
            .as_ref()
            .is_some_and(|words| *words != row.blocked_keywords);
    let stop = changed
        || hash.is_some()
        || previous.time_policy_id != viewing.time_policy_id
        || (viewing.time_policy_id.is_none()
            && changes
                .daily_minutes
                .is_some_and(|minutes| minutes != row.daily_minutes));
    let revision = if changed {
        super::library_revision::random()
    } else {
        settings.map_or_else(String::new, |row| row.content_revision)
    };
    let mut child: profile::ActiveModel = row.into();
    if let Some(hash) = hash {
        child.hash = Set(hash);
        super::revoke(&tx, &name).await?;
    }
    if stop {
        playback::finish(&tx, &name, None).await?;
    }
    if let Some(name) = changes.display_name {
        child.display_name = Set(name);
    }
    if let Some(minutes) = changes.daily_minutes {
        child.daily_minutes = Set(minutes);
    }
    if let Some(words) = blocked_keywords {
        child.blocked_keywords = Set(words);
    }
    if child.is_changed() {
        child.update(&tx).await.map_err(nickname_error)?;
    }
    if changed || viewing != previous {
        viewing.store(&tx, &name, revision).await?;
    }
    if stop || changes.exhaustion_action.is_some() {
        exhaustion::refresh(&tx, &name, changes.exhaustion_action, super::now()).await?;
    }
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
        exhaustion::refresh(tx, &profile.username, None, super::now()).await?;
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
        exhaustion::refresh(&tx, &current.username, None, super::now()).await?;
        session::Entity::delete_by_id(digest).exec(&tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
