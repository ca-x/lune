use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
    response::Response,
};
use tower::ServiceExt;

const PHRASE: &str = "snapshot fixture";
const FIXTURE_PASSWORD: &str = "test-fixture";
const EMBY_FIXTURE_KEY: &str = "emby-fixture-token";
const ALICE_VIEWS: &str = "/api/user/view-preferences?expectedUser=alice";

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
    status: StatusCode,
) -> Response {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("Cookie", cookie)
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), status, "request to {path}");
    response
}
async fn get(app: &Router, path: &str, cookie: &str) -> Value {
    let r = call(app, Method::GET, path, cookie, Value::Null, StatusCode::OK).await;
    serde_json::from_slice(&to_bytes(r.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn sqlite_access_retries_and_restore() {
    contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires LUNE_TEST_POSTGRES_URL with permission to create a temporary schema"]
async fn postgres_access_retries_and_restore() {
    let address = std::env::var("LUNE_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(&address).await.unwrap();
    let schema = format!("lune_test_{:016x}", rand::random::<u64>());
    db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut uri = url::Url::parse(&address).unwrap();
    uri.query_pairs_mut()
        .append_pair("options", &format!("-c search_path={schema}"));
    contract(uri.as_str()).await;
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

async fn contract(uri: &str) {
    use axum::http::StatusCode as S;
    let state = AppState {
        db: storage::connect(uri).await.unwrap(),
        http: Default::default(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let hash = hash_secret(FIXTURE_PASSWORD.into()).await.unwrap();
    for name in ["owner", "staff", "alice", "bob"] {
        create_fixture(&state.db, name, hash.clone()).await.unwrap();
    }
    viewer::Entity::update_many()
        .col_expr(viewer::Column::Admin, sea_orm::sea_query::Expr::value(true))
        .filter(viewer::Column::Username.eq("staff"))
        .exec(&state.db)
        .await
        .unwrap();
    let config = json!({
        "SiteConfig":{"TMDBApiKey":"private-fixture-key"},
        "UserConfig":{"Users":[{"username":"alice","enabledApis":["library"]}]},
        "api_site":{"library":{"api":"https://family.example/"},"extra":{"api":"https://other.example/"}},
        "emby":{"sources":[
            {"id":"library","name":"Archive","url":"http://127.0.0.1:9/","user_id":"fixture","api_key":EMBY_FIXTURE_KEY,"is_adult":true},
            {"id":"family","name":"Family","url":"http://127.0.0.1:9/","user_id":"fixture","api_key":EMBY_FIXTURE_KEY}
        ]},
        "tvbox":{"enabled":true,"device_token":"test-only-device-token-with-over-32-bytes","public_url":"https://fixture.example"}
    });
    storage::save_config(&state.db, &config).await.unwrap();
    let app = crate::app(state.clone());
    let db = &state.db;
    let cookie = |name| async move { format!("user_auth={}", issue(db, name).await.unwrap()) };
    let (owner, staff, alice, bob) = tokio::join!(
        cookie("owner"),
        cookie("staff"),
        cookie("alice"),
        cookie("bob")
    );
    for path in [
        "/api/favorites",
        "/api/admin/config_file",
        "/api/sources",
        "/api/watch-room/config",
        "/api/discovery/providers",
        "/api/emby/sources",
        "/api/player-tools/capabilities",
        "/api/media/relay/example/stream.mp4",
    ] {
        call(&app, Method::GET, path, "", Value::Null, S::UNAUTHORIZED).await;
    }
    assert!(
        !get(&app, "/api/server-config", "")
            .await
            .to_string()
            .contains("private-fixture-key")
    );
    assert_eq!(
        get(&app, "/api/admin/config_file", &owner).await["SiteConfig"]["TMDBApiKey"],
        "private-fixture-key"
    );
    assert_eq!(
        get(&app, "/api/tvbox/status", &alice).await["sites"],
        json!([{"id":"library","name":"library"}])
    );
    for role in [&alice, &staff] {
        call(
            &app,
            Method::GET,
            "/api/admin/config_file",
            role,
            Value::Null,
            S::FORBIDDEN,
        )
        .await;
        for path in [
            "/api/admin/data_migration/export",
            "/api/admin/data_migration/import",
        ] {
            call(&app, Method::POST, path, role, json!({}), S::FORBIDDEN).await;
        }
    }
    call(
        &app,
        Method::GET,
        "/api/admin/user",
        &alice,
        Value::Null,
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::GET,
        "/api/admin/user",
        &staff,
        Value::Null,
        S::OK,
    )
    .await;
    call(
        &app,
        Method::POST,
        "/api/admin/user",
        &staff,
        json!({"action":"setAdmin","targetUsername":"bob"}),
        S::FORBIDDEN,
    )
    .await;
    let mut base = json!({"title":"Film","source_name":"Home","save_time":100,"play_time":10,"index":1,"total_episodes":3});
    call(
        &app,
        Method::POST,
        "/api/playrecords",
        &bob,
        json!({"key":"home+1","expectedUser":"alice","record":base}),
        S::CONFLICT,
    )
    .await;
    for (kind, path) in [
        ("favorite", "/api/favorites"),
        ("record", "/api/playrecords"),
    ] {
        let save = |value: Value| {
            call(
                &app,
                Method::POST,
                path,
                &alice,
                json!({"key":"home+1",kind:value}),
                S::OK,
            )
        };
        let mut newer = base.clone();
        newer["save_time"] = json!(200);
        newer["play_time"] = json!(25);
        tokio::join!(save(base.clone()), save(newer.clone()));
        tokio::join!(save(base.clone()), save(newer.clone()));
        assert_eq!(get(&app, path, &alice).await["home+1"]["play_time"], 25);
        assert_eq!(get(&app, path, &bob).await, json!({}));
        let params = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("key", "home+1")
            .append_pair("save_time", "201")
            .finish();
        let deletion = format!("{path}?{params}");
        call(&app, Method::DELETE, &deletion, &alice, Value::Null, S::OK).await;
        save(newer.clone()).await;
        assert_eq!(get(&app, path, &alice).await, json!({}));
        newer["save_time"] = json!(202);
        save(newer).await;
        call(&app, Method::DELETE, &deletion, &alice, Value::Null, S::OK).await;
        assert_eq!(get(&app, path, &alice).await["home+1"]["save_time"], 202);
    }
    versioned_deletes(&app, &bob).await;
    let other_device = cookie("bob").await;
    concurrent_episode_history(&app, db, &bob, &other_device).await;
    let stats = "/api/user/my-stats";
    let before = get(&app, stats, &alice).await;
    assert_eq!(before["totalWatchTime"], 50.0);
    assert_eq!(before["totalPlays"], 2);
    let delta = json!({"timestamp":501,"movieKey":"home+1","watchTime":6});
    let add = |v: Value| call(&app, Method::POST, stats, &alice, v, S::OK);
    tokio::join!(add(delta.clone()), add(delta.clone()));
    add(json!({"timestamp":500,"movieKey":"home+1","watchTime":3})).await;
    let count = get(&app, stats, &alice).await;
    assert_eq!(count["totalWatchTime"], 59.0);
    assert_eq!(count["lastPlayTime"], 501);
    let login = || {
        call(
            &app,
            Method::PUT,
            stats,
            &alice,
            json!({"loginTime":400}),
            S::OK,
        )
    };
    tokio::join!(login(), login());
    assert_eq!(get(&app, stats, &alice).await["loginCount"], 1);
    add(json!({"timestamp":700,"movieKey":"all","watchTime":40,"isRecalculation":true})).await;
    add(delta).await;
    assert_eq!(get(&app, stats, &alice).await["totalWatchTime"], 40.0);
    let allowed_emby = playback_rules(&app, &owner, &staff, &alice, &bob).await;
    view_choices(&app, &owner, &staff, &alice, &bob).await;
    let history_entries = storage::items(db, "alice", super::super::watch_history::KIND)
        .await
        .unwrap();
    assert!(!history_entries.is_empty());
    let backup = call(
        &app,
        Method::POST,
        "/api/admin/data_migration/export",
        &owner,
        json!({"password":PHRASE}),
        S::OK,
    )
    .await;
    let bytes = to_bytes(backup.into_body(), 8 * 1024 * 1024).await.unwrap();
    call(
        &app,
        Method::PATCH,
        ALICE_VIEWS,
        &alice,
        json!({"setting":"catalogView","mode":null}),
        S::OK,
    )
    .await;
    assert_eq!(
        get(&app, ALICE_VIEWS, &alice).await["catalogView"],
        Value::Null
    );
    base["save_time"] = json!(1000);
    call(
        &app,
        Method::POST,
        "/api/favorites",
        &alice,
        json!({"key":"after+backup","favorite":base}),
        S::OK,
    )
    .await;
    let params = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("key", "after+backup")
        .append_pair("versioned", "true")
        .finish();
    let revision = get(&app, &format!("/api/favorites?{params}"), &alice).await["revision"].clone();
    let broken = super::super::backup::tests::unowned_entry(&bytes, PHRASE);
    restore_with_queued_write(&app, &owner, &alice, &broken, S::BAD_REQUEST, S::OK).await;
    assert_eq!(
        get(&app, "/api/favorites", &alice).await["after+backup"]["save_time"],
        1000
    );
    restore_with_queued_write(&app, &owner, &alice, &bytes, S::OK, S::UNAUTHORIZED).await;
    call(
        &app,
        Method::GET,
        "/api/favorites",
        &alice,
        Value::Null,
        S::UNAUTHORIZED,
    )
    .await;
    let fresh_cookie = cookie("alice").await;
    assert_eq!(
        storage::items(db, "alice", super::super::watch_history::KIND)
            .await
            .unwrap(),
        history_entries
    );
    assert_eq!(
        get(&app, ALICE_VIEWS, &fresh_cookie).await,
        json!({"catalogView":"standard","playerView":"standard"})
    );
    assert_eq!(
        get(&app, "/api/server-config", "").await["viewDefaults"],
        json!({"catalogView":"posters","playerView":"compact"})
    );
    call(
        &app,
        Method::POST,
        "/api/favorites",
        &fresh_cookie,
        json!({"key":"after+backup","favorite":base,"revision":revision}),
        S::PRECONDITION_FAILED,
    )
    .await;
    let restored = get(&app, "/api/favorites", &fresh_cookie).await;
    assert!(restored.get("after+backup").is_none());
    assert!(restored.get("during+restore").is_none());
    assert_eq!(restored["home+1"]["save_time"], 202);
    assert_eq!(
        get(&app, "/api/emby/sources", &fresh_cookie).await,
        allowed_emby
    );
    name_changes(
        &app,
        [
            &cookie("owner").await,
            &cookie("staff").await,
            &fresh_cookie,
            &cookie("bob").await,
        ],
    )
    .await;
}

async fn view_choices(app: &Router, owner: &str, staff: &str, alice: &str, bob: &str) {
    use axum::http::StatusCode as S;
    let site = "/api/admin/site";
    assert_eq!(
        get(app, "/api/server-config", "").await["viewDefaults"],
        json!({"catalogView":"standard","playerView":"standard"})
    );
    assert_eq!(
        get(app, "/api/server-config", "").await["EpisodeWatchedPercent"],
        90
    );
    for invalid in [json!(0), json!(101), json!(90.5), json!("95")] {
        call(
            app,
            Method::POST,
            site,
            owner,
            json!({"EpisodeWatchedPercent":invalid}),
            S::BAD_REQUEST,
        )
        .await;
    }
    let defaults =
        json!({"CatalogView":"posters","PlayerView":"compact","EpisodeWatchedPercent":95});
    for user in [staff, alice] {
        call(
            app,
            Method::POST,
            site,
            user,
            defaults.clone(),
            S::FORBIDDEN,
        )
        .await;
    }
    call(
        app,
        Method::POST,
        site,
        owner,
        json!({"CatalogView":"compact"}),
        S::BAD_REQUEST,
    )
    .await;
    call(app, Method::POST, site, owner, defaults, S::OK).await;
    assert_eq!(
        get(app, "/api/server-config", "").await["EpisodeWatchedPercent"],
        95
    );
    call(
        app,
        Method::GET,
        ALICE_VIEWS,
        "",
        Value::Null,
        S::UNAUTHORIZED,
    )
    .await;
    call(app, Method::GET, ALICE_VIEWS, bob, Value::Null, S::CONFLICT).await;
    call(
        app,
        Method::PATCH,
        ALICE_VIEWS,
        bob,
        json!({"setting":"catalogView","mode":"posters"}),
        S::CONFLICT,
    )
    .await;
    for invalid in [
        json!({"setting":"catalogView","mode":"compact"}),
        json!({"setting":"catalogView"}),
    ] {
        call(
            app,
            Method::PATCH,
            ALICE_VIEWS,
            alice,
            invalid,
            S::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let save = |setting: &str| {
        call(
            app,
            Method::PATCH,
            ALICE_VIEWS,
            alice,
            json!({"setting":setting,"mode":"standard"}),
            S::OK,
        )
    };
    tokio::join!(save("catalogView"), save("playerView"));
    assert_eq!(
        get(app, ALICE_VIEWS, alice).await,
        json!({"catalogView":"standard","playerView":"standard"})
    );
    assert_eq!(
        get(app, "/api/user/view-preferences?expectedUser=bob", bob).await,
        json!({"catalogView":null,"playerView":null})
    );
}

async fn name_changes(app: &Router, [owner, staff, alice, bob]: [&str; 4]) {
    use axum::http::StatusCode as S;
    const PROFILE: &str = "/api/user/profile";
    const RENAME: &str = "/api/user/profile/username";
    const MEMBERS: &str = "/api/admin/user";
    const LOGIN: &str = "/api/login";
    let rename = |cookie: &str, name: &str| {
        app.clone().oneshot(
            Request::put(RENAME)
                .header("Cookie", cookie)
                .header("Content-Type", "application/json")
                .body(Body::from(json!({"username":name}).to_string()))
                .unwrap(),
        )
    };
    assert_eq!(rename(alice, "alice").await.unwrap().status(), S::OK);
    assert_eq!(rename(alice, "owner").await.unwrap().status(), S::CONFLICT);
    assert_eq!(
        rename(owner, "other_owner").await.unwrap().status(),
        S::FORBIDDEN
    );
    assert_eq!(get(app, PROFILE, alice).await["canRename"], true);

    let (a, b) = tokio::join!(rename(alice, "teal_pear"), rename(bob, "teal_pear"));
    let (winner, loser, winning_key) = match (a.unwrap().status(), b.unwrap().status()) {
        (S::OK, S::CONFLICT) => (alice, bob, "alice"),
        (S::CONFLICT, S::OK) => (bob, alice, "bob"),
        pair => panic!("one name assignment must commit: {pair:?}"),
    };
    assert_eq!(get(app, PROFILE, winner).await["canRename"], false);
    assert_eq!(get(app, PROFILE, loser).await["canRename"], true);
    assert_eq!(rename(winner, "teal_pear").await.unwrap().status(), S::OK);
    assert_eq!(
        rename(winner, "berry_azure").await.unwrap().status(),
        S::CONFLICT
    );

    let (a, b) = tokio::join!(rename(loser, "blue_plum"), rename(loser, "jade_mango"));
    assert!(matches!(
        (a.unwrap().status(), b.unwrap().status()),
        (S::OK, S::CONFLICT) | (S::CONFLICT, S::OK)
    ));
    assert_eq!(get(app, PROFILE, loser).await["canRename"], false);
    let login = |name: &str| json!({"username":name,"password":FIXTURE_PASSWORD});
    call(
        app,
        Method::POST,
        LOGIN,
        "",
        login(winning_key),
        S::UNAUTHORIZED,
    )
    .await;
    call(app, Method::POST, LOGIN, "", login("teal_pear"), S::OK).await;
    let members = get(app, MEMBERS, owner).await;
    let original = members["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["username"] == winning_key)
        .unwrap();
    let edit = |key: &str, name: &str| json!({"action":"renameUser","targetUsername":key,"newUsername":name});
    call(
        app,
        Method::POST,
        MEMBERS,
        loser,
        edit(winning_key, "red_fig"),
        S::FORBIDDEN,
    )
    .await;
    call(
        app,
        Method::POST,
        MEMBERS,
        staff,
        edit("owner", "red_fig"),
        S::BAD_REQUEST,
    )
    .await;
    call(
        app,
        Method::POST,
        MEMBERS,
        staff,
        edit(winning_key, "red_fig"),
        S::OK,
    )
    .await;
    let mut stale = edit(winning_key, "amber_apple");
    stale["expectedTarget"] = original.clone();
    call(app, Method::POST, MEMBERS, owner, stale, S::CONFLICT).await;
    call(
        app,
        Method::POST,
        MEMBERS,
        owner,
        edit(winning_key, "amber_apple"),
        S::OK,
    )
    .await;
    call(
        app,
        Method::POST,
        MEMBERS,
        owner,
        edit(winning_key, "ivory_lemon"),
        S::OK,
    )
    .await;
    call(
        app,
        Method::POST,
        LOGIN,
        "",
        login("teal_pear"),
        S::UNAUTHORIZED,
    )
    .await;
    let session = call(app, Method::POST, LOGIN, "", login("ivory_lemon"), S::OK).await;
    let cookie = session.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let profile = get(app, PROFILE, cookie).await;
    assert_eq!(profile["username"], winning_key);
    assert_eq!(profile["canRename"], false);
    assert_eq!(get(app, PROFILE, winner).await["loginName"], "ivory_lemon");
    assert_eq!(
        get(app, "/api/favorites", alice).await["home+1"]["save_time"],
        202
    );
    call(app, Method::POST, "/api/register", "", json!({"username":"ivory_lemon","password":"{{SECRET_f5l9jbnl}}","confirmPassword":"{{SECRET_f5l9jbnl}}"}), S::BAD_REQUEST).await;
}

async fn playback_rules(app: &Router, owner: &str, staff: &str, alice: &str, bob: &str) -> Value {
    use axum::http::StatusCode as S;
    let catalog = "/api/admin/playback-sources";
    let users = "/api/admin/user";
    call(app, Method::GET, catalog, alice, Value::Null, S::FORBIDDEN).await;
    let sources = get(app, catalog, staff).await;
    assert_eq!(
        sources["emby"][0],
        json!({"key":"library","name":"Archive","disabled":false,"adult":true})
    );
    assert!(!sources.to_string().contains(EMBY_FIXTURE_KEY));
    assert!(!sources.to_string().contains("127.0.0.1"));
    let family = json!([{"id":"family","name":"Family"}]);
    assert_eq!(get(app, "/api/emby/sources", alice).await, family);
    let directory = get(app, users, owner).await;
    let target = directory["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["username"] == "alice")
        .unwrap();
    let body = |actor, key, adult| {
        json!({
            "action":"updateUserApis","expectedUser":actor,"targetUsername":"alice",
            "expectedRulesRevision":target["sourceRulesRevision"],"enabledApis":["library"],
            "enabledEmbySources":[key],"showAdultContent":adult
        })
    };
    call(
        app,
        Method::POST,
        users,
        staff,
        body("owner", "library", true),
        S::CONFLICT,
    )
    .await;
    call(
        app,
        Method::POST,
        users,
        staff,
        json!({"action":"updateUserApis","targetUsername":"owner"}),
        S::FORBIDDEN,
    )
    .await;
    let save = |cookie: &str, payload: Value| {
        app.clone().oneshot(
            Request::post(users)
                .header("Cookie", cookie)
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
    };
    let (owner_write, staff_write) = tokio::join!(
        save(owner, body("owner", "library", true)),
        save(staff, body("staff", "family", false)),
    );
    let owner_status = owner_write.unwrap().status();
    let staff_status = staff_write.unwrap().status();
    let (allowed, denied) = match (owner_status, staff_status) {
        (S::OK, S::PRECONDITION_FAILED) => (json!([{"id":"library","name":"Archive"}]), "family"),
        (S::PRECONDITION_FAILED, S::OK) => (family.clone(), "library"),
        pair => panic!("expected exactly one rules write to commit: {pair:?}"),
    };
    assert_eq!(get(app, "/api/emby/sources", alice).await, allowed);
    assert_eq!(get(app, "/api/emby/sources", bob).await, family);
    assert_eq!(
        get(app, "/api/tvbox/status", alice).await["sites"],
        json!([{"id":"library","name":"library"}])
    );
    call(
        app,
        Method::GET,
        &format!("/api/emby/{denied}/items/sample/stream"),
        alice,
        Value::Null,
        S::FORBIDDEN,
    )
    .await;
    allowed
}

async fn versioned_deletes(app: &Router, user: &str) {
    use axum::http::StatusCode as S;
    let path = "/api/playrecords";
    let version = |key: &str| {
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("key", key)
            .append_pair("versioned", "true")
            .finish();
        format!("{path}?{q}")
    };
    let a = get(app, &version("home+fast"), user).await["revision"].clone();
    let b = get(app, &version("home+queued"), user).await["revision"].clone();
    let stamp = now() + 300_000;
    let save = |key: &str, revision: &Value, time: i64, status| {
        call(
            app,
            Method::POST,
            path,
            user,
            json!({"key":key,"revision":revision,"record":{"title":"A","source_name":"Home","index":1,"save_time":time}}),
            status,
        )
    };
    save("home+fast", &a, stamp, S::OK).await;
    call(
        app,
        Method::DELETE,
        "/api/playrecords?expectedUser=alice",
        user,
        Value::Null,
        S::CONFLICT,
    )
    .await;
    assert_eq!(get(app, path, user).await["home+fast"]["save_time"], stamp);
    let params = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("key", "home+fast")
        .append_pair("operationId", "item-delete")
        .finish();
    let deletion = format!("{path}?{params}");
    call(app, Method::DELETE, &deletion, user, Value::Null, S::OK).await;
    assert_eq!(get(app, path, user).await, json!({}));
    save("home+fast", &a, stamp + 1, S::PRECONDITION_FAILED).await;
    let fresh = get(app, &version("home+fast"), user).await["revision"].clone();
    save("home+fast", &fresh, stamp, S::OK).await;
    call(app, Method::DELETE, &deletion, user, Value::Null, S::OK).await;
    assert_eq!(get(app, path, user).await["home+fast"]["save_time"], stamp);
    save("home+queued", &b, stamp, S::OK).await;
    call(
        app,
        Method::DELETE,
        "/api/playrecords?operationId=clear",
        user,
        Value::Null,
        S::OK,
    )
    .await;
    assert_eq!(get(app, path, user).await, json!({}));
    save("home+queued", &b, stamp + 10, S::PRECONDITION_FAILED).await;
    save("home+fast", &fresh, stamp + 10, S::PRECONDITION_FAILED).await;
    let fresh = get(app, &version("home+queued"), user).await["revision"].clone();
    save("home+queued", &fresh, stamp - 300_000, S::OK).await;
}

async fn concurrent_episode_history(
    app: &Router,
    db: &sea_orm::DatabaseConnection,
    first_device: &str,
    second_device: &str,
) {
    use axum::http::StatusCode as S;
    let path = "/api/playrecords";
    let history = "/api/playrecords?history=true";
    let media = "home+concurrent";
    let base = now() + 1_000;
    let record = |index, at, position| {
        json!({
            "title":"The Tides","source_name":"Home","index":index,
            "total_episodes":4,"save_time":at,"play_time":position
        })
    };
    storage::put(db, "bob", "record", media, record(1, base, 30))
        .await
        .unwrap();
    let media_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("key", media)
        .finish();
    let resume = format!("{path}?{media_query}&versioned=true");
    let revision = get(app, &resume, first_device).await["revision"].clone();
    let save = |second, index, at, position, status| {
        let device = if second { second_device } else { first_device };
        let body = json!({"key":media,"revision":revision,"record":record(index, at, position)});
        // The two sessions use the same account and can reach the server in either order.
        call(app, Method::POST, path, device, body, status)
    };
    tokio::join!(
        save(false, 2, base + 1, 51, S::OK),
        save(true, 3, base + 2, 83, S::OK)
    );
    save(true, 2, base - 1, 1, S::OK).await;
    let history_rows = |data: Value| {
        data.as_object()
            .unwrap()
            .values()
            .filter(|row| row["media_key"] == media)
            .map(|row| {
                (
                    row["index"].as_u64().unwrap(),
                    row["play_time"].as_u64().unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        history_rows(get(app, history, second_device).await),
        [(1, 30), (2, 51), (3, 83)].into()
    );
    assert_eq!(get(app, &resume, first_device).await["record"]["index"], 3);

    let delete = format!("{path}?{media_query}&episode=3&operationId=history-episode");
    call(
        app,
        Method::DELETE,
        &delete,
        first_device,
        Value::Null,
        S::OK,
    )
    .await;
    call(
        app,
        Method::DELETE,
        &delete,
        second_device,
        Value::Null,
        S::OK,
    )
    .await;
    save(true, 3, base + 3, 90, S::PRECONDITION_FAILED).await;
    assert_eq!(
        history_rows(get(app, history, first_device).await),
        [(1, 30), (2, 51)].into()
    );
    assert_eq!(get(app, &resume, second_device).await["record"]["index"], 2);
    call(
        app,
        Method::DELETE,
        &format!("{path}?{media_query}"),
        second_device,
        Value::Null,
        S::OK,
    )
    .await;
    assert!(history_rows(get(app, history, first_device).await).is_empty());
}

async fn restore_with_queued_write(
    app: &Router,
    owner: &str,
    alice: &str,
    bytes: &[u8],
    import_status: StatusCode,
    queued_status: StatusCode,
) {
    // Hold an import mid-upload. A normal write arriving now must reauthenticate after restore.
    let (ready, waiting) = tokio::sync::oneshot::channel();
    let (resume, proceed) = tokio::sync::oneshot::channel();
    let mut form = format!("--test\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{PHRASE}\r\n--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"fixture.dat\"\r\n\r\n").into_bytes();
    form.extend(bytes);
    form.extend(b"\r\n--test--\r\n");
    let body = Body::from_stream(
        async_stream::stream! { ready.send(()).unwrap(); proceed.await.unwrap(); yield Ok::<_,std::io::Error>(form); },
    );
    let import = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/data_migration/import")
        .header("Content-Type", "multipart/form-data; boundary=test")
        .header("Cookie", owner)
        .body(body)
        .unwrap();
    let importing = tokio::spawn(app.clone().oneshot(import));
    waiting.await.unwrap();
    let write = call(
        app,
        Method::POST,
        "/api/favorites",
        alice,
        json!({"key":"during+restore","favorite":{"title":"Late","source_name":"Home"}}),
        queued_status,
    );
    tokio::pin!(write);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), &mut write)
            .await
            .is_err()
    );
    resume.send(()).unwrap();
    assert_eq!(importing.await.unwrap().unwrap().status(), import_status);
    write.await;
}
