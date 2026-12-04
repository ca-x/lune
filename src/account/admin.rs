use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::get,
};
use rand::{Rng, rngs::OsRng};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction,
    DbBackend, EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Reply, User, hash_secret, insert_viewer, licensing::RequestSite, login_name, now, revoke,
    validate_name, validate_secret,
};
use crate::{
    AppState, Error,
    storage::{
        self,
        entities::{invite, viewer},
    },
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/admin/user", get(users).post(manage))
        .route(
            "/api/admin/invites",
            get(invites).post(new_invite).patch(toggle).delete(remove),
        )
}
pub(super) fn admin(user: &User) -> Result<(), Error> {
    if user.admin {
        Ok(())
    } else {
        Err(Error::forbidden())
    }
}
async fn users(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    admin(&user)?;
    let tx = super::read_snapshot(&s.db).await?;
    let config = storage::config(&tx).await?.unwrap_or_default();
    let permissions = config
        .pointer("/UserConfig/Users")
        .and_then(Value::as_array);
    let nicknames: std::collections::HashMap<_, _> = super::profile::nicknames(&tx).await?;
    let users: Vec<_> = viewer::Entity::find()
        .filter(viewer::Column::Hash.ne(super::parental::CHILD_VIEWER))
        .order_by_asc(viewer::Column::Username)
        .all(&tx)
        .await?
        .into_iter()
        .map(|v| {
            let role = if v.username == s.owner {
                "owner"
            } else if v.admin {
                "admin"
            } else {
                "user"
            };
            let mut row = json!({"username":v.username,"loginName":v.login_name(),
                "nickname":nicknames.get(&v.username),"role":role,"banned":v.banned,"createdAt":v.created});
            let policy = permissions
                .and_then(|list| list.iter().find(|p| p["username"] == v.username))
                .unwrap_or(&Value::Null);
            row["sourceRulesRevision"] =
                super::permissions::source_rules_revision(&v, policy).into();
            for field in [
                "tags",
                "enabledApis",
                "enabledEmbySources",
                "showAdultContent",
                super::permissions::OIDC_SOURCE_DEFAULTS,
            ] {
                if let Some(value) = policy.get(field) {
                    row[field] = value.clone();
                }
            }
            row
        })
        .collect();
    tx.commit().await?;
    let mut result = json!({"users":users,"tags":config.pointer("/UserConfig/Tags").cloned().unwrap_or_else(||json!([])),"groupLimit":s.licenses.group_limit()});
    if user.role == "owner" {
        let (defaults, revision) = super::permissions::oidc_defaults(&config)?;
        result["oidcDefaults"] = defaults;
        result["oidcDefaultsRevision"] = revision.into();
    }
    Ok(Json(result))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    action: String,
    #[serde(default)]
    target_username: String,
    expected_user: Option<String>,
    expected_target: Option<AccountSnapshot>,
    #[serde(flatten)]
    options: serde_json::Map<String, Value>,
    target_password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountSnapshot {
    created_at: i64,
    role: String,
    banned: bool,
    login_name: Option<String>,
}
async fn manage(
    State(s): State<AppState>,
    Extension(operator): Extension<User>,
    site: RequestSite,
    headers: axum::http::HeaderMap,
    Json(body): Json<Action>,
) -> Reply {
    admin(&operator)?;
    if body
        .expected_user
        .as_ref()
        .is_some_and(|expected| expected != &operator.username)
    {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    let action = body.action.as_str();
    if matches!(
        action,
        "userGroup"
            | "updateUserApis"
            | "updateUserGroups"
            | "batchUpdateUserGroups"
            | "updateOidcDefaults"
    ) {
        return super::permissions::update(
            &s,
            &operator,
            &headers,
            action,
            &body.target_username,
            Value::Object(body.options),
        )
        .await;
    }
    let name = body.target_username;
    if name == s.owner || name == operator.username {
        return Err(Error::bad("不能通过此接口操作站长或自己"));
    }
    let owner = operator.username == s.owner;
    if matches!(action, "setAdmin" | "cancelAdmin" | "changePassword") && !owner {
        return Err(Error::forbidden());
    }
    let new_hash = if matches!(action, "add" | "changePassword") {
        let secret = body.target_password.ok_or_else(|| Error::bad("缺少密码"))?;
        validate_secret(&secret)?;
        Some(hash_secret(secret).await.map_err(super::kdf_error)?)
    } else {
        None
    };
    let magnet = matches!(action, "deleteUser" | "ban")
        .then(|| s.plugins.service::<crate::magnet::MagnetPlayer>())
        .transpose()?;
    let name_update = if action == "renameUser" {
        Some(s.rooms.prepare_name_update().await)
    } else {
        None
    };
    let tx = s.db.begin().await?;
    if action == "renameUser" {
        let mut accounts = [operator.username.as_str(), name.as_str()];
        accounts.sort_unstable();
        for account in accounts {
            storage::lock_viewer(&tx, account).await?;
        }
        super::lock_live_session(&tx, &operator.username, &headers).await?;
        if !viewer::Entity::find_by_id(&operator.username)
            .one(&tx)
            .await?
            .is_some_and(|v| !v.banned && (v.admin || owner))
        {
            return Err(Error::forbidden());
        }
    } else {
        storage::lock_viewer(&tx, &name).await?;
    }
    let target = viewer::Entity::find_by_id(&name).one(&tx).await?;
    if target
        .as_ref()
        .is_some_and(|v| v.hash == super::parental::CHILD_VIEWER)
    {
        return Err(Error::forbidden());
    }
    if target.as_ref().is_some_and(|v| v.admin) && !owner {
        return Err(Error::forbidden());
    }
    if let Some(expected) = body.expected_target
        && !target.as_ref().is_some_and(|v| {
            let role = if v.admin { "admin" } else { "user" };
            v.created == expected.created_at
                && role == expected.role
                && v.banned == expected.banned
                && expected
                    .login_name
                    .as_deref()
                    .is_none_or(|name| name == v.login_name())
        })
    {
        return Err(Error(StatusCode::CONFLICT, "Member account changed".into()));
    }
    let mut result = json!({"ok":true,"success":true});
    if action == "add" {
        validate_name(&name)?;
        if target.is_some() {
            return Err(Error::bad("用户名已存在"));
        }
        storage::locked_config(&tx).await?;
        s.licenses.reserve_account(&tx, &s.owner, &site).await?;
        insert_viewer(&tx, &name, new_hash.ok_or_else(|| Error::bad("缺少密码"))?)
            .await
            .map_err(|err| {
                if login_name::is_conflict(&err) {
                    Error(StatusCode::CONFLICT, "该登录用户名已被使用".into())
                } else {
                    err.into()
                }
            })?;
        super::permissions::new_viewer(
            &tx,
            &name,
            body.options.get("userGroup").and_then(Value::as_str),
            false,
        )
        .await?;
    } else {
        let target = target.ok_or_else(|| Error::bad("用户不存在"))?;
        if let Some(name_update) = name_update {
            let new_name = body
                .options
                .get("newUsername")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::bad("请输入新的登录用户名"))?
                .trim();
            login_name::lock_namespace(&tx).await?;
            login_name::rename(&tx, &target, new_name, login_name::RenameBy::Admin).await?;
            tx.commit().await?;
            name_update.publish(&name, new_name);
            return Ok(Json(result));
        } else if action == "deleteUser" {
            storage::remove_viewer(&tx, target).await?;
            super::permissions::delete_viewer(&tx, &name).await?;
        } else {
            let mut row: viewer::ActiveModel = target.into();
            match action {
                "setAdmin" | "cancelAdmin" => row.admin = Set(action == "setAdmin"),
                "ban" | "unban" => row.banned = Set(action == "ban"),
                "changePassword" => {
                    super::credentials::mark_local(&tx, &name).await?;
                    row.hash = Set(new_hash.ok_or_else(|| Error::bad("缺少新密码"))?)
                }
                _ => return Err(Error::bad("未知操作")),
            }
            row.update(&tx).await?;
            revoke(&tx, &name).await?;
        }
    }
    tx.commit().await?;
    if action == "deleteUser"
        && let Ok(archive) = s.plugins.service::<crate::player_tools::Archive>()
        && archive.prune(&s.db).await.is_err()
    {
        tracing::warn!("offline video cleanup will be retried at the next download");
    }
    if let Some(player) = magnet {
        let cleanup = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            player.purge_revoked(&s, Some(&name)),
        )
        .await;
        let pending = match cleanup {
            Ok(Ok(())) => false,
            outcome => {
                let cause = if outcome.is_err() {
                    "timeout"
                } else {
                    "query error"
                };
                tracing::warn!(
                    action,
                    cause,
                    "account change committed; magnet job cleanup awaits the session monitor"
                );
                true
            }
        };
        result["cleanupPending"] = Value::Bool(pending);
    }
    Ok(Json(result))
}

