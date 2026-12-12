use axum::{
    Extension, Json,
    extract::{Query, State},
    http::HeaderMap,
};
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DatabaseTransaction, EntityTrait,
    IntoActiveModel, TransactionTrait,
};
use serde::{Deserialize, Serialize};

use super::{Action, exhaustion, lock_site, require_enabled, schedule};
use crate::{
    AppState, Error,
    account::{User, lock_live_session, now, read_snapshot, session_digest},
    plugins::ViewerCheck,
    storage::{
        self,
        parental::{heartbeat, logout, profile, watch},
    },
};

const LEASE_MILLIS: i64 = 8_000;

pub(super) fn local_time(timestamp: i64) -> DateTime<Local> {
    DateTime::from_timestamp_millis(timestamp)
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
        .with_timezone(&Local)
}

pub(super) fn date(timestamp: i64) -> NaiveDate {
    local_time(timestamp).date_naive()
}

pub(super) fn day(timestamp: i64) -> i32 {
    date(timestamp).num_days_from_ce()
}

fn day_start(mut start: i64, mut end: i64, target: i32) -> i64 {
    while end - start > 1 {
        let mid = start + (end - start) / 2;
        if day(mid) == target {
            end = mid;
        } else {
            start = mid;
        }
    }
    end
}

fn empty(user: String, now: i64) -> watch::Model {
    watch::Model {
        username: user,
        day: day(now),
        used_millis: 0,
        session: None,
        player: None,
        through: now,
        expires: now,
    }
}

fn clear(watch: &mut watch::Model) {
    watch.session = None;
    watch.player = None;
}

fn settle(watch: &mut watch::Model, now: i64) {
    if watch.session.is_some() {
        let till = now.min(watch.expires);
        if till > watch.through {
            let till_day = day(till);
            if till_day > watch.day {
                let from = if day(watch.through) == till_day {
                    watch.through
                } else {
                    day_start(watch.through, till, till_day)
                };
                watch.day = till_day;
                watch.used_millis = till - from;
            } else {
                watch.used_millis += till - watch.through;
            }
            watch.through = till;
        }
        if now >= watch.expires {
            clear(watch);
        }
    }
    let new_day = day(now);
    if new_day > watch.day {
        watch.day = new_day;
        watch.used_millis = 0;
    }
}

fn remaining_millis(watch: &watch::Model, daily_minutes: i32) -> i64 {
    (i64::from(daily_minutes) * 60_000 - watch.used_millis).max(0)
}

pub(super) fn quota_deadline(watch: Option<watch::Model>, minutes: i32, at: i64) -> Option<i64> {
    let Some(mut watch) = watch else {
        return (minutes == 0).then_some(at);
    };
    settle(&mut watch, at);
    lease_deadline(&watch, remaining_millis(&watch, minutes), at)
}

fn lease_deadline(watch: &watch::Model, remaining: i64, at: i64) -> Option<i64> {
    if remaining == 0 {
        return Some(at);
    }
    let deadline = watch.through.saturating_add(remaining);
    (watch.session.is_some() && deadline <= watch.expires).then_some(deadline)
}

pub(super) fn usage(watch: Option<watch::Model>, minutes: i32, now: i64) -> (i64, i64) {
    let Some(mut watch) = watch else {
        return (0, i64::from(minutes) * 60);
    };
    settle(&mut watch, now);
    (
        watch.used_millis / 1000,
        (remaining_millis(&watch, minutes) + 999) / 1000,
    )
}

async fn read(db: &impl ConnectionTrait, user: &str) -> Result<Remaining, Error> {
    let profile = profile::Entity::find_by_id(user)
        .one(db)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let watch = watch::Entity::find_by_id(user).one(db).await?;
    let now = now();
    let schedule = schedule::assigned_time(db, user, profile.daily_minutes, now).await?;
    Ok(Remaining {
        remaining_seconds: usage(watch, schedule.minutes, now).1,
        blocked_by_schedule: schedule.blocked(now),
        exhaustion_action: exhaustion::action(db, user).await?,
    })
}

