use std::collections::HashMap;

use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DatabaseTransaction, EntityTrait,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};

use super::{lock_site, playback, schedule};
use crate::{
    AppState, Error,
    account::{now, revoke, session_viewer},
    storage::{
        self,
        parental::{logout, profile, watch},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    #[default]
    Rest,
    Logout,
}

impl Action {
    pub(super) fn from_logout(enabled: bool) -> Self {
        if enabled { Self::Logout } else { Self::Rest }
    }

    pub(super) fn is_rest(&self) -> bool {
        *self == Self::Rest
    }
}

pub(super) async fn list(
    db: &impl ConnectionTrait,
) -> Result<HashMap<String, logout::Model>, Error> {
    Ok(logout::Entity::find()
        .all(db)
        .await?
        .into_iter()
        .map(|row| (row.username.clone(), row))
        .collect())
}

pub(super) async fn action(db: &impl ConnectionTrait, username: &str) -> Result<Action, Error> {
    Ok(Action::from_logout(
        logout::Entity::find_by_id(username)
            .one(db)
            .await?
            .is_some(),
    ))
}

pub(super) fn due(row: &logout::Model, at: i64) -> bool {
    row.deadline.is_some_and(|deadline| deadline <= at)
}

pub(in crate::account) async fn check_session(
    state: &AppState,
    username: &str,
    digest: &str,
) -> Result<(), Error> {
    let Some(row) = logout::Entity::find_by_id(username).one(&state.db).await? else {
        return Ok(());
    };
    let at = now();
    if row.day == playback::day(at) && !due(&row, at) {
        return Ok(());
    }
    let tx = state.db.begin().await?;
    lock_site(&tx, &state.owner).await?;
    storage::lock_viewer(&tx, username).await?;
    refresh(&tx, username, None, now()).await?;
    let session = session_viewer(&tx, &state.owner, digest).await;
    tx.commit().await?;
    session.map(|_| ())
}

pub(super) async fn refresh(
    tx: &DatabaseTransaction,
    username: &str,
    action: Option<Action>,
    at: i64,
) -> Result<bool, Error> {
    let previous = logout::Entity::find_by_id(username).one(tx).await?;
    if action == Some(Action::Rest) {
        if let Some(row) = previous {
            if due(&row, at) {
                revoke(tx, username).await?;
            }
            logout::Entity::delete_by_id(username).exec(tx).await?;
        }
        return Ok(false);
    }
    if previous.is_none() && action.is_none() {
        return Ok(false);
    }
    let profile = profile::Entity::find_by_id(username)
        .one(tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let limits = schedule::assigned_time(tx, username, profile.daily_minutes, at).await?;
    let watch = watch::Entity::find_by_id(username).one(tx).await?;
    let deadline = playback::quota_deadline(watch, limits.minutes, at);
    persist(tx, username, previous, deadline, at).await
}

pub(super) async fn persist(
    tx: &DatabaseTransaction,
    username: &str,
    previous: Option<logout::Model>,
    deadline: Option<i64>,
    at: i64,
) -> Result<bool, Error> {
    let day = playback::day(at);
    let expired = previous.as_ref().is_some_and(|row| due(row, at));
    let locked = expired && previous.as_ref().is_some_and(|row| row.day == day);
    let exhausted = locked || deadline.is_some_and(|value| value <= at);
    if expired || exhausted {
        revoke(tx, username).await?;
    }
    if locked
        || previous
            .as_ref()
            .is_some_and(|row| row.day == day && row.deadline == deadline)
    {
        return Ok(exhausted);
    }
    let next = logout::ActiveModel {
        username: Set(username.to_owned()),
        day: Set(day),
        deadline: Set(deadline),
    };
    if previous.is_some() {
        next.update(tx).await?;
    } else {
        next.insert(tx).await?;
    }
    Ok(exhausted)
}
