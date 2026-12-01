use std::collections::{BTreeMap, HashMap};

use axum::{Extension, Json, Router, extract::State, routing::get};
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter, TransactionTrait};
use serde_json::{Value, json};

use super::{Reply, User, now};
use crate::{
    AppState, Error,
    storage::{
        self,
        entities::{entry, viewer},
    },
};

const DAY: i64 = 86_400_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/user/my-stats",
            get(personal)
                .post(update_watch)
                .put(update_login)
                .delete(clear),
        )
        .route("/api/favorites/stats", get(favorites))
        .route("/api/admin/play-stats", get(site_stats))
}
fn integer(value: &Value, field: &str) -> i64 {
    value[field].as_i64().unwrap_or_default()
}
fn seconds(value: &Value, field: &str) -> f64 {
    value[field].as_f64().unwrap_or_default().max(0.0)
}
async fn counters(db: &impl ConnectionTrait, user: &str) -> Result<Value, DbErr> {
    Ok(storage::item(db, user, "stats", "totals")
        .await?
        .unwrap_or_else(|| json!({})))
}
pub(super) async fn note_login(
    db: &impl ConnectionTrait,
    user: &str,
    time: i64,
) -> Result<(), DbErr> {
    let mut value = counters(db, user).await?;
    value["firstLoginTime"] = json!(value["firstLoginTime"].as_i64().unwrap_or(time).min(time));
    value["lastLoginTime"] = json!(integer(&value, "lastLoginTime").max(time));
    value["loginCount"] = json!(integer(&value, "loginCount").saturating_add(1));
    storage::put(db, user, "stats", "totals", value).await
}
pub(super) async fn note_record(
    db: &impl ConnectionTrait,
    user: &str,
    old: &Value,
    record: &Value,
) -> Result<(), DbErr> {
    let timestamp = record["save_time"].as_i64().unwrap_or_else(now);
    let reset = storage::item(db, user, "stats_state", "watch_reset")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if timestamp <= reset {
        return Ok(());
    }
    let mut value = counters(db, user).await?;
    let changed = old["index"] != record["index"];
    let before = if changed {
        0.0
    } else {
        seconds(old, "play_time")
    };
    let delta = (seconds(record, "play_time") - before).max(0.0);
    let time = timestamp;
    value["totalWatchTime"] = json!(seconds(&value, "totalWatchTime") + delta);
    if changed {
        value["totalPlays"] = json!(integer(&value, "totalPlays").saturating_add(1));
    }
    value["lastPlayTime"] = json!(integer(&value, "lastPlayTime").max(time));
    value["firstWatchDate"] = json!(value["firstWatchDate"].as_i64().unwrap_or(time).min(time));
    storage::put(db, user, "stats", "totals", value).await
}
fn stats_view(user: &viewer::Model, mut value: Value, mut records: Vec<Value>) -> Value {
    let today = now() / DAY;
    let first_login = integer(&value, "firstLoginTime");
    let mut sources = BTreeMap::<&str, u64>::new();
    for r in &records {
        if let Some(name) = r["source_name"].as_str() {
            *sources.entry(name).or_default() += 1;
        }
    }
    value["mostWatchedSource"] = json!(
        sources
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(name, _)| name)
            .unwrap_or_default()
    );
    value["totalMovies"] = json!(records.len());
    records.sort_by_key(|r| std::cmp::Reverse(integer(r, "save_time")));
    records.truncate(10);
    value["recentRecords"] = json!(records);
    let count = integer(&value, "totalPlays");
    let time = seconds(&value, "totalWatchTime");
    for key in [
        "firstLoginTime",
        "lastLoginTime",
        "loginCount",
        "lastPlayTime",
        "firstWatchDate",
        "totalPlays",
        "totalWatchTime",
    ] {
        if value[key].is_null() {
            value[key] = json!(0);
        }
    }
    value["username"] = json!(user.username);
    value["createdAt"] = json!(user.created);
    value["avgWatchTime"] = json!(if count > 0 { time / count as f64 } else { 0.0 });
    value["lastLoginDate"] = value["lastLoginTime"].clone();
    value["registrationDays"] = json!((today - user.created / DAY + 1).max(1));
    value["loginDays"] = json!(if first_login > 0 {
        (today - first_login / DAY + 1).max(1)
    } else {
        0
    });
    value["lastUpdateTime"] =
        json!(integer(&value, "lastLoginTime").max(integer(&value, "lastPlayTime")));
    value
}
async fn personal(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    let tx = super::read_snapshot(&s.db).await?;
    let account = viewer::Entity::find_by_id(&user.username)
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    let records = storage::items(&tx, &user.username, "record")
        .await?
        .into_values()
        .collect();
    let totals = counters(&tx, &user.username).await?;
    tx.commit().await?;
    Ok(Json(stats_view(&account, totals, records)))
}
async fn update_watch(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    let time = body["watchTime"]
        .as_f64()
        .filter(|n| *n >= 0.0 && *n <= 1e15)
        .ok_or_else(|| Error::bad("无效的 watchTime"))?;
    let timestamp = body["timestamp"]
        .as_i64()
        .filter(|t| *t > 0)
        .ok_or_else(|| Error::bad("无效的 timestamp"))?;
    let movie = body["movieKey"]
        .as_str()
        .filter(|key| !key.is_empty() && key.len() <= 512)
        .ok_or_else(|| Error::bad("无效的 movieKey"))?;
    let recalculate = body["isRecalculation"] == true;
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let mut v = counters(&tx, &user.username).await?;
    let key = super::digest(&format!("{timestamp}:{movie}"));
    let fingerprint = json!([time, recalculate]);
    let previous = storage::item(&tx, &user.username, "watch_event", &key).await?;
    let watermark = storage::item(&tx, &user.username, "stats_state", "watch_reset")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if let Some(previous) = previous {
        if previous != fingerprint {
            return Err(Error(
                axum::http::StatusCode::CONFLICT,
                "相同事件包含不同的统计值".into(),
            ));
        }
    } else if timestamp > watermark {
        if recalculate && timestamp < integer(&v, "lastPlayTime") {
            return Err(Error(
                axum::http::StatusCode::CONFLICT,
                "已有更新的播放统计，请重新计算".into(),
            ));
        }
        if recalculate {
            storage::remove(&tx, &user.username, "watch_event", None).await?;
            storage::put(
                &tx,
                &user.username,
                "stats_state",
                "watch_reset",
                json!(timestamp),
            )
            .await?;
        }
        v["totalWatchTime"] = json!(if recalculate {
            time
        } else {
            seconds(&v, "totalWatchTime") + time
        });
        v["lastPlayTime"] = json!(timestamp.max(integer(&v, "lastPlayTime")));
        storage::put(&tx, &user.username, "watch_event", &key, fingerprint).await?;
        storage::put(&tx, &user.username, "stats", "totals", v.clone()).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"success":true,"userStats":v})))
}
async fn update_login(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<Value>,
) -> Reply {
    let time = body["loginTime"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::bad("无效的 loginTime"))?;
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let key = time.to_string();
    let reset = storage::item(&tx, &user.username, "stats_state", "login_reset")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if time > reset
        && storage::item(&tx, &user.username, "login_event", &key)
            .await?
            .is_none()
    {
        note_login(&tx, &user.username, time).await?;
        storage::put(&tx, &user.username, "login_event", &key, Value::Bool(true)).await?;
    }
    let count = counters(&tx, &user.username).await?["loginCount"].clone();
    tx.commit().await?;
    Ok(Json(
        json!({"success":true,"loginTime":time,"loginCount":count}),
    ))
}
async fn clear(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    let tx = s.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    let now = now();
    let totals = counters(&tx, &user.username).await?;
    for (name, previous) in [
        ("watch_reset", "lastPlayTime"),
        ("login_reset", "lastLoginTime"),
    ] {
        let old = storage::item(&tx, &user.username, "stats_state", name)
            .await?
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        storage::put(
            &tx,
            &user.username,
            "stats_state",
            name,
            json!(old.max(now).max(integer(&totals, previous))),
        )
        .await?;
    }
    for kind in ["stats", "watch_event", "login_event"] {
        storage::remove(&tx, &user.username, kind, None).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"success":true})))
}
async fn favorites(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    if user.username != s.owner {
        return Err(Error::forbidden());
    }
    let tx = super::read_snapshot(&s.db).await?;
    let accounts = viewer::Entity::find()
        .filter(viewer::Column::Banned.eq(false))
        .all(&tx)
        .await?;
    let mut counts: BTreeMap<_, usize> = accounts.into_iter().map(|v| (v.username, 0)).collect();
    for r in entry::Entity::find()
        .filter(entry::Column::Kind.eq("favorite"))
        .all(&tx)
        .await?
    {
        if let Some(n) = counts.get_mut(&r.username) {
            *n += 1;
        }
    }
    tx.commit().await?;
    let count = counts.len();
    let sum: usize = counts.values().sum();
    let mut users = counts.into_iter().collect::<Vec<_>>();
    users.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let mut buckets = [0usize; 6];
    for (_, n) in &users {
        buckets[match n {
            0..=10 => 0,
            11..=50 => 1,
            51..=100 => 2,
            101..=200 => 3,
            201..=500 => 4,
            _ => 5,
        }] += 1;
    }
    Ok(Json(
        json!({"summary":{"total_users":count,"total_favorites":sum,"avg_favorites":sum as f64/count.max(1) as f64,"max_favorites":users.first().map(|u|u.1).unwrap_or(0),"min_favorites":users.last().map(|u|u.1).unwrap_or(0)},"distribution":{"0-10":buckets[0],"11-50":buckets[1],"51-100":buckets[2],"101-200":buckets[3],"201-500":buckets[4],"500+":buckets[5]},"users":users.into_iter().map(|(username,count)|json!({"username":username,"count":count,"status":"success"})).collect::<Vec<_>>()}),
    ))
}
fn date(t: i64) -> String {
    chrono::DateTime::from_timestamp_millis(t)
        .map(|v| v.date_naive().to_string())
        .unwrap_or_default()
}
async fn site_stats(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    super::admin::admin(&user)?;
    let tx = super::read_snapshot(&s.db).await?;
    let accounts = viewer::Entity::find()
        .filter(viewer::Column::Banned.eq(false))
        .all(&tx)
        .await?;
    let mut records: HashMap<String, Vec<Value>> = HashMap::new();
    let mut totals = HashMap::new();
    let mut by_day = BTreeMap::<String, (f64, u64)>::new();
    let mut by_source = BTreeMap::<String, u64>::new();
    for item in entry::Entity::find()
        .filter(entry::Column::Kind.is_in(["record", "stats"]))
        .all(&tx)
        .await?
    {
        if item.kind == "record" {
            let value = item.value;
            let day = by_day
                .entry(date(integer(&value, "save_time")))
                .or_default();
            day.0 += seconds(&value, "play_time");
            day.1 += 1;
            if let Some(name) = value["source_name"].as_str() {
                *by_source.entry(name.to_owned()).or_default() += 1;
            }
            records.entry(item.username).or_default().push(value);
        } else {
            totals.insert(item.username, item.value);
        }
    }
    let now = now();
    tx.commit().await?;
    let mut registered = BTreeMap::<String, u64>::new();
    let mut users: Vec<_> = accounts
        .iter()
        .map(|a| {
            *registered.entry(date(a.created)).or_default() += 1;
            stats_view(
                a,
                totals.remove(&a.username).unwrap_or_else(|| json!({})),
                records.remove(&a.username).unwrap_or_default(),
            )
        })
        .collect();
    users.sort_by(|a, b| seconds(b, "totalWatchTime").total_cmp(&seconds(a, "totalWatchTime")));
    let count = users.len();
    let time: f64 = users.iter().map(|v| seconds(v, "totalWatchTime")).sum();
    let plays: i64 = users.iter().map(|v| integer(v, "totalPlays")).sum();
    let active = |days| {
        users
            .iter()
            .filter(|u| integer(u, "lastLoginTime") >= now - days * DAY)
            .count()
    };
    let mut sources: Vec<_> = by_source.into_iter().collect();
    sources.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let mut daily = Vec::new();
    let mut signups = Vec::new();
    for d in (0..7).rev() {
        let day = date(now - d * DAY);
        let (watch, plays) = by_day.get(&day).copied().unwrap_or_default();
        daily.push(json!({"date":day,"watchTime":watch,"plays":plays}));
        signups.push(json!({"date":day,"newUsers":registered.get(&day).copied().unwrap_or(0)}));
    }
    Ok(Json(
        json!({"totalUsers":count,"totalWatchTime":time,"totalPlays":plays,"avgWatchTimePerUser":time/count.max(1) as f64,"avgPlaysPerUser":plays as f64/count.max(1) as f64,"userStats":users,"topSources":sources.into_iter().take(5).map(|(source,count)|json!({"source":source,"count":count})).collect::<Vec<_>>(),"dailyStats":daily,"registrationStats":{"todayNewUsers":registered.get(&date(now)).copied().unwrap_or(0),"totalRegisteredUsers":count,"registrationTrend":signups},"activeUsers":{"daily":active(1),"weekly":active(7),"monthly":active(30)}}),
    ))
}