pub(crate) async fn viewing_time(
    state: &AppState,
    user: &str,
    headers: &HeaderMap,
) -> Result<Remaining, Error> {
    let tx = read_snapshot(&state.db).await?;
    crate::account::require_live_session(&tx, user, headers).await?;
    require_enabled(&tx, &state.owner).await?;
    let time = read(&tx, user).await?;
    tx.commit().await?;
    if time.exhaustion_action == Action::Logout && time.remaining_seconds == 0 {
        let tx = state.db.begin().await?;
        lock_site(&tx, &state.owner).await?;
        storage::lock_viewer(&tx, user).await?;
        let expired = exhaustion::refresh(&tx, user, None, now()).await?;
        tx.commit().await?;
        if expired {
            return Err(Error::unauthorized());
        }
    }
    Ok(time)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Remaining {
    pub(crate) remaining_seconds: i64,
    pub(crate) blocked_by_schedule: bool,
    #[serde(skip_serializing_if = "Action::is_rest")]
    exhaustion_action: Action,
}

pub(super) async fn time(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
) -> Result<Json<Remaining>, Error> {
    check.verify(&user)?;
    if user.role != "child" {
        return Err(Error::forbidden());
    }
    Ok(Json(viewing_time(&state, &user.username, &headers).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Heartbeat {
    player_id: String,
    sequence: i64,
    playing: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Clock {
    #[serde(flatten)]
    time: Remaining,
    permitted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_in_millis: Option<i64>,
}

pub(super) async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(input): Json<Heartbeat>,
) -> Result<Json<Clock>, Error> {
    check.verify(&user)?;
    if user.role != "child" {
        return Err(Error::forbidden());
    }
    if input.player_id.len() != 32
        || !input.player_id.bytes().all(|b| b.is_ascii_hexdigit())
        || !(1..=9_007_199_254_740_991).contains(&input.sequence)
    {
        return Err(Error::bad("播放状态无效"));
    }
    let digest = session_digest(&headers)?;
    let tx = state.db.begin().await?;
    lock_site(&tx, &state.owner).await?;
    require_enabled(&tx, &state.owner).await?;
    storage::lock_viewer(&tx, &user.username).await?;
    lock_live_session(&tx, &user.username, &headers).await?;
    let profile = profile::Entity::find_by_id(&user.username)
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let clock = tick(&tx, &profile, digest, input, now()).await?;
    tx.commit().await?;
    if clock.time.exhaustion_action == Action::Logout && clock.time.remaining_seconds == 0 {
        return Err(Error::unauthorized());
    }
    Ok(Json(clock))
}

async fn tick(
    tx: &DatabaseTransaction,
    profile: &profile::Model,
    digest: String,
    input: Heartbeat,
    now: i64,
) -> Result<Clock, Error> {
    let stored = watch::Entity::find_by_id(&profile.username).one(tx).await?;
    let existed = stored.is_some();
    let mut watch = stored.unwrap_or_else(|| empty(profile.username.clone(), now));
    settle(&mut watch, now);
    let player = input.player_id.to_ascii_lowercase();
    let cursor = heartbeat::Entity::find_by_id((digest.clone(), player.clone()))
        .one(tx)
        .await?;
    let above = cursor
        .as_ref()
        .is_none_or(|row| input.sequence > row.sequence);
    let held =
        watch.session.as_deref() == Some(&digest) && watch.player.as_deref() == Some(&player);
    let schedule =
        schedule::assigned_time(tx, &profile.username, profile.daily_minutes, now).await?;
    let blocked = schedule.blocked(now);
    let remaining = remaining_millis(&watch, schedule.minutes);
    let expires = if above {
        expires_at(now, remaining)
    } else {
        watch.expires
    };
    let boundary = if input.playing && remaining > 0 && !blocked {
        schedule.blackout_boundary(now, expires)
    } else {
        None
    };
    let permitted = if above {
        let available = !blocked && remaining > 0 && (watch.session.is_none() || held);
        if input.playing && available {
            watch.session = Some(digest.clone());
            watch.player = Some(player.clone());
            watch.through = now.max(watch.through);
            watch.expires = boundary.unwrap_or(expires);
        } else if held {
            clear(&mut watch);
        }
        if let Some(value) = cursor {
            let mut row: heartbeat::ActiveModel = value.into();
            row.sequence = Set(input.sequence);
            row.update(tx).await?;
        } else {
            heartbeat::ActiveModel {
                session: Set(digest),
                player: Set(player),
                sequence: Set(input.sequence),
            }
            .insert(tx)
            .await?;
        }
        input.playing && available
    } else {
        // A repeated command can read today's balance. It cannot extend its lease or take a new one.
        input.playing
            && held
            && !blocked
            && remaining > 0
            && cursor.is_some_and(|row| row.sequence == input.sequence)
    };
    let policy = logout::Entity::find_by_id(&profile.username)
        .one(tx)
        .await?;
    let exhaustion_action = Action::from_logout(policy.is_some());
    if let Some(policy) = policy {
        let deadline = lease_deadline(&watch, remaining, now);
        exhaustion::persist(tx, &profile.username, Some(policy), deadline, now).await?;
    }
    if above {
        save(tx, watch, existed).await?;
    }
    Ok(Clock {
        time: Remaining {
            remaining_seconds: (remaining + 999) / 1000,
            blocked_by_schedule: blocked,
            exhaustion_action,
        },
        permitted,
        blocked_in_millis: boundary.filter(|_| permitted).map(|instant| instant - now),
    })
}

fn expires_at(now: i64, remaining: i64) -> i64 {
    let expires = now + remaining.min(LEASE_MILLIS);
    let expiry_day = day(expires);
    // At local midnight a new day (possibly with a different allowance) starts.
    if expiry_day == day(now) {
        expires
    } else {
        day_start(now, expires, expiry_day)
    }
}

async fn save(tx: &DatabaseTransaction, watch: watch::Model, existed: bool) -> Result<(), Error> {
    let row = watch.into_active_model().reset_all();
    if existed {
        row.update(tx).await?;
    } else {
        row.insert(tx).await?;
    }
    Ok(())
}

pub(super) async fn finish(
    tx: &DatabaseTransaction,
    user: &str,
    session: Option<&str>,
) -> Result<(), Error> {
    if let Some(mut watch) = watch::Entity::find_by_id(user).one(tx).await?
        && session.is_none_or(|session| watch.session.as_deref() == Some(session))
    {
        settle(&mut watch, now());
        clear(&mut watch);
        save(tx, watch, true).await?;
    }
    Ok(())
}

pub(super) fn snapshot(mut watch: watch::Model, now: i64) -> watch::Model {
    settle(&mut watch, now);
    clear(&mut watch);
    watch
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn only_a_final_uninterrupted_lease_schedules_logout() {
        let at = Local
            .with_ymd_and_hms(2027, 1, 15, 12, 0, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        let mut state = empty("child".into(), at);
        state.used_millis = 55_000;
        state.session = Some("player".into());
        state.expires = at + 4_999;
        assert_eq!(quota_deadline(Some(state.clone()), 1, at), None);
        state.expires += 1;
        assert_eq!(
            quota_deadline(Some(state.clone()), 1, at + 500),
            Some(at + 5_000)
        );
        clear(&mut state);
        assert_eq!(quota_deadline(Some(state), 1, at), None);
        assert_eq!(quota_deadline(None, 0, at), Some(at));
    }

    #[test]
    fn pause_expiry_and_calendar_change_settle_only_the_current_day() {
        let midnight = Local
            .with_ymd_and_hms(2027, 1, 15, 0, 0, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        let from = midnight - 4_000;
        let mut state = empty("child".into(), from);
        state.used_millis = 42_000;
        state.session = Some("session".into());
        state.expires = from + LEASE_MILLIS;
        settle(&mut state, midnight - 1);
        assert_eq!(state.used_millis, 45_999);
        settle(&mut state, midnight + 1_500);
        assert_eq!(state.used_millis, 1_500);
        settle(&mut state, midnight + 10_000);
        assert_eq!(state.used_millis, 4_000);
        assert!(state.session.is_none());
        settle(&mut state, midnight + 20_000);
        assert_eq!(state.used_millis, 4_000);
    }

    #[test]
    fn a_lease_never_grants_time_against_tomorrows_policy() {
        for day in [2, 4] {
            let midnight = Local
                .with_ymd_and_hms(2027, 1, day, 0, 0, 0)
                .earliest()
                .unwrap()
                .timestamp_millis();
            let before = midnight - 2_000;
            let mut state = empty("child".into(), before);
            state.session = Some("session".into());
            state.expires = expires_at(before, 60_000);
            assert_eq!(state.expires, midnight);
            settle(&mut state, midnight + 500);
            assert_eq!(state.used_millis, 0);
            assert!(state.session.is_none());
        }
    }
}
