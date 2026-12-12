use std::collections::HashSet;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, DatabaseTransaction, EntityTrait};
use serde::{Deserialize, Serialize};

use super::{Action, CHILD_VIEWER, Rules, ViewingRules, exhaustion, playback, schedule};
use crate::{
    Error,
    account::now,
    storage::{
        entities::viewer,
        parental::{profile, settings, time_policy, watch},
    },
};

#[derive(Deserialize, Serialize, Default)]
pub(in crate::account) struct Archive(Vec<SavedChild>);

#[derive(Deserialize, Serialize)]
struct SavedChild {
    username: String,
    hash: String,
    selection_id: String,
    display_name: String,
    daily_minutes: i32,
    #[serde(default, skip_serializing_if = "Action::is_rest")]
    exhaustion_action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locked_day: Option<i32>,
    blocked_keywords: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    viewing: Option<ViewingRules>,
    usage: Option<Usage>,
}

#[derive(Deserialize, Serialize)]
struct Usage {
    day: i32,
    used_millis: i64,
}

#[derive(Deserialize, Serialize, Default)]
pub(in crate::account) struct ScheduleArchive(Vec<schedule::Policy>);

impl ScheduleArchive {
    pub(in crate::account) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(in crate::account) async fn export(tx: &DatabaseTransaction) -> Result<Self, Error> {
        Ok(Self(schedule::list(tx).await?))
    }

    fn validate(&self) -> Result<HashSet<&str>, Error> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for policy in &self.0 {
            policy.validate()?;
            if !ids.insert(policy.id.as_str()) || !names.insert(policy.name()) {
                return Err(Error::bad("备份含重复的时间策略"));
            }
        }
        Ok(ids)
    }

    pub(in crate::account) async fn restore(self, tx: &DatabaseTransaction) -> Result<(), Error> {
        time_policy::Entity::delete_many().exec(tx).await?;
        for policy in self.0 {
            policy.insert(tx).await?;
        }
        Ok(())
    }
}

impl Archive {
    pub(in crate::account) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(in crate::account) async fn export(tx: &DatabaseTransaction) -> Result<Self, Error> {
        let time = now();
        let logout = exhaustion::list(tx).await?;
        let mut watches = watch::Entity::find()
            .all(tx)
            .await?
            .into_iter()
            .map(|row| (row.username.clone(), row))
            .collect::<std::collections::HashMap<_, _>>();
        let mut children = Vec::new();
        for (row, settings) in profile::Entity::find()
            .find_also_related(settings::Entity)
            .all(tx)
            .await?
        {
            let usage = watches.remove(&row.username).map(|watch| {
                let watch = playback::snapshot(watch, time);
                Usage {
                    day: watch.day,
                    used_millis: watch.used_millis,
                }
            });
            children.push(SavedChild {
                exhaustion_action: Action::from_logout(logout.contains_key(&row.username)),
                locked_day: logout
                    .get(&row.username)
                    .filter(|policy| exhaustion::due(policy, time))
                    .map(|policy| policy.day),
                username: row.username,
                hash: row.hash,
                selection_id: row.selection_id,
                display_name: row.display_name,
                daily_minutes: row.daily_minutes,
                blocked_keywords: serde_json::from_value(row.blocked_keywords)
                    .map_err(Error::internal)?,
                viewing: settings
                    .as_ref()
                    .map(|row| ViewingRules::load(Some(row)))
                    .transpose()?,
                usage,
            });
        }
        Ok(Self(children))
    }

    pub(in crate::account) fn validate(
        &self,
        policies: &ScheduleArchive,
        users: &[viewer::Model],
        source_owner: &str,
        owner: &str,
    ) -> Result<HashSet<String>, Error> {
        let invalid = || Error::bad("备份中的儿童账号无效");
        let policies = policies.validate()?;
        let shadows: HashSet<&str> = users
            .iter()
            .filter(|row| row.hash == CHILD_VIEWER)
            .map(|row| {
                if row.username == source_owner || row.username == owner || row.admin || row.banned
                {
                    Err(invalid())
                } else {
                    Ok(row.username.as_str())
                }
            })
            .collect::<Result<_, _>>()?;
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        let mut nicknames = HashSet::new();
        for child in &self.0 {
            crate::account::validate_name(&child.username)?;
            if !names.insert(child.username.clone())
                || !shadows.contains(child.username.as_str())
                || !nicknames.insert(child.display_name.trim())
                || child.selection_id.len() != 32
                || !child.selection_id.bytes().all(|b| b.is_ascii_hexdigit())
                || !ids.insert(&child.selection_id)
                || !crate::account::backup::valid_hash(&child.hash)
                || child.locked_day.is_some_and(|day| {
                    child.exhaustion_action != Action::Logout
                        || chrono::NaiveDate::from_num_days_from_ce_opt(day).is_none()
                })
                || child
                    .viewing
                    .as_ref()
                    .and_then(|v| v.time_policy_id.as_deref())
                    .is_some_and(|id| !policies.contains(id))
                || child.usage.as_ref().is_some_and(|r| {
                    !(0..=90_000_000).contains(&r.used_millis)
                        || chrono::NaiveDate::from_num_days_from_ce_opt(r.day).is_none()
                })
            {
                return Err(invalid());
            }
        }
        if names.len() != shadows.len() {
            return Err(invalid());
        }
        Ok(names)
    }

    pub(in crate::account) async fn restore(self, tx: &DatabaseTransaction) -> Result<(), Error> {
        let time = now();
        for child in self.0 {
            let mut rules = Rules {
                display_name: child.display_name,
                daily_minutes: Some(child.daily_minutes),
                exhaustion_action: Some(child.exhaustion_action),
                blocked_keywords: child.blocked_keywords,
                viewing: child.viewing,
            }
            .validate(None)?;
            let viewing = rules.viewing.take();
            let mut row = profile::ActiveModel {
                username: Set(child.username.clone()),
                hash: Set(child.hash),
                selection_id: Set(child.selection_id),
                ..Default::default()
            };
            rules.apply(&mut row);
            row.insert(tx).await?;
            if let Some(viewing) = viewing {
                viewing
                    .store(
                        tx,
                        &child.username,
                        super::super::library_revision::random(),
                    )
                    .await?;
            }
            if let Some(usage) = child.usage {
                watch::ActiveModel {
                    username: Set(child.username.clone()),
                    day: Set(usage.day),
                    used_millis: Set(usage.used_millis),
                    session: Set(None),
                    player: Set(None),
                    through: Set(time),
                    expires: Set(time),
                }
                .insert(tx)
                .await?;
            }
            if child.exhaustion_action == Action::Logout {
                if child.locked_day == Some(playback::day(time)) {
                    exhaustion::persist(tx, &child.username, None, Some(time), time).await?;
                } else {
                    exhaustion::refresh(tx, &child.username, Some(Action::Logout), time).await?;
                }
            }
        }
        Ok(())
    }
}
