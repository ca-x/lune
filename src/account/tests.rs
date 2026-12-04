use super::*;
use crate::storage;
use serde_json::json;

#[tokio::test]
async fn personal_records_keep_original_episode_count_and_isolate_users() -> anyhow::Result<()> {
    let db = storage::connect("sqlite::memory:").await?;
    create_fixture(&db, "first", "unused".into()).await?;
    let details =
        json!({"title":"春日", "source_name":"家", "index":1,"total_episodes":8,"save_time":1});
    library::save_media(
        &db,
        "first",
        library::Collection::Record,
        "home+1",
        details.clone(),
        None,
        None,
    )
    .await
    .expect("original playback record");
    let mut newer = details;
    newer["total_episodes"] = json!(12);
    newer["save_time"] = json!(2);
    library::save_media(
        &db,
        "first",
        library::Collection::Record,
        "home+1",
        newer,
        None,
        None,
    )
    .await
    .expect("updated playback record");
    let record = storage::item(&db, "first", "record", "home+1")
        .await?
        .expect("record saved");
    assert_eq!(record["original_episodes"], 8);
    assert!(
        storage::item(&db, "second", "record", "home+1")
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn search_history_trims_deduplicates_and_keeps_twenty_recent_terms() -> anyhow::Result<()> {
    let db = storage::connect("sqlite::memory:").await?;
    create_fixture(&db, "viewer", "unused".into()).await?;
    for i in 0..24 {
        library::remember_search(&db, "viewer", &format!("键{i}")).await?;
    }
    let history = library::remember_search(&db, "viewer", " 键8 ").await?;
    assert_eq!(history.len(), 20);
    assert_eq!(history[0], "键8");
    assert_eq!(history[1], "键23");
    assert_eq!(history.iter().filter(|word| *word == "键8").count(), 1);
    Ok(())
}

#[tokio::test]
async fn registration_requires_valid_invite_and_consumes_it_only_on_success() {
    use crate::storage::entities::invite;
    let db = storage::connect("sqlite::memory:").await.expect("database");
    invite::ActiveModel {
        code: Set("MOON".into()),
        creator: Set("owner".into()),
        created: Set(now()),
        expires: Set(now() + 86_400_000),
        uses: Set(0),
        max_uses: Set(1),
        disabled: Set(false),
        users: Set(json!([])),
    }
    .insert(&db)
    .await
    .expect("create invite");
    let tx = db.begin().await.expect("transaction");
    admin::redeem(&tx, " moon ", "first")
        .await
        .expect("redeemed");
    tx.rollback().await.expect("failed registration rolls back");
    let tx = db.begin().await.expect("transaction");
    admin::redeem(&tx, "MOON", "second")
        .await
        .expect("available again");
    tx.commit().await.expect("registration commit");
    let tx = db.begin().await.expect("transaction");
    assert!(admin::redeem(&tx, "MOON", "third").await.is_err());
    tx.rollback().await.expect("rollback");
    let invite = invite::Entity::find_by_id("MOON")
        .one(&db)
        .await
        .expect("read")
        .expect("invite");
    assert_eq!(invite.uses, 1);
    assert_eq!(invite.users, json!(["second"]));
}

#[tokio::test]
async fn ordinary_user_cannot_read_admin_and_banned_or_revoked_sessions_lose_access() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
        middleware,
    };
    use tower::ServiceExt;
    let state = AppState {
        db: storage::connect("sqlite::memory:").await.expect("database"),
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    create_fixture(&state.db, "viewer", "unused".into())
        .await
        .expect("viewer");
    let token = issue(&state.db, "viewer").await.expect("issue session");
    let app = routes()
        .route_layer(middleware::from_fn_with_state(state.clone(), require_user))
        .with_state(state.clone());
    let request = |url| {
        Request::builder()
            .uri(url)
            .header("Cookie", format!("user_auth={token}"))
            .body(Body::empty())
            .expect("request")
    };
    assert_eq!(
        app.clone()
            .oneshot(request("/api/admin/user"))
            .await
            .expect("response")
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(request("/api/favorites"))
            .await
            .expect("response")
            .status(),
        StatusCode::OK
    );
    viewer::Entity::update_many()
        .col_expr(
            viewer::Column::Banned,
            sea_orm::sea_query::Expr::value(true),
        )
        .filter(viewer::Column::Username.eq("viewer"))
        .exec(&state.db)
        .await
        .expect("ban");
    assert_eq!(
        app.clone()
            .oneshot(request("/api/favorites"))
            .await
            .expect("response")
            .status(),
        StatusCode::UNAUTHORIZED
    );
    revoke(&state.db, "viewer").await.expect("revoke");
    assert!(
        session::Entity::find()
            .one(&state.db)
            .await
            .expect("sessions")
            .is_none()
    );
}

#[tokio::test]
async fn http_register_login_group_scope_and_owner_rotation() {
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode},
        middleware,
    };
    use tower::ServiceExt;
    let state = AppState {
        db: storage::connect("sqlite::memory:").await.expect("database"),
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    initialize(&state, "first-secret")
        .await
        .expect("initialize");
    let app: Router = public_routes()
        .merge(routes().route_layer(middleware::from_fn_with_state(state.clone(), require_user)))
        .with_state(state.clone());
    let req = |method, url, data: Value, cookie: &str| {
        Request::builder()
            .method(method)
            .uri(url)
            .header("Content-Type", "application/json")
            .header("Cookie", cookie)
            .body(Body::from(data.to_string()))
            .expect("request")
    };
    let login = app
        .clone()
        .oneshot(req(
            Method::POST,
            "/api/login",
            json!({"username":"owner","password":"first-secret"}),
            "",
        ))
        .await
        .expect("login");
    assert_eq!(login.status(), StatusCode::OK);
    let owner_cookie = login.headers()["set-cookie"]
        .to_str()
        .expect("header")
        .split(';')
        .next()
        .expect("cookie");
    assert!(
        login.headers()["set-cookie"]
            .to_str()
            .expect("header")
            .contains("HttpOnly")
    );
    let reg=app.clone().oneshot(req(Method::POST,"/api/register",json!({"username":"visitor","password":"viewer-secret","confirmPassword":"viewer-secret"}),"")).await.expect("register");
    assert_eq!(reg.status(), StatusCode::OK);
    let cookie = reg.headers()["set-cookie"]
        .to_str()
        .expect("header")
        .split(';')
        .next()
        .expect("cookie");
    let session = app
        .clone()
        .oneshot(req(Method::GET, "/api/session", Value::Null, cookie))
        .await
        .expect("session");
    let body: Value =
        serde_json::from_slice(&to_bytes(session.into_body(), 1024).await.expect("body"))
            .expect("payload");
    assert_eq!(body["role"], "user");
    for body in [
        json!({"action":"userGroup","groupAction":"add","groupName":"儿童","enabledApis":["family"]}),
        json!({"action":"updateUserGroups","targetUsername":"visitor","userGroups":["儿童"]}),
    ] {
        let r = app
            .clone()
            .oneshot(req(Method::POST, "/api/admin/user", body, owner_cookie))
            .await
            .expect("group update");
        assert_eq!(r.status(), StatusCode::OK);
    }
    let cfg = state.config().await.expect("read config");
    assert_eq!(cfg["UserConfig"]["Users"][0]["tags"], json!(["儿童"]));
    let resolved = Deployment {
        username: Some("visitor".into()),
        secret: Some("ignored-secret".into()),
        reset: false,
    }
    .resolve(&state)
    .await
    .expect("restart");
    assert_eq!(resolved, "owner");
    let existing = app
        .clone()
        .oneshot(req(Method::GET, "/api/session", Value::Null, owner_cookie))
        .await
        .unwrap();
    assert_eq!(existing.status(), StatusCode::OK);
    let recover = |name: &str| Deployment {
        username: Some(name.into()),
        secret: Some("rotated-secret".into()),
        reset: true,
    };
    assert!(recover("missing").resolve(&state).await.is_err());
    assert_eq!(recover("visitor").resolve(&state).await.unwrap(), "owner");
    let model = viewer::Entity::find_by_id("visitor")
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    assert!(!model.admin && !model.banned);
    assert!(verify("rotated-secret".into(), model.hash).await.unwrap());
    let next = issue(&state.db, "visitor").await.unwrap();
    assert_eq!(recover("visitor").resolve(&state).await.unwrap(), "owner");
    let retained = app
        .clone()
        .oneshot(req(
            Method::GET,
            "/api/session",
            Value::Null,
            &format!("user_auth={next}"),
        ))
        .await
        .unwrap();
    assert_eq!(retained.status(), StatusCode::OK);
    assert_eq!(recover("owner").resolve(&state).await.unwrap(), "owner");
    let r = app
        .clone()
        .oneshot(req(Method::GET, "/api/session", Value::Null, owner_cookie))
        .await
        .expect("session after owner rotation");
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let logged_out = app
        .clone()
        .oneshot(req(Method::POST, "/api/logout", Value::Null, cookie))
        .await
        .expect("logout");
    assert_eq!(logged_out.status(), StatusCode::OK);
    let r = app
        .oneshot(req(Method::GET, "/api/session", Value::Null, cookie))
        .await
        .expect("session after logout");
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

mod contracts;
