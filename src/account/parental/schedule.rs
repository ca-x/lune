use std::collections::BTreeSet;

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{post, put},
};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike, Weekday};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
    QueryOrder, sea_query::OnConflict,
};
use serde::{Deserialize, Serialize};

use super::{owner, owner_write, playback};
use crate::{
    AppState, Error,
    account::{User, library_revision},
    plugins::ViewerCheck,
    storage::parental::{settings, time_policy, time_schedule},
};

pub(super) const DEFAULT_MINUTES: i32 = 60;
const MAX_WINDOWS: usize = 12;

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

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Period {
    AllDay,
    Hours { start_minute: u16, end_minute: u16 },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Access {
    Allow,
    Block,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Window {
    access: Access,
    enabled: bool,
    // ISO weekdays: Monday = 1, Sunday = 7. An overnight rule starts on the selected day.
    days: BTreeSet<u8>,
    #[serde(flatten)]
    period: Period,
}

impl Window {
    fn validate(&self) -> Result<(), Error> {
        if self.days.is_empty() || self.days.iter().any(|day| !(1..=7).contains(day)) {
            return Err(Error::bad("请选择时段生效的星期"));
        }
        if let Period::Hours {
            start_minute,
            end_minute,
        } = self.period
            && (start_minute >= 1440 || end_minute >= 1440 || start_minute == end_minute)
        {
            return Err(Error::bad("时段的开始与结束时间必须有效且不同"));
        }
        Ok(())
    }

    fn contains(&self, local: NaiveDateTime) -> bool {
        let day = local.weekday().number_from_monday() as u8;
        let minute = (local.hour() * 60 + local.minute()) as u16;
        let selected = self.days.contains(&day);
        match self.period {
            Period::AllDay => selected,
            Period::Hours {
                start_minute,
                end_minute,
            } if start_minute < end_minute => {
                selected && (start_minute..end_minute).contains(&minute)
            }
            Period::Hours {
                start_minute,
                end_minute,
            } => {
                (selected && minute >= start_minute)
                    || (minute < end_minute && self.days.contains(&((day + 5) % 7 + 1)))
            }
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct Windows(Vec<Window>);

impl Windows {
    fn validate(&self) -> Result<(), Error> {
        if self.0.len() > MAX_WINDOWS {
            return Err(Error::bad("每条时间策略最多设置 12 个时段"));
        }
        self.0.iter().try_for_each(Window::validate)
    }

    fn blocks(&self, local: NaiveDateTime) -> bool {
        let mut has_allow = false;
        let mut allowed = false;
        for rule in self.0.iter().filter(|rule| rule.enabled) {
            match rule.access {
                Access::Block if rule.contains(local) => return true,
                Access::Block => {}
                Access::Allow => {
                    has_allow = true;
                    allowed |= rule.contains(local);
                }
            }
        }
        has_allow && !allowed
    }

    fn load(row: Option<time_schedule::Model>) -> Result<Self, Error> {
        let Some(row) = row else {
            return Ok(Self::default());
        };
        let rules: Self = serde_json::from_value(row.windows).map_err(Error::internal)?;
        rules.validate().map_err(|err| Error::internal(err.1))?;
        Ok(rules)
    }

    async fn store(self, db: &impl ConnectionTrait, id: String) -> Result<(), Error> {
        if self.0.is_empty() {
            time_schedule::Entity::delete_by_id(id).exec(db).await?;
        } else {
            time_schedule::Entity::insert(time_schedule::ActiveModel {
                policy_id: Set(id),
                windows: Set(serde_json::to_value(self).map_err(Error::internal)?),
            })
            .on_conflict(
                OnConflict::column(time_schedule::Column::PolicyId)
                    .update_column(time_schedule::Column::Windows)
                    .to_owned(),
            )
            .exec_without_returning(db)
            .await?;
        }
        Ok(())
    }
}

pub(super) struct ViewingTime {
    pub(super) minutes: i32,
    windows: Windows,
}

impl ViewingTime {
    pub(super) fn blocked(&self, now: i64) -> bool {
        if self.windows.0.is_empty() {
            return false;
        }
        let local = playback::local_time(now).naive_local();
        self.windows.blocks(local)
    }

    pub(super) fn blackout_boundary(&self, now: i64, expires: i64) -> Option<i64> {
        if self.windows.0.iter().all(|rule| !rule.enabled) {
            return None;
        }
        // Search the at-most-eight-second lease over real instants, including local clock jumps.
        let next_second = now - now.rem_euclid(1000) + 1000;
        (next_second..=expires)
            .step_by(1000)
            .find(|&instant| self.blocked(instant))
    }
}

pub(super) fn validate_minutes(minutes: i32) -> Result<(), Error> {
    if !(0..=1440).contains(&minutes) {
        return Err(Error::bad("每日观看时长需要在 0 到 1440 分钟之间"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct PolicyFields {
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

#[derive(Deserialize)]
struct PolicyInput {
    #[serde(flatten)]
    fields: PolicyFields,
    windows: Option<Windows>,
}

impl PolicyInput {
    fn validate(&self) -> Result<(), Error> {
        self.fields.validate()?;
        if let Some(rules) = &self.windows {
            rules.validate()?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Policy {
    pub(super) id: String,
    #[serde(flatten)]
    fields: PolicyFields,
    #[serde(default)]
    windows: Windows,
}

impl Policy {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if self.id.len() != 32 || !self.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::bad("时间策略标识无效"));
        }
        self.fields.validate()?;
        self.windows.validate()
    }

    pub(super) fn name(&self) -> &str {
        self.fields.name.trim()
    }

    pub(super) fn today(&self, now: i64) -> i32 {
        self.fields.limits.on(playback::date(now))
    }

    pub(super) async fn insert(self, db: &impl ConnectionTrait) -> Result<(), Error> {
        let mut row = time_policy::ActiveModel {
            id: Set(self.id.clone()),
            ..Default::default()
        };
        self.fields.apply(&mut row);
        row.insert(db).await.map_err(write_error)?;
        if !self.windows.0.is_empty() {
            self.windows.store(db, self.id).await?;
        }
        Ok(())
    }
}

impl Policy {
    fn load(
        row: time_policy::Model,
        schedule: Option<time_schedule::Model>,
    ) -> Result<Self, Error> {
        Ok(Self {
            id: row.id,
            fields: PolicyFields {
                name: row.name,
                limits: Limits {
                    weekday_minutes: row.weekday_minutes,
                    weekend_minutes: row.weekend_minutes,
                },
            },
            windows: Windows::load(schedule)?,
        })
    }
}

pub(super) async fn list(db: &impl ConnectionTrait) -> Result<Vec<Policy>, Error> {
    time_policy::Entity::find()
        .order_by_asc(time_policy::Column::Name)
        .order_by_asc(time_policy::Column::Id)
        .find_also_related(time_schedule::Entity)
        .all(db)
        .await?
        .into_iter()
        .map(|(row, schedule)| Policy::load(row, schedule))
        .collect()
}

pub(super) async fn assigned_time(
    db: &impl ConnectionTrait,
    username: &str,
    legacy_minutes: i32,
    now: i64,
) -> Result<ViewingTime, Error> {
    let assigned = settings::Entity::find_by_id(username)
        .find_also_related(time_policy::Entity)
        .and_also_related(time_schedule::Entity)
        .one(db)
        .await?;
    let Some((_, Some(policy), windows)) = assigned else {
        return Ok(ViewingTime {
            minutes: legacy_minutes,
            windows: Windows::default(),
        });
    };
    Ok(ViewingTime {
        minutes: Limits {
            weekday_minutes: policy.weekday_minutes,
            weekend_minutes: policy.weekend_minutes,
        }
        .on(playback::date(now)),
        windows: Windows::load(windows)?,
    })
}

async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<PolicyInput>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    input.validate()?;
    let tx = owner_write(&state, &user, &headers).await?;
    Policy {
        id: library_revision::random(),
        fields: input.fields,
        windows: input.windows.unwrap_or_default(),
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
    Json(input): Json<PolicyInput>,
) -> Result<StatusCode, Error> {
    owner(&user, &check)?;
    input.validate()?;
    let tx = owner_write(&state, &user, &headers).await?;
    let (row, current_schedule) = time_policy::Entity::find_by_id(&id)
        .find_also_related(time_schedule::Entity)
        .one(&tx)
        .await?
        .ok_or_else(finding_error)?;
    let today = playback::date(super::super::now());
    let previous = Limits {
        weekday_minutes: row.weekday_minutes,
        weekend_minutes: row.weekend_minutes,
    };
    let windows = input
        .windows
        .filter(|rules| !rules.0.is_empty() || current_schedule.is_some());
    let windows = if let Some(rules) = windows {
        (Windows::load(current_schedule)? != rules).then_some(rules)
    } else {
        None
    };
    let mut affected = Vec::new();
    if previous.on(today) != input.fields.limits.on(today) || windows.is_some() {
        for child in settings::Entity::find()
            .filter(settings::Column::TimePolicyId.eq(&id))
            .all(&tx)
            .await?
        {
            playback::finish(&tx, &child.username, None).await?;
            affected.push(child.username);
        }
    }
    let mut row = row.into();
    input.fields.apply(&mut row);
    row.update(&tx).await.map_err(write_error)?;
    if let Some(rules) = windows {
        rules.store(&tx, id).await?;
    }
    for username in affected {
        super::exhaustion::refresh(&tx, &username, None, super::super::now()).await?;
    }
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
    use chrono::{Local, TimeZone};

    #[test]
    fn a_weekend_policy_starts_on_saturday_and_ends_on_monday() {
        let limits = Limits {
            weekday_minutes: 15,
            weekend_minutes: 75,
        };
        let days = [1, 2, 3, 4].map(|day| NaiveDate::from_ymd_opt(2027, 1, day).unwrap());
        assert_eq!(days.map(|day| limits.on(day)), [15, 75, 75, 15]);
    }

    #[test]
    fn overnight_windows_use_the_start_day_and_exclude_the_end_minute() {
        let friday = Window {
            access: Access::Block,
            enabled: true,
            days: BTreeSet::from([5]),
            period: Period::Hours {
                start_minute: 21 * 60,
                end_minute: 7 * 60,
            },
        };
        let clock = |day, hour, minute| {
            NaiveDate::from_ymd_opt(2027, 1, day)
                .unwrap()
                .and_hms_opt(hour, minute, 0)
                .unwrap()
        };
        assert!(!friday.contains(clock(1, 20, 59)));
        assert!(friday.contains(clock(1, 21, 0)));
        assert!(friday.contains(clock(2, 6, 59)));
        assert!(!friday.contains(clock(2, 7, 0)));
        assert!(!friday.contains(clock(2, 21, 0)));
        let sunday = Window {
            days: BTreeSet::from([7]),
            ..friday
        };
        assert!(sunday.contains(clock(4, 6, 59)));
        let monday = Window {
            days: BTreeSet::from([1]),
            period: Period::AllDay,
            ..sunday
        };
        assert!(monday.contains(clock(4, 23, 59)));
        assert!(!monday.contains(clock(5, 0, 0)));
        assert!(
            !Windows(vec![Window {
                enabled: false,
                ..monday
            }])
            .blocks(clock(4, 23, 59))
        );
    }

    #[test]
    fn enabled_allow_windows_restrict_the_week_and_blocks_take_precedence() {
        let allow = Window {
            access: Access::Allow,
            enabled: true,
            days: BTreeSet::from([5]),
            period: Period::Hours {
                start_minute: 21 * 60,
                end_minute: 7 * 60,
            },
        };
        let block = Window {
            access: Access::Block,
            enabled: true,
            days: BTreeSet::from([6]),
            period: Period::Hours {
                start_minute: 4 * 60,
                end_minute: 5 * 60,
            },
        };
        let clock = |day, hour| {
            NaiveDate::from_ymd_opt(2027, 1, day)
                .unwrap()
                .and_hms_opt(hour, 0, 0)
                .unwrap()
        };
        let rules = Windows(vec![allow.clone(), block]);
        assert!(rules.blocks(clock(1, 20)));
        assert!(!rules.blocks(clock(1, 21)));
        assert!(!rules.blocks(clock(2, 3)));
        assert!(rules.blocks(clock(2, 4)));
        assert!(!rules.blocks(clock(2, 5)));
        assert!(rules.blocks(clock(2, 7)));
        assert!(rules.blocks(clock(3, 10)));
        assert!(
            !Windows(vec![Window {
                enabled: false,
                ..allow
            }])
            .blocks(clock(3, 10))
        );
    }

    #[test]
    fn a_playback_lease_is_capped_at_the_first_blocked_instant() {
        let schedule = ViewingTime {
            minutes: 75,
            windows: Windows(vec![Window {
                access: Access::Block,
                enabled: true,
                days: BTreeSet::from([5]),
                period: Period::Hours {
                    start_minute: 21 * 60,
                    end_minute: 7 * 60,
                },
            }]),
        };
        let start = Local
            .with_ymd_and_hms(2027, 1, 1, 21, 0, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        assert!(!schedule.blocked(start - 1));
        assert!(schedule.blocked(start));
        assert_eq!(
            schedule.blackout_boundary(start - 4001, start + 3999),
            Some(start)
        );
        assert_eq!(schedule.blackout_boundary(start - 8002, start - 2), None);
    }
}
