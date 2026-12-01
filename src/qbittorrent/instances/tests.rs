use super::*;
use serde_json::json;

fn stored() -> Stored {
    Stored {
        revision: token(),
        name: "Library".into(),
        endpoint: "https://test.local/prefix/".into(),
        username: "viewer".into(),
        password: "x".repeat(12),
        shared: false,
        enabled: true,
    }
}
fn update(record: &Stored) -> Update {
    Update {
        revision: record.revision.clone(),
        name: record.name.clone(),
        endpoint: record.endpoint.clone(),
        username: record.username.clone(),
        shared: true,
        enabled: true,
        password: None,
    }
}

#[test]
fn accepts_http_bases_and_rejects_credentials_queries_fragments_and_ambiguous_forms() {
    assert!(normalize_endpoint(&format!("http://nas/{}", "视".repeat(250))).is_err());
    for (value, want) in [
        ("HTTP://Example.org:80", "http://example.org/"),
        ("https://[::1]:8443/qbt", "https://[::1]:8443/qbt/"),
        ("http://nas/a%20b/", "http://nas/a%20b/"),
    ] {
        assert_eq!(normalize_endpoint(value).unwrap(), want);
    }
    for value in [
        "/webui",
        "ftp://nas",
        "http:///nas",
        "https://example@example.org/",
        "https://@nas/",
        "https://nas/?",
        "https://nas/#",
        "https://nas/a b",
        "https://nas\\other",
        "https://nas/a\nb",
    ] {
        assert!(normalize_endpoint(value).is_err(), "{value}");
    }
}

#[test]
fn changes_require_the_current_revision_and_explicit_credentials_at_a_new_destination() {
    for change in ["endpoint", "username"] {
        let old = stored();
        let mut patch = update(&old);
        if change == "endpoint" {
            patch.endpoint = "https://other.local/".into();
        } else {
            patch.username = "another-viewer".into();
        }
        assert!(matches!(
            patch.apply(old),
            Err(Error(StatusCode::BAD_REQUEST, _))
        ));
    }
    let old = stored();
    let mut patch = update(&old);
    patch.revision = token();
    assert!(matches!(
        patch.apply(old),
        Err(Error(StatusCode::CONFLICT, _))
    ));
    let old = stored();
    let rev = old.revision.clone();
    let saved = update(&old).apply(old).unwrap();
    assert_ne!(saved.revision, rev);
    assert_eq!(saved.password, "x".repeat(12));
    let mut patch = update(&saved);
    patch.endpoint = "http://nas/".into();
    patch.password = Some(String::new());
    assert!(patch.apply(saved).unwrap().password.is_empty());
}
#[test]
fn private_records_restore_only_with_valid_keys_and_canonical_fields_and_owner_view_hides_secrets()
{
    let id = token();
    let mut row = stored();
    assert!(row.visible(true));
    assert!(!row.visible(false));
    row.shared = true;
    assert!(row.visible(false));
    row.enabled = false;
    assert!(!row.visible(true));
    let value = serde_json::to_value(&row).unwrap();
    assert!(valid_backup_entry(&id, &value));
    assert!(!valid_backup_entry("user-defined-id", &value));
    for (field, bad) in [
        ("endpoint", json!("http://nas/?secret")),
        ("revision", json!("old")),
        ("secretCopy", json!(true)),
        ("name", json!("")),
    ] {
        let mut changed = value.clone();
        changed[field] = bad;
        assert!(!valid_backup_entry(&id, &changed));
    }
    let view = serde_json::to_value(row.owner_view(id)).unwrap();
    assert_eq!(view["hasPassword"], true);
    assert!(view.get("password").is_none());
    assert!(!view.to_string().contains(&"x".repeat(12)));
}
