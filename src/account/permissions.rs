use super::{Reply, User};
use crate::{
    AppState, Error,
    storage::{self, entities::viewer},
};
use axum::{Json, http::StatusCode};
use sea_orm::{DatabaseTransaction, EntityTrait, TransactionTrait};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn array<'a>(config: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>, Error> {
    if config["UserConfig"][key].is_null() {
        config["UserConfig"][key] = json!([]);
    }
    config["UserConfig"][key]
        .as_array_mut()
        .ok_or_else(|| Error::bad(format!("UserConfig.{key} 必须是数组")))
}
fn record<'a>(config: &'a mut Value, name: &str) -> Result<&'a mut Value, Error> {
    let list = array(config, "Users")?;
    let index = if let Some(i) = list.iter().position(|v| v["username"] == name) {
        i
    } else {
        list.push(json!({"username":name}));
        list.len() - 1
    };
    Ok(&mut list[index])
}
fn names(value: &Value) -> Result<Vec<String>, Error> {
    let list = value.as_array().ok_or_else(|| Error::bad("需要名称列表"))?;
    if list.len() > 1024 {
        return Err(Error::bad("名称过多"));
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .map(str::to_owned)
                .ok_or_else(|| Error::bad("无效名称"))
        })
        .collect()
}
fn optional_names(input: &Value) -> Result<Vec<String>, Error> {
    if input.is_null() {
        Ok(vec![])
    } else {
        names(input)
    }
}

fn source_keys(input: &Value) -> Result<Value, Error> {
    let mut keys = optional_names(input)?;
    keys.sort_unstable();
    keys.dedup();
    Ok(json!(keys))
}

pub(super) fn source_rules_revision(account: &viewer::Model, row: &Value) -> String {
    let snapshot = json!([
        account.username,
        account.created,
        account.admin,
        account.banned,
        row["enabledApis"],
        row["enabledEmbySources"],
        row["showAdultContent"],
        row["tags"],
    ]);
    format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()))
}

fn stale_rules() -> Error {
    Error(
        StatusCode::PRECONDITION_FAILED,
        "Source rules changed".into(),
    )
}
pub(super) async fn new_viewer(
    tx: &DatabaseTransaction,
    name: &str,
    group: Option<&str>,
) -> Result<(), Error> {
    let mut cfg = storage::locked_config(tx).await?;
    super::federation::bootstrap::close(tx).await?;
    let groups = if let Some(group) = group.filter(|g| !g.is_empty()) {
        vec![group.into()]
    } else {
        optional_names(&cfg["SiteConfig"]["DefaultUserTags"])?
    };
    if !groups.is_empty() {
        record(&mut cfg, name)?["tags"] = json!(groups);
        storage::save_config(tx, &cfg).await?;
    }
    Ok(())
}
pub(super) async fn delete_viewer(tx: &DatabaseTransaction, name: &str) -> Result<(), Error> {
    let mut cfg = storage::locked_config(tx).await?;
    array(&mut cfg, "Users")?.retain(|v| v["username"] != name);
    storage::save_config(tx, &cfg).await?;
    Ok(())
}
pub(super) async fn update(
    s: &AppState,
    operator: &User,
    action: &str,
    target: &str,
    opts: Value,
) -> Reply {
    let tx = s.db.begin().await?;
    let expected = opts.get("expectedRulesRevision");
    if action == "updateUserApis" {
        // Account deletion already locks the viewer before the configuration row.
        let mut viewers = [operator.username.as_str(), target];
        viewers.sort_unstable();
        storage::lock_viewer(&tx, viewers[0]).await?;
        if viewers[0] != viewers[1] {
            storage::lock_viewer(&tx, viewers[1]).await?;
        }
        if !viewer::Entity::find_by_id(&operator.username)
            .one(&tx)
            .await?
            .is_some_and(|v| !v.banned && (v.admin || v.username == s.owner))
        {
            return Err(Error::forbidden());
        }
    }
    let mut cfg = storage::locked_config(&tx).await?;
    if action == "userGroup" {
        if operator.username != s.owner {
            return Err(Error::forbidden());
        }
        edit_group(&mut cfg, &opts)?;
    } else {
        let targets = if action == "batchUpdateUserGroups" {
            names(&opts["usernames"])?
        } else {
            vec![target.to_owned()]
        };
        for name in targets {
            let account = viewer::Entity::find_by_id(&name)
                .one(&tx)
                .await?
                .ok_or_else(|| match expected {
                    Some(_) => stale_rules(),
                    None => Error::bad("用户不存在"),
                })?;
            if operator.username != s.owner && (name == s.owner || account.admin) {
                return Err(Error::forbidden());
            }
            if account.hash == super::parental::CHILD_VIEWER {
                return Err(Error::forbidden());
            }
            let p = record(&mut cfg, &name)?;
            if action == "updateUserApis" {
                if let Some(expected) = expected
                    && expected.as_str() != Some(source_rules_revision(&account, p).as_str())
                {
                    return Err(stale_rules());
                }
                p["enabledApis"] = source_keys(&opts["enabledApis"])?;
                if let Some(keys) = opts.get("enabledEmbySources") {
                    p["enabledEmbySources"] = source_keys(keys)?;
                }
                if let Some(adult) = opts.get("showAdultContent") {
                    if adult.is_null() {
                        if let Some(fields) = p.as_object_mut() {
                            fields.remove("showAdultContent");
                        }
                    } else if let Some(adult) = adult.as_bool() {
                        p["showAdultContent"] = adult.into();
                    } else {
                        return Err(Error::bad("Invalid adult content setting"));
                    }
                }
            } else {
                p["tags"] = json!(optional_names(&opts["userGroups"])?);
            }
        }
    }
    storage::save_config(&tx, &cfg).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true,"success":true})))
}
fn edit_group(cfg: &mut Value, opts: &Value) -> Result<(), Error> {
    let name = opts["groupName"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(|| Error::bad("无效用户组名称"))?;
    let tags = array(cfg, "Tags")?;
    let existing = tags.iter().position(|g| g["name"] == name);
    if let Some(expected) = opts.get("expectedGroup")
        && existing.map(|i| &tags[i]) != Some(expected)
    {
        return Err(stale_rules());
    }
    let mut data = json!({"name":name,"enabledApis":source_keys(&opts["enabledApis"])?});
    if let Some(keys) = opts.get("enabledEmbySources") {
        data["enabledEmbySources"] = source_keys(keys)?;
    } else if let Some(keys) = existing.and_then(|i| tags[i].get("enabledEmbySources")) {
        data["enabledEmbySources"] = keys.clone();
    }
    match opts.get("showAdultContent") {
        Some(Value::Null) => (),
        Some(value) if value.is_boolean() => data["showAdultContent"] = value.clone(),
        None => data["showAdultContent"] = false.into(),
        _ => return Err(Error::bad("Invalid adult content setting")),
    }

    match (opts["groupAction"].as_str(), existing) {
        (Some("add"), None) => tags.push(data),
        (Some("edit"), Some(i)) => tags[i] = data,
        (Some("delete"), Some(i)) => {
            tags.remove(i);
            for user in array(cfg, "Users")? {
                if let Some(t) = user["tags"].as_array_mut() {
                    t.retain(|g| g != name);
                }
            }
        }
        _ => return Err(Error::bad("用户组操作无效")),
    }
    Ok(())
}
