use super::{Reply, User};
use crate::{
    AppState, Error,
    storage::{self, entities::viewer},
};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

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

const OIDC_DEFAULTS: &str = "DefaultOidcAccess";
pub(crate) const OIDC_SOURCE_DEFAULTS: &str = "oidcSourceDefaults";

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum SourceScope {
    #[default]
    All,
    Selected,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OidcDefaults {
    source_scope: SourceScope,
    #[serde(default)]
    enabled_apis: Vec<String>,
    #[serde(default)]
    enabled_emby_sources: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
}

impl OidcDefaults {
    fn parse(value: &Value) -> Result<Self, Error> {
        let mut rules: Self = serde_json::from_value(value.clone())
            .map_err(|_| Error::bad("Invalid default OIDC source rules"))?;
        for keys in [
            &mut rules.enabled_apis,
            &mut rules.enabled_emby_sources,
            &mut rules.tags,
        ] {
            if keys.len() > 1024 || keys.iter().any(|key| key.is_empty() || key.len() > 256) {
                return Err(Error::bad("Invalid default OIDC source rules"));
            }
            keys.sort_unstable();
            keys.dedup();
        }
        if rules.source_scope == SourceScope::All {
            rules.enabled_apis.clear();
            rules.enabled_emby_sources.clear();
        }
        Ok(rules)
    }

    fn load(config: &Value) -> Result<Self, Error> {
        match config["UserConfig"].get(OIDC_DEFAULTS) {
            Some(value) => Self::parse(value),
            None => Ok(Self {
                tags: optional_names(&config["SiteConfig"]["DefaultUserTags"])?,
                ..Self::default()
            }),
        }
    }
}

pub(crate) fn validate_oidc_defaults(config: &Value) -> Result<(), Error> {
    if let Some(value) = config["UserConfig"].get(OIDC_DEFAULTS) {
        OidcDefaults::parse(value)?;
    }
    Ok(())
}

fn oidc_defaults_revision(config: &Value) -> String {
    let snapshot = match config["UserConfig"].get(OIDC_DEFAULTS) {
        Some(saved) => json!(["explicit", saved]),
        None => json!(["legacy", config["SiteConfig"]["DefaultUserTags"]]),
    };
    format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()))
}