fn iso(time: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(time)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}
fn status(row: &invite::Model) -> &'static str {
    if row.disabled {
        "disabled"
    } else if row.expires <= now() {
        "expired"
    } else if row.uses >= row.max_uses {
        "used_up"
    } else {
        "active"
    }
}
fn active(row: Option<invite::Model>) -> Result<invite::Model, Error> {
    row.filter(|r| status(r) == "active")
        .ok_or_else(|| Error::bad("邀请码不存在、已用尽或已失效"))
}
pub(super) async fn redeem(tx: &DatabaseTransaction, code: &str, user: &str) -> Result<(), Error> {
    let query = invite::Entity::find_by_id(code.trim().to_ascii_uppercase());
    let query = if tx.get_database_backend() == DbBackend::Postgres {
        query.lock_exclusive()
    } else {
        query
    };
    let row = active(query.one(tx).await?)?;
    let uses = row.uses + 1;
    let mut users = row.users.as_array().cloned().unwrap_or_default();
    users.push(json!(user));
    let mut updated: invite::ActiveModel = row.into();
    updated.uses = Set(uses);
    updated.users = Set(Value::Array(users));
    updated.update(tx).await?;
    Ok(())
}
#[derive(Deserialize)]
pub(super) struct Code {
    code: String,
}
pub(super) async fn validate_invite(State(s): State<AppState>, Json(code): Json<Code>) -> Reply {
    let row = active(
        invite::Entity::find_by_id(code.code.trim().to_ascii_uppercase())
            .one(&s.db)
            .await?,
    )?;
    Ok(Json(
        json!({"valid":true,"remainingUses":row.max_uses-row.uses}),
    ))
}
async fn invites(State(s): State<AppState>, Extension(user): Extension<User>) -> Reply {
    admin(&user)?;
    let codes:Vec<_>=invite::Entity::find().order_by_desc(invite::Column::Created).all(&s.db).await?.into_iter().map(|r|{
        json!({"code":r.code,"createdBy":r.creator,"createdAt":iso(r.created),"expiresAt":iso(r.expires),"currentUses":r.uses,"maxUses":r.max_uses,"remainingUses":r.max_uses-r.uses,"disabled":r.disabled,"expired":r.expires<=now(),"status":status(&r),"users":r.users})
    }).collect();
    Ok(Json(json!({"ok":true,"total":codes.len(),"codes":codes})))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteOptions {
    max_uses: Option<i32>,
    expires_in: Option<i64>,
}
async fn new_invite(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Json(body): Json<InviteOptions>,
) -> Reply {
    admin(&user)?;
    let max_uses = body.max_uses.unwrap_or(10);
    let expires_in = body.expires_in.unwrap_or(604800);
    if !(1..=1000).contains(&max_uses) || !(3600..=31536000).contains(&expires_in) {
        return Err(Error::bad("使用次数范围 1–1000，有效期 1 小时至 1 年"));
    }
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let code: String = (0..8)
        .map(|_| char::from(ALPHABET[OsRng.gen_range(0..ALPHABET.len())]))
        .collect();
    let created = now();
    invite::ActiveModel {
        code: Set(code.clone()),
        creator: Set(user.username),
        created: Set(created),
        expires: Set(created + expires_in * 1000),
        uses: Set(0),
        max_uses: Set(max_uses),
        disabled: Set(false),
        users: Set(json!([])),
    }
    .insert(&s.db)
    .await?;
    Ok(Json(json!({"ok":true,"code":code})))
}
async fn toggle(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(code): Query<Code>,
    Json(body): Json<Value>,
) -> Reply {
    admin(&user)?;
    let disable = body["disabled"]
        .as_bool()
        .ok_or_else(|| Error::bad("缺少 disabled"))?;
    let result = invite::Entity::update_many()
        .col_expr(
            invite::Column::Disabled,
            sea_orm::sea_query::Expr::value(disable),
        )
        .filter(invite::Column::Code.eq(code.code))
        .exec(&s.db)
        .await?;
    if result.rows_affected == 0 {
        return Err(Error::bad("邀请码不存在"));
    }
    Ok(Json(json!({"ok":true})))
}
async fn remove(
    State(s): State<AppState>,
    Extension(user): Extension<User>,
    Query(code): Query<Code>,
) -> Reply {
    admin(&user)?;
    let result = invite::Entity::delete_by_id(code.code).exec(&s.db).await?;
    if result.rows_affected == 0 {
        return Err(Error::bad("邀请码不存在"));
    }
    Ok(Json(json!({"ok":true})))
}
