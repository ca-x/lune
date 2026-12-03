use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{post, put},
};
use chrono::{Datelike, NaiveDate, Weekday};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
    QueryOrder,
};
use serde::{Deserialize, Serialize};

use super::{owner, owner_write, playback};
use crate::{
    AppState, Error,
    account::{User, library_revision},
    plugins::ViewerCheck,
    storage::parental::{settings, time_policy},
};

pub(super) const DEFAULT_MINUTES: i32 = 60;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/parental-control/time-policies", post(create))
        .route(
            "/api/parental-control/time-policies/{id}",
            put(edit).delete(remove),
        )
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    weekday_minutes: i32,
    weekend_minutes: i32,
}

impl Limits {
    fn on(self, date: NaiveDate) -> i32 {
        match date.weekday() {
            Weekday::Sat | Weekday::Sun => self.weekend_minutes,
            _ => self.weekday_minutes,
        }
    }
}

pub(super) fn validate_minutes(minutes: i32) -> Result<(), Error> {
    if !(0..=1440).contains(&minutes) {
        return Err(Error::bad("每日观看时长需要在 0 到 1440 分钟之间"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(super) struct PolicyFields {
    name: String,
    #[serde(flatten)]
    limits: Limits,
}

impl PolicyFields {
    fn validate(&self) -> Result<(), Error> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err(Error::bad("策略名称需要 1 到 40 个字符"));
        }
        validate_minutes(self.limits.weekday_minutes)?;
        validate_minutes(self.limits.weekend_minutes)
    }

    fn apply(self, row: &mut time_policy::ActiveModel) {
        row.name = Set(self.name.trim().to_owned());
        row.weekday_minutes = Set(self.limits.weekday_minutes);
        row.weekend_minutes = Set(self.limits.weekend_minutes);
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Policy {
    pub(super) id: String,
    #[serde(flatten)]
    fields: PolicyFields,
}

impl Policy {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if self.id.len() != 32 || !self.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::bad("时间策略标识无效"));
        }
        self.fields.validate()
    }

    pub(super) fn name(&self) -> &str {
        self.fields.name.trim()
    }

    pub(super) fn today(&self, now: i64) -> i32 {
        self.fields.limits.on(playback::date(now))
    }

    pub(super) async fn insert(self, db: &impl ConnectionTrait) -> Result<(), Error> {
        let mut row = time_policy::ActiveModel {
            id: Set(self.id),
            ..Default::default()
        };
        self.fields.apply(&mut row);
        row.insert(db).await.map_err(write_error)?;
        Ok(())
    }
}

impl From<time_policy::Model> for Policy {
    fn from(row: time_policy::Model) -> Self {
        Policy {
            id: row.id,
            fields: PolicyFields {
                name: row.name,
                limits: Limits {
                    weekday_minutes: row.weekday_minutes,
                    weekend_minutes: row.weekend_minutes,
                },
            },
        }
    }
}

pub(super) async fn list(db: &impl ConnectionTrait) -> Result<Vec<Policy>, Error> {
    Ok(time_policy::Entity::find()
        .order_by_asc(time_policy::Column::Name)
        .order_by_asc(time_policy::Column::Id)
        .all(db)
        .await?
        .into_iter()
        .map(Policy::from)
        .collect())
}

pub(super) async fn assigned_minutes(
    db: &impl ConnectionTrait,
    username: &str,
    legacy_minutes: i32,
    now: i64,
) -> Result<i32, Error> {
    let assigned = settings::Entity::find_by_id(username)
        .find_also_related(time_policy::Entity)
        .one(db)
        .await?;
    Ok(assigned
        .and_then(|(_, policy)| policy)
        .map_or(legacy_minutes, |policy| Policy::from(policy).today(now)))
}

async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(fields): Json<PolicyFields>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    fields.validate()?;
    let tx = owner_write(&state, &user, &headers).await?;
    Policy {
        id: library_revision::random(),
        fields,
    }
    .insert(&tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn edit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(fields): Json<PolicyFields>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    fields.validate()?;
    let tx = owner_write(&state, &user, &headers).await?;
    let row = time_policy::Entity::find_by_id(&id)
        .one(&tx)
        .await?
        .ok_or_else(finding_error)?;
    let today = playback::date(super::super::now());
    let previous = Limits {
        weekday_minutes: row.weekday_minutes,
        weekend_minutes: row.weekend_minutes,
    };
    if previous.on(today) != fields.limits.on(today) {
        for child in settings::Entity::find()
            .filter(settings::Column::TimePolicyId.eq(&id))
            .all(&tx)
            .await?
        {
            playback::finish(&tx, &child.username, None).await?;
        }
    }
    let mut row = row.into();
    fields.apply(&mut row);
    row.update(&tx).await.map_err(write_error)?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    let tx = owner_write(&state, &user, &headers).await?;
    if settings::Entity::find()
        .filter(settings::Column::TimePolicyId.eq(&id))
        .one(&tx)
        .await?
        .is_some()
    {
        return Err(assigned_error());
    }
    let result = time_policy::Entity::delete_by_id(id)
        .exec(&tx)
        .await
        .map_err(write_error)?;
    if result.rows_affected == 0 {
        return Err(finding_error());
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn finding_error() -> Error {
    Error(StatusCode::NOT_FOUND, "时间策略不存在".into())
}

fn assigned_error() -> Error {
    Error(
        StatusCode::CONFLICT,
        "请先为使用此策略的儿童更换时间策略".into(),
    )
}

fn write_error(error: sea_orm::DbErr) -> Error {
    use sea_orm::SqlErr;
    match error.sql_err() {
        Some(SqlErr::UniqueConstraintViolation(_)) => {
            Error(StatusCode::CONFLICT, "这个策略名称已被使用".into())
        }
        Some(SqlErr::ForeignKeyConstraintViolation(_)) => assigned_error(),
        _ => error.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weekend_policy_starts_on_saturday_and_ends_on_monday() {
        let limits = Limits {
            weekday_minutes: 15,
            weekend_minutes: 75,
        };
        let days = [1, 2, 3, 4].map(|day| NaiveDate::from_ymd_opt(2027, 1, day).unwrap());
        assert_eq!(days.map(|day| limits.on(day)), [15, 75, 75, 15]);
    }
}