pub(super) fn oidc_defaults(config: &Value) -> Result<(Value, String), Error> {
    Ok((
        json!(OidcDefaults::load(config)?),
        oidc_defaults_revision(config),
    ))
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
        row[OIDC_SOURCE_DEFAULTS],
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
    oidc: bool,
) -> Result<(), Error> {
    let mut cfg = storage::locked_config(tx).await?;
    let defaults = oidc.then(|| OidcDefaults::load(&cfg)).transpose()?;
    let groups = if let Some(group) = group.filter(|g| !g.is_empty()) {
        validate_groups(&cfg, &[group.to_owned()])?;
        vec![group.into()]
    } else if let Some(rules) = &defaults {
        rules.tags.clone()
    } else {
        optional_names(&cfg["SiteConfig"]["DefaultUserTags"])?
    };
    let restricted = defaults.filter(|rules| rules.source_scope == SourceScope::Selected);
    if !groups.is_empty() || restricted.is_some() {
        let record = record(&mut cfg, name)?;
        if !groups.is_empty() {
            record["tags"] = json!(groups);
        }
        if let Some(rules) = restricted {
            record[OIDC_SOURCE_DEFAULTS] = json!({"enabledApis":rules.enabled_apis,"enabledEmbySources":rules.enabled_emby_sources});
        }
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
    headers: &HeaderMap,
    action: &str,
    target: &str,
    opts: Value,
) -> Reply {
    let tx = s.db.begin().await?;
    if tx.get_database_backend() == DbBackend::Sqlite {
        tx.execute_unprepared("UPDATE settings SET key=key WHERE 0")
            .await?;
    }
    let expected = opts.get("expectedRulesRevision");
    let targets = match action {
        "userGroup" | "updateOidcDefaults" => vec![],
        "batchUpdateUserGroups" => names(&opts["usernames"])?,
        _ => vec![target.to_owned()],
    };
    let mut lock_keys: Vec<_> = targets.iter().map(String::as_str).collect();
    lock_keys.push(&operator.username);
    lock_keys.sort_unstable();
    lock_keys.dedup();
    for key in lock_keys {
        storage::lock_viewer(&tx, key).await?;
    }
    super::lock_live_session(&tx, &operator.username, headers).await?;
    if !viewer::Entity::find_by_id(&operator.username)
        .one(&tx)
        .await?
        .is_some_and(|v| {
            !v.banned
                && v.hash != super::parental::CHILD_VIEWER
                && (v.admin || v.username == s.owner)
        })
    {
        return Err(Error::forbidden());
    }
    let mut cfg = storage::locked_config(&tx).await?;
    if matches!(action, "userGroup" | "updateOidcDefaults") {
        if operator.username != s.owner {
            return Err(Error::forbidden());
        }
        if action == "userGroup" {
            let mut updated = cfg.clone();
            edit_group(&mut updated, &opts)?;
            s.licenses.check_group_change(&cfg, &updated)?;
            cfg = updated;
        } else {
            edit_oidc_defaults(&mut cfg, &opts)?;
        }
    } else {
        let groups = if action == "updateUserApis" {
            vec![]
        } else {
            let mut groups = optional_names(&opts["userGroups"])?;
            check_expected_groups(&cfg, opts.get("expectedGroups"))?;
            validate_groups(&cfg, &groups)?;
            groups.sort_unstable();
            groups.dedup();
            groups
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
            if let Some(expected) = expected
                && expected.as_str() != Some(source_rules_revision(&account, p).as_str())
            {
                return Err(stale_rules());
            }
            if action == "updateUserApis" {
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
                p["tags"] = json!(groups);
            }
        }
    }
    storage::save_config(&tx, &cfg).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true,"success":true})))
}

fn validate_groups(config: &Value, names: &[String]) -> Result<(), Error> {
    let groups = config["UserConfig"]["Tags"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if names
        .iter()
        .any(|name| !groups.iter().any(|group| group["name"] == *name))
    {
        return Err(Error::bad("Unknown user group"));
    }
    Ok(())
}

fn check_expected_groups(config: &Value, expected: Option<&Value>) -> Result<(), Error> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let existing = config["UserConfig"]["Tags"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if expected
        .as_array()
        .is_none_or(|rows| rows.iter().any(|row| !existing.contains(row)))
    {
        return Err(stale_rules());
    }
    Ok(())
}

fn edit_oidc_defaults(config: &mut Value, opts: &Value) -> Result<(), Error> {
    if opts["expectedOidcDefaultsRevision"].as_str()
        != Some(oidc_defaults_revision(config).as_str())
    {
        return Err(stale_rules());
    }
    let rules = OidcDefaults::parse(&opts["oidcDefaults"])?;
    check_expected_groups(config, opts.get("expectedGroups"))?;
    validate_groups(config, &rules.tags)?;
    config["UserConfig"][OIDC_DEFAULTS] = json!(rules);
    Ok(())
}

fn edit_group(cfg: &mut Value, opts: &Value) -> Result<(), Error> {
    let name = opts["groupName"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(|| Error::bad("无效用户组名称"))?;
    let tags = array(cfg, "Tags")?;
    let existing = tags.iter().position(|g| g["name"] == name);
    if let Some(expected) = opts.get("expectedGroup")
        && existing.map(|i| &tags[i]) != (!expected.is_null()).then_some(expected)
    {
        return Err(stale_rules());
    }
    if opts["groupAction"] == "delete" {
        let Some(index) = existing else {
            return Err(Error::bad("用户组操作无效"));
        };
        tags.remove(index);
        let members = array(cfg, "Users")?;
        if let Some(expected) = opts.get("expectedMembers") {
            let current: HashSet<_> = members
                .iter()
                .filter(|user| {
                    user["tags"]
                        .as_array()
                        .is_some_and(|tags| tags.iter().any(|group| group == name))
                })
                .filter_map(|user| user["username"].as_str())
                .collect();
            let expected: Option<HashSet<_>> = expected
                .as_array()
                .and_then(|rows| rows.iter().map(Value::as_str).collect());
            if expected.as_ref() != Some(&current) {
                return Err(stale_rules());
            }
        }
        for user in members {
            if let Some(t) = user["tags"].as_array_mut() {
                t.retain(|g| g != name);
            }
        }
        for path in [
            "/SiteConfig/DefaultUserTags",
            "/UserConfig/DefaultOidcAccess/tags",
        ] {
            if let Some(tags) = cfg.pointer_mut(path).and_then(Value::as_array_mut) {
                tags.retain(|group| group != name);
            }
        }
        return Ok(());
    }
    let mut data = existing.map_or_else(|| json!({"name":name}), |i| tags[i].clone());
    data["enabledApis"] = source_keys(&opts["enabledApis"])?;
    if let Some(keys) = opts.get("enabledEmbySources") {
        data["enabledEmbySources"] = source_keys(keys)?;
    }
    match opts.get("showAdultContent") {
        Some(Value::Null) => {
            if let Some(fields) = data.as_object_mut() {
                fields.remove("showAdultContent");
            }
        }
        Some(value) if value.is_boolean() => data["showAdultContent"] = value.clone(),
        None if existing.is_none() => data["showAdultContent"] = false.into(),
        None => (),
        _ => return Err(Error::bad("Invalid adult content setting")),
    }

    match (opts["groupAction"].as_str(), existing) {
        (Some("add"), None) => tags.push(data),
        (Some("edit"), Some(i)) => tags[i] = data,
        _ => return Err(Error::bad("用户组操作无效")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SourceAccess;

    #[tokio::test]
    async fn group_limit_serializes_creates_and_applies_to_configuration_replacement() {
        use axum::{
            body::Body,
            http::{Request, header},
        };
        use tower::ServiceExt;

        let state = AppState {
            db: storage::connect("sqlite::memory:").await.unwrap(),
            owner: "owner".into(),
            http: Default::default(),
            catalog: Default::default(),
            rooms: Default::default(),
            licenses: Default::default(),
            plugins: crate::plugins::Runtime::start().await.unwrap(),
        };
        let name = &state.owner;
        super::super::create_fixture(&state.db, name, "owner-fixture".into())
            .await
            .unwrap();
        storage::seed_config(
            &state.db,
            json!({"UserConfig":{"Tags":[{"name":"one"},{"name":"two"}]}}),
        )
        .await
        .unwrap();
        let cookie = format!(
            "user_auth={}",
            super::super::issue(&state.db, name).await.unwrap()
        );
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        let owner = User {
            admin: true,
            role: "owner",
            username: name.clone(),
        };
        let add = |group| {
            update(
                &state,
                &owner,
                &headers,
                "userGroup",
                "",
                json!({"groupAction":"add","groupName":group}),
            )
        };
        let (third, fourth) = tokio::join!(add("three"), add("four"));
        assert_ne!(third.is_ok(), fourth.is_ok());
        assert_eq!(
            third.err().or_else(|| fourth.err()).unwrap().1,
            "LICENSE_GROUP_LIMIT"
        );
        let mut config = state.config().await.unwrap();
        let tags = array(&mut config, "Tags").unwrap();
        assert_eq!(tags.len(), 3);
        tags.push(json!({"name":"extra"}));
        let app = crate::app(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/admin/config_file")
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(config.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn selected_oidc_defaults_are_snapshotted_and_deny_empty_categories() {
        let db = storage::connect("sqlite::memory:").await.unwrap();
        let config = json!({"SiteConfig":{"ShowAdultContent":false},"UserConfig":{
            "DefaultOidcAccess":{"sourceScope":"selected","enabledApis":["safe","rated"]},
            "Tags":[{"name":"library","enabledApis":["rated"],"showAdultContent":true}]
        }});
        storage::seed_config(&db, config).await.unwrap();
        let tx = db.begin().await.unwrap();
        new_viewer(&tx, "oidc", None, true).await.unwrap();
        new_viewer(&tx, "local", None, false).await.unwrap();
        let mut config = storage::locked_config(&tx).await.unwrap();
        // Editing defaults applies to the next registration and preserves prior grants.
        config["UserConfig"][OIDC_DEFAULTS] = json!({"sourceScope":"all"});
        storage::save_config(&tx, &config).await.unwrap();
        new_viewer(&tx, "later", None, true).await.unwrap();
        tx.commit().await.unwrap();
        let mut config = storage::config(&db).await.unwrap().unwrap();
        let scoped = SourceAccess::new(&config, "oidc");
        assert!(scoped.permits("safe", false));
        assert!(!scoped.permits("rated", true));
        assert!(!scoped.permits("other", false));
        assert!(!scoped.permits_emby("library", false));
        assert!(!scoped.permits_personal());
        for name in ["local", "later"] {
            let open = SourceAccess::new(&config, name);
            assert!(open.permits("other", false));
            assert!(open.permits_emby("library", false));
            assert!(!open.permits("rated", true));
            assert!(open.permits_personal());
        }
        config["UserConfig"]["Users"][0]["tags"] = json!(["library"]);
        let from_group = SourceAccess::new(&config, "oidc");
        assert!(from_group.permits("rated", true));
        assert!(!from_group.permits("safe", false));
        assert!(!from_group.permits_emby("library", false));
    }

    #[test]
    fn editing_new_viewer_defaults_rechecks_group_and_revision() {
        let mut config = json!({"UserConfig":{"Tags":[{"name":"club","showAdultContent":false}]}});
        let mut request = json!({"expectedOidcDefaultsRevision":oidc_defaults_revision(&config),
            "expectedGroups":[config["UserConfig"]["Tags"][0]],
            "oidcDefaults":{"sourceScope":"selected","enabledApis":["club","club"],"tags":["club"]}});
        config["UserConfig"]["Tags"][0]["showAdultContent"] = true.into();
        assert_eq!(
            edit_oidc_defaults(&mut config, &request).unwrap_err().0,
            StatusCode::PRECONDITION_FAILED
        );
        request["expectedGroups"] = json!([config["UserConfig"]["Tags"][0]]);
        edit_oidc_defaults(&mut config, &request).unwrap();
        assert_eq!(
            config["UserConfig"][OIDC_DEFAULTS]["enabledApis"],
            json!(["club"])
        );
        assert_eq!(
            edit_oidc_defaults(&mut config, &request).unwrap_err().0,
            StatusCode::PRECONDITION_FAILED
        );
    }

    #[test]
    fn group_changes_preserve_extra_fields_and_remove_references() {
        let mut config = json!({"UserConfig":{
            "Tags":[{"name":"club","externalField":"keep"}],
            "Users":[{"username":"sam","tags":["club","family"]}],
            "DefaultOidcAccess":{"sourceScope":"all","tags":["club"]}
        },"SiteConfig":{"DefaultUserTags":["club"]}});
        edit_group(
            &mut config,
            &json!({"groupAction":"edit","groupName":"club","enabledApis":["film"]}),
        )
        .unwrap();
        assert_eq!(config["UserConfig"]["Tags"][0]["externalField"], "keep");
        let rejected = edit_group(
            &mut config.clone(),
            &json!({"groupAction":"delete","groupName":"club","expectedMembers":[]}),
        );
        assert_eq!(rejected.unwrap_err().0, StatusCode::PRECONDITION_FAILED);
        edit_group(
            &mut config,
            &json!({"groupAction":"delete","groupName":"club","expectedMembers":["sam"]}),
        )
        .unwrap();
        assert_eq!(config["UserConfig"]["Users"][0]["tags"], json!(["family"]));
        assert_eq!(config["UserConfig"][OIDC_DEFAULTS]["tags"], json!([]));
        assert_eq!(config["SiteConfig"]["DefaultUserTags"], json!([]));
    }
}
