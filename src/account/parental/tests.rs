use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode as S},
    routing::get,
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait};
use tokio::sync::Notify;
use tower::ServiceExt;

use super::*;

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
    status: S,
) -> (Value, String) {
    let (actual, body, token) = request(app, method, path, cookie, body).await;
    assert_eq!(actual, status, "{path}: {body}");
    (body, token)
}

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
) -> (S, Value, String) {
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
    let res_status = response.status();
    let token = response
        .headers()
        .get("Set-Cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or_default()
        .to_owned();
    let bytes = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
    (
        res_status,
        serde_json::from_slice(&bytes).unwrap_or_default(),
        token,
    )
}

async fn query(app: &Router, path: &str, cookie: &str, status: S) -> Value {
    call(app, Method::GET, path, cookie, Value::Null, status)
        .await
        .0
}

const LOGIN: &str = "/api/parental-control/login";
const CHILDREN: &str = "/api/parental-control/children";
const CONTENT: &str = "/api/parental-control/content";
const POLICIES: &str = "/api/parental-control/time-policies";
const TIME: &str = "/api/parental-control/time";
const PLAYBACK: &str = "/api/parental-control/playback";
const MOVIES: &str = "/api/parental-control/movies";
const CHILD: &str = "little_owl";
const A: &str = "01db2b7825e444b888a5f684962a280f";
const B: &str = "175fa226993b4bee9edc5ba5ec6c8e3d";

async fn switch(app: &Router, cookie: &str, enabled: bool, status: S) {
    call(
        app,
        Method::PUT,
        "/api/plugins",
        cookie,
        json!({"id":PLUGIN_ID,"enabled":enabled}),
        status,
    )
    .await;
}

async fn contract(url: &str) {
    let state = AppState {
        db: storage::connect(url).await.unwrap(),
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: crate::account::licensing::Licenses::test_ultimate(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    state.plugins.market().parental_fixture(normalized);
    let hits = Arc::new(AtomicUsize::new(0));
    let douban_hits = Arc::new(AtomicUsize::new(0));
    let pending = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let media = format!("{base}/movie.mp4");
    let router = Router::new().route("/cms", get({
        let hits = hits.clone();
        let media = media.clone();
        let pending = pending.clone();
        let resume = resume.clone();
        move |Query(q): Query<std::collections::HashMap<String, String>>| {
            let response = json!({"pagecount":1, "list": [
                {"vod_id":"safe","vod_name":"Space rabbits","type_name":"电影","vod_play_url":format!("One${media}")},
                {"vod_id":"blocked","vod_name":"Bad Movie","type_name":"剧情片","vod_play_url":format!("One${media}")},
                {"vod_id":"adult","vod_name":"Unrated video","type_name":"限制級","vod_play_url":format!("One${media}")},
                {"vod_id":"adult2","vod_name":"Unrated video 2","type_name":"电影","vod_class":"１８＋","vod_play_url":format!("One${media}")},
                {"vod_id":"adult3","vod_name":"Unrated video 3","type_name":"电影","is_adult":true,"vod_play_url":format!("One${media}")},
                {"vod_id":"series","vod_name":"Forest series","type_name":"国产剧","vod_play_url":format!("One${media}")},
                {"vod_id":"animation","vod_name":"Forest animation","type_name":"電影","vod_class":"動畫","vod_play_url":format!("One${media}")},
                {"vod_id":"short","vod_name":"Forest short","type_name":"微短劇","vod_play_url":format!("One${media}")},
                {"vod_id":"unknown","vod_name":"Another film","type_name":"热门","vod_play_url":format!("One${media}")},
            ],"class":[{"type_id":1,"type_name":"电影"},{"type_id":2,"type_name":"18禁"},{"type_id":3,"type_name":"微短劇"}]});
            hits.fetch_add(1, Ordering::SeqCst);
            let pending = pending.clone();
            let resume = resume.clone();
            async move {
                if q.get("pg").is_some_and(|page| page == "97") {
                    pending.notify_one();
                    resume.notified().await;
                }
                if let Some(id) = q.get("ids") {
                    let mut response = response;
                    response["list"].as_array_mut().unwrap().retain(|row| row["vod_id"] == *id);
                    Json(response)
                } else { Json(response) }
            }
        }
    })).route("/movie.mp4", get(|| async { ([("Content-Type", "video/mp4")], "fixture video") }))
    .route("/douban", get({
        let hits = douban_hits.clone();
        move || {
            hits.fetch_add(1, Ordering::SeqCst);
            async { Json(json!({"items":[
                {"id":"1","title":"Space rabbits","type":"movie"},
                {"id":"2","title":"Bad Movie","type":"movie"},
                {"id":"3","title":"Excluded movie","type":"movie","adult":true}
            ]})) }
        }
    }));
    let fixture = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    storage::seed_config(
        &state.db,
        json!({
            "SiteConfig": {"ShowAdultContent":true,"DisableYellowFilter":true,"DoubanProxyType":"custom","DoubanProxy":format!("{base}/douban?url=")},
            "api_site": {
                "family":{"api":format!("{base}/cms"), "name":"Family"},
                "adult":{"api":format!("{base}/cms"), "name":"Explicit", "is_adult":true},
                "by-name":{"api":format!("{base}/cms"), "name":"１８＋專區"},
            }
        }),
    )
    .await
    .unwrap();
    let adult_hash = hash_secret("adult-pass".into()).await.unwrap();
    for user in ["owner", "member"] {
        crate::account::create_fixture(&state.db, user, adult_hash.clone())
            .await
            .unwrap();
    }
    let owner = format!(
        "user_auth={}",
        crate::account::issue(&state.db, "owner").await.unwrap()
    );
    let member = format!(
        "user_auth={}",
        crate::account::issue(&state.db, "member").await.unwrap()
    );
    let app = crate::app(state.clone());
    assert_eq!(
        query(&app, LOGIN, "", S::OK).await,
        json!({"enabled":false,"children":[]})
    );
    assert!(
        query(&app, "/api/plugins", &member, S::OK).await["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != PLUGIN_ID)
    );
    switch(&app, &member, true, S::NOT_FOUND).await;
    switch(&app, &owner, true, S::OK).await;
    let create = json!({"username":CHILD,"displayName":"Little Owl","password":"owl-pass","dailyMinutes":1,"blockedKeywords":["bad movie","BAD  MOVIE"]});
    call(
        &app,
        Method::POST,
        CHILDREN,
        &member,
        create.clone(),
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::POST,
        CHILDREN,
        &owner,
        create.clone(),
        S::NO_CONTENT,
    )
    .await;
    let mut conflict = create;
    conflict["username"] = json!("another_owl");
    call(&app, Method::POST, CHILDREN, &owner, conflict, S::CONFLICT).await;
    assert!(
        viewer::Entity::find_by_id("another_owl")
            .one(&state.db)
            .await
            .unwrap()
            .is_none()
    );
    let family = query(&app, CHILDREN, &owner, S::OK).await;
    assert_eq!(family["exhaustionActionSupported"], true);
    assert_eq!(family["children"][0]["exhaustionAction"], "rest");
    assert_eq!(
        family["children"][0]["blockedKeywords"],
        json!(["bad movie"])
    );
    // Existing profiles have no row in the additive settings table after the upgrade.
    settings::Entity::delete_by_id(CHILD)
        .exec(&state.db)
        .await
        .unwrap();
    let family = query(&app, CHILDREN, &owner, S::OK).await;
    assert_eq!(
        family["children"][0]["viewing"]["allowedTypes"],
        json!(["movie"])
    );
    assert_eq!(family["children"][0]["dailyMinutes"], 1);
    let public = query(&app, LOGIN, "", S::OK).await;
    let id = public["children"][0]["id"].as_str().unwrap();
    assert_eq!(
        public,
        json!({"enabled":true,"children":[{"id":id,"displayName":"Little Owl"}]})
    );
    call(
        &app,
        Method::POST,
        LOGIN,
        "",
        json!({"profileId":"owner","password":"adult-pass"}),
        S::UNAUTHORIZED,
    )
    .await;
    call(
        &app,
        Method::POST,
        "/api/login",
        "",
        json!({"username":CHILD,"password":"owl-pass"}),
        S::UNAUTHORIZED,
    )
    .await;
    let credentials = json!({"profileId":id,"password":"owl-pass"});
    let (_, child) = call(&app, Method::POST, LOGIN, "", credentials.clone(), S::OK).await;
    let (_, other_device) = call(&app, Method::POST, LOGIN, "", credentials.clone(), S::OK).await;
    assert!(child.starts_with("user_auth=c."));
    assert_eq!(
        query(&app, "/api/session", &child, S::OK).await,
        json!({"username":CHILD,"admin":false,"role":"child"})
    );
    assert_eq!(
        query(&app, CONTENT, &child, S::OK).await,
        json!({"allowedTypes":["movie"],"suggestedKeywords":[],"revision":""})
    );
    query(
        &app,
        &format!("{CONTENT}?expectedUser=another_owl"),
        &child,
        S::CONFLICT,
    )
    .await;
    query(&app, CONTENT, &owner, S::FORBIDDEN).await;
    assert_eq!(
        query(&app, "/api/sources", &child, S::OK).await,
        json!([{"key":"family","name":"Family"}])
    );
    assert_eq!(
        query(&app, "/api/sources", &owner, S::OK)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    for path in [
        "/api/plugins",
        "/api/admin/user",
        "/api/parental-control/children",
        "/api/resource-search?q=test",
        "/api/magnet/jobs",
        "/api/search?q=ＢＡＤ%20ＭＯＶＩＥ",
        "/api/search/ws?q=badmovie",
        "/api/source-browser/search?source=family&q=bad%20movie",
        "/api/search/suggestions?q=bad+movie",
        "/api/search/quick?q=family",
        "/api/search/one?resourceId=family&q=bad+movie",
        "/api/detail?source=adult&id=adult",
        "/api/detail?source=by-name&id=adult",
    ] {
        query(
            &app,
            path,
            &child,
            if path.starts_with("/api/detail") {
                S::BAD_REQUEST
            } else {
                S::FORBIDDEN
            },
        )
        .await;
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    call(
        &app,
        Method::PUT,
        "/api/plugins",
        &child,
        json!({"id":"resource-search","enabled":true}),
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::POST,
        "/api/searchhistory",
        &child,
        json!({"keyword":"Bad Movie"}),
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::POST,
        "/api/admin/user",
        &owner,
        json!({"action":"setAdmin","targetUsername":CHILD}),
        S::FORBIDDEN,
    )
    .await;
    let categories = query(
        &app,
        "/api/source-browser/categories?source=family",
        &child,
        S::OK,
    )
    .await;
    assert_eq!(categories["categories"].as_array().unwrap().len(), 1);
    let found = query(&app, "/api/search?q=rabbit", &child, S::OK).await;
    assert_eq!(found["results"].as_array().unwrap().len(), 1);
    assert!(found["results"][0].get("episodes").is_none());
    for id in [
        "blocked",
        "adult",
        "adult2",
        "adult3",
        "series",
        "animation",
        "short",
        "unknown",
    ] {
        query(
            &app,
            &format!("/api/detail?source=family&id={id}"),
            &child,
            S::NOT_FOUND,
        )
        .await;
    }
    let detail = query(&app, "/api/detail?source=family&id=safe", &child, S::OK).await;
    let stream = detail["episodes"][0].as_str().unwrap();
    assert!(stream.starts_with("/api/media/relay/c.") && !detail.to_string().contains(&media));
    query(&app, stream, &child, S::OK).await;
    query(&app, stream, &other_device, S::FORBIDDEN).await;
    call(
        &app,
        Method::POST,
        "/api/favorites",
        &child,
        json!({"key":"family+safe","expectedUser":CHILD,
            "favorite":{"title":"Space rabbits","source_name":"Family"}}),
        S::OK,
    )
    .await;
    assert_eq!(
        query(&app, "/api/favorites", &other_device, S::OK).await["family+safe"]["title"],
        "Space rabbits"
    );
    assert_eq!(
        query(&app, "/api/favorites", &owner, S::OK).await,
        json!({})
    );

    let path = format!("{CHILDREN}/{CHILD}");
    let other_path = format!("{CHILDREN}/another_owl");
    call(
        &app,
        Method::POST,
        CHILDREN,
        &owner,
        json!({"username":"another_owl","displayName":"Second Owl",
        "password":"owl-pass","blockedKeywords":["Space rabbits"]}),
        S::NO_CONTENT,
    )
    .await;
    let profiles = query(&app, LOGIN, "", S::OK).await;
    let sibling_id = profiles["children"][1]["id"].as_str().unwrap();
    let (_, sibling) = call(
        &app,
        Method::POST,
        LOGIN,
        "",
        json!({"profileId":sibling_id,"password":"owl-pass"}),
        S::OK,
    )
    .await;
    let shelf = "/api/source-browser/list?source=family&mediaType=movie";
    let first = query(&app, shelf, &child, S::OK).await;
    let warm = hits.load(Ordering::SeqCst);
    let second = query(&app, shelf, &sibling, S::OK).await;
    assert_eq!(hits.load(Ordering::SeqCst), warm);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["id"], "safe");
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"][0]["id"], "blocked");
    let first = query(&app, MOVIES, &child, S::OK).await;
    let second = query(&app, MOVIES, &sibling, S::OK).await;
    assert_eq!(douban_hits.load(Ordering::SeqCst), 1);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["id"], "1");
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"][0]["id"], "2");
    assert_eq!(
        query(&app, "/api/favorites", &sibling, S::OK).await,
        json!({})
    );
    let delayed = "/api/source-browser/list?source=family&page=97";
    tokio::join!(query(&app, delayed, &sibling, S::CONFLICT), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), pending.notified())
            .await
            .unwrap();
        call(
            &app,
            Method::PUT,
            &other_path,
            &owner,
            json!({"displayName":"Second Owl",
            "blockedKeywords":["Space rabbits", "Bad Movie"]}),
            S::NO_CONTENT,
        )
        .await;
        resume.notify_one();
    });
    let warm = hits.load(Ordering::SeqCst);
    assert_eq!(
        query(&app, delayed, &sibling, S::OK).await["items"],
        json!([])
    );
    assert_eq!(
        query(&app, MOVIES, &sibling, S::OK).await["items"],
        json!([])
    );
    assert_eq!(hits.load(Ordering::SeqCst), warm);
    assert_eq!(douban_hits.load(Ordering::SeqCst), 1);
    call(
        &app,
        Method::DELETE,
        &other_path,
        &owner,
        Value::Null,
        S::NO_CONTENT,
    )
    .await;
    for (kind, id) in [
        ("series", "series"),
        ("animation", "animation"),
        ("short-drama", "short"),
    ] {
        call(&app, Method::PUT, &path, &owner, json!({"displayName":"Little Owl","blockedKeywords":["Bad Movie"],
            "viewing":{"allowedTypes":[kind],"suggestedKeywords":[" Forest ","Ｆｏｒｅｓｔ","Bad Movie"]}}), S::NO_CONTENT).await;
        assert_eq!(
            query(&app, CONTENT, &child, S::OK).await["suggestedKeywords"],
            json!(["Forest"])
        );
        let found = query(&app, "/api/search?q=forest", &child, S::OK).await;
        assert_eq!(found["results"].as_array().unwrap().len(), 1);
        assert_eq!(found["results"][0]["id"], id);
        let details = query(
            &app,
            &format!("/api/detail?source=family&id={id}"),
            &child,
            S::OK,
        )
        .await;
        query(
            &app,
            details["episodes"][0].as_str().unwrap(),
            &child,
            S::OK,
        )
        .await;
        query(&app, stream, &child, S::FORBIDDEN).await;
        assert_eq!(
            query(&app, "/api/favorites", &child, S::OK).await,
            json!({})
        );
    }
    call(&app, Method::PUT, &path, &owner, json!({"displayName":"Little Owl","blockedKeywords":["Bad Movie"],"viewing":{"allowedTypes":[]}}), S::NO_CONTENT).await;
    assert_eq!(query(&app, "/api/sources", &child, S::OK).await, json!([]));
    call(&app, Method::PUT, &path, &owner, json!({"displayName":"Little Owl","blockedKeywords":["Bad Movie"],"viewing":{"allowedTypes":["movie"]}}), S::NO_CONTENT).await;
    assert_eq!(
        query(&app, "/api/favorites", &child, S::OK).await["family+safe"]["title"],
        "Space rabbits"
    );

    let tick = |cookie, id, sequence, playing| {
        call(
            &app,
            Method::POST,
            PLAYBACK,
            cookie,
            json!({"playerId":id,"sequence":sequence,"playing":playing}),
            S::OK,
        )
    };
    let (a, b) = tokio::join!(tick(&child, A, 1, true), tick(&other_device, B, 1, true));
    let first = a.0["permitted"].as_bool().unwrap();
    assert_ne!(first, b.0["permitted"].as_bool().unwrap());
    let (holder, player, other, waiting) = if first {
        (&child, A, &other_device, B)
    } else {
        (&other_device, B, &child, A)
    };
    let lease = watch::Entity::find_by_id(CHILD)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tick(holder, player, 1, true).await.0["permitted"], true);
    assert_eq!(
        watch::Entity::find_by_id(CHILD)
            .one(&state.db)
            .await
            .unwrap()
            .unwrap()
            .expires,
        lease.expires
    );
    tick(holder, player, 2, false).await;
    assert_eq!(tick(holder, player, 1, true).await.0["permitted"], false);
    assert!(
        watch::Entity::find_by_id(CHILD)
            .one(&state.db)
            .await
            .unwrap()
            .unwrap()
            .session
            .is_none()
    );
    assert_eq!(tick(other, waiting, 1, true).await.0["permitted"], false);
    assert_eq!(tick(other, waiting, 2, true).await.0["permitted"], true);
    tick(other, waiting, 3, false).await;
    let mut recorded: watch::ActiveModel = watch::Entity::find_by_id(CHILD)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap()
        .into();
    recorded.used_millis = Set(60_000);
    recorded.update(&state.db).await.unwrap();
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        0
    );
    assert_eq!(tick(&child, A, 4, true).await.0["permitted"], false);
    query(&app, stream, &child, S::FORBIDDEN).await;

    call(&app, Method::PUT, &path, &owner, json!({"displayName":"Owl","password":"new-pass","dailyMinutes":2,"blockedKeywords":["space"]}), S::NO_CONTENT).await;
    query(&app, "/api/session", &child, S::UNAUTHORIZED).await;
    query(&app, "/api/session", &other_device, S::UNAUTHORIZED).await;
    call(
        &app,
        Method::POST,
        LOGIN,
        "",
        credentials.clone(),
        S::UNAUTHORIZED,
    )
    .await;
    let updated = json!({"profileId":id,"password":"new-pass"});
    let (_, child) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::OK).await;
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        60
    );
    assert_eq!(
        query(&app, "/api/favorites", &child, S::OK).await,
        json!({})
    );
    query(
        &app,
        "/api/detail?source=family&id=safe",
        &child,
        S::NOT_FOUND,
    )
    .await;
    let policy = json!({"name":"School week","weekdayMinutes":3,"weekendMinutes":5});
    call(
        &app,
        Method::POST,
        POLICIES,
        &child,
        policy.clone(),
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::POST,
        POLICIES,
        &owner,
        policy.clone(),
        S::NO_CONTENT,
    )
    .await;
    call(&app, Method::POST, POLICIES, &owner, policy, S::CONFLICT).await;
    let family = query(&app, CHILDREN, &owner, S::OK).await;
    let policy_id = family["timePolicies"][0]["id"].as_str().unwrap();
    let policy_path = format!("{POLICIES}/{policy_id}");
    let assign = json!({"displayName":"Owl","blockedKeywords":["space"],"viewing":{
        "timePolicyId":policy_id,"allowedTypes":["animation"],"suggestedKeywords":["Forest"]}});
    let (assigned, deleted) = tokio::join!(
        request(&app, Method::PUT, &path, &owner, assign.clone()),
        request(&app, Method::DELETE, &policy_path, &owner, Value::Null),
    );
    let (policy_id, policy_path) = match (assigned.0, deleted.0) {
        (S::NO_CONTENT, S::CONFLICT) => (policy_id.to_owned(), policy_path),
        (S::BAD_REQUEST, S::NO_CONTENT) => {
            let family = query(&app, CHILDREN, &owner, S::OK).await;
            assert!(family["children"][0]["viewing"]["timePolicyId"].is_null());
            call(
                &app,
                Method::POST,
                POLICIES,
                &owner,
                json!({"name":"School week","weekdayMinutes":3,"weekendMinutes":5}),
                S::NO_CONTENT,
            )
            .await;
            let family = query(&app, CHILDREN, &owner, S::OK).await;
            let id = family["timePolicies"][0]["id"].as_str().unwrap().to_owned();
            let mut assign = assign;
            assign["viewing"]["timePolicyId"] = json!(id);
            call(&app, Method::PUT, &path, &owner, assign, S::NO_CONTENT).await;
            let policy_path = format!("{POLICIES}/{id}");
            (id, policy_path)
        }
        statuses => panic!("assignment and deletion failed to serialize: {statuses:?}"),
    };
    let family = query(&app, CHILDREN, &owner, S::OK).await;
    assert_eq!(family["children"][0]["viewing"]["timePolicyId"], policy_id);
    let (profile, time, content) = tokio::join!(
        request(
            &app,
            Method::PATCH,
            &path,
            &owner,
            json!({"section":"account","displayName":"Night Owl"})
        ),
        request(
            &app,
            Method::PATCH,
            &path,
            &owner,
            json!({"section":"time","timePolicyId":null})
        ),
        request(
            &app,
            Method::PATCH,
            &path,
            &owner,
            json!({"section":"content","blockedKeywords":["space"],"allowedTypes":["animation"],"suggestedKeywords":["Forest","Creek"]})
        ),
    );
    assert_eq!([profile.0, time.0, content.0], [S::NO_CONTENT; 3]);
    let profile = &query(&app, CHILDREN, &owner, S::OK).await["children"][0];
    assert_eq!(profile["displayName"], "Night Owl");
    assert_eq!(profile["viewing"]["timePolicyId"], Value::Null);
    assert_eq!(
        profile["viewing"]["suggestedKeywords"],
        json!(["Forest", "Creek"])
    );
    for invalid in [
        json!({"section":"time"}),
        json!({"section":"time","timePolicyId":policy_id,"displayName":"Unexpected"}),
    ] {
        call(
            &app,
            Method::PATCH,
            &path,
            &owner,
            invalid,
            S::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    call(
        &app,
        Method::PATCH,
        &path,
        &child,
        json!({"section":"account","displayName":"Unexpected"}),
        S::FORBIDDEN,
    )
    .await;
    call(
        &app,
        Method::PATCH,
        &path,
        &owner,
        json!({"section":"time","timePolicyId":policy_id}),
        S::NO_CONTENT,
    )
    .await;
    let allowance = family["children"][0]["dailyMinutes"].as_i64().unwrap() * 60;
    assert!([180, 300].contains(&allowance));
    assert_eq!(family["children"][0]["usedSeconds"], 60);
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        allowance - 60
    );
    call(
        &app,
        Method::DELETE,
        &policy_path,
        &owner,
        Value::Null,
        S::CONFLICT,
    )
    .await;
    tokio::join!(
        tick(&child, A, 5, true),
        call(
            &app,
            Method::PUT,
            &policy_path,
            &owner,
            json!({"name":"School week","weekdayMinutes":0,"weekendMinutes":0}),
            S::NO_CONTENT
        ),
    );
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        0
    );
    let lease = watch::Entity::find_by_id(CHILD)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    assert!(lease.session.is_none());
    assert_eq!(tick(&child, A, 6, true).await.0["permitted"], false);
    call(
        &app,
        Method::PUT,
        &policy_path,
        &owner,
        json!({"name":"School week","weekdayMinutes":4,"weekendMinutes":4}),
        S::NO_CONTENT,
    )
    .await;
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        180
    );
    let windows = json!([
        {"access":"allow","enabled":true,"days":[1,2,3,4,5,6,7],"mode":"all-day"},
        {"access":"block","enabled":true,"days":[1,2,3,4,5,6,7],"mode":"all-day"}
    ]);
    let invalid = json!({"name":"School week","weekdayMinutes":4,"weekendMinutes":4,
        "windows":[{"access":"block","enabled":true,"days":[5],"mode":"hours","startMinute":720,"endMinute":720}]});
    call(
        &app,
        Method::PUT,
        &policy_path,
        &owner,
        invalid,
        S::BAD_REQUEST,
    )
    .await;
    call(
        &app,
        Method::PUT,
        &policy_path,
        &owner,
        json!({"name":"School week","weekdayMinutes":4,"weekendMinutes":4,"windows":windows}),
        S::NO_CONTENT,
    )
    .await;
    let blocked = query(&app, TIME, &child, S::OK).await;
    assert_eq!(
        blocked,
        json!({"remainingSeconds": 180, "blockedBySchedule":true})
    );
    assert_eq!(tick(&child, A, 7, true).await.0["permitted"], false);
    call(
        &app,
        Method::PATCH,
        &path,
        &owner,
        json!({"section":"time","timePolicyId":policy_id,"exhaustionAction":"logout"}),
        S::NO_CONTENT,
    )
    .await;
    let clock = tick(&child, A, 8, true).await.0;
    assert_eq!(clock["exhaustionAction"], "logout");
    assert_eq!(clock["permitted"], false);
    assert_eq!(clock["blockedBySchedule"], true);
    query(&app, "/api/session", &child, S::OK).await;
    // An old limits-only update retains the schedule.
    call(
        &app,
        Method::PUT,
        &policy_path,
        &owner,
        json!({"name":"School week","weekdayMinutes":4,"weekendMinutes":4}),
        S::NO_CONTENT,
    )
    .await;
    assert_eq!(
        query(&app, CHILDREN, &owner, S::OK).await["timePolicies"][0]["windows"],
        windows
    );
    let (_, backup) = super::super::backup::export_encrypted(&state, "test-encryption".into())
        .await
        .unwrap();
    let prefix = "--fixture\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\ntest-encryption\r\n--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"test.dat\"\r\nContent-Type: application/octet-stream\r\n\r\n";
    let body = [prefix.as_bytes(), &backup, b"\r\n--fixture--\r\n"].concat();
    let restore = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/data_migration/import")
                .header("Cookie", &owner)
                .header("Content-Type", "multipart/form-data; boundary=fixture")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = restore.status();
    let payload = to_bytes(restore.into_body(), 2048).await.unwrap();
    assert_eq!(status, S::OK, "{}", String::from_utf8_lossy(&payload));
    query(&app, "/api/session", &child, S::UNAUTHORIZED).await;
    let (_, child) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::OK).await;
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        180
    );
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["blockedBySchedule"],
        true
    );
    assert_eq!(
        query(&app, CONTENT, &child, S::OK).await["allowedTypes"],
        json!(["animation"])
    );
    assert_eq!(
        query(&app, CONTENT, &child, S::OK).await["suggestedKeywords"],
        json!(["Forest", "Creek"])
    );
    let owner = format!(
        "user_auth={}",
        crate::account::issue(&state.db, "owner").await.unwrap()
    );
    assert_eq!(
        query(&app, CHILDREN, &owner, S::OK).await["children"][0]["exhaustionAction"],
        "logout"
    );
    let (_, second) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::OK).await;
    call(
        &app,
        Method::PUT,
        &policy_path,
        &owner,
        json!({"name":"School week","weekdayMinutes":1,"weekendMinutes":1,"windows":[]}),
        S::NO_CONTENT,
    )
    .await;
    query(&app, TIME, &child, S::UNAUTHORIZED).await;
    query(&app, "/api/session", &second, S::UNAUTHORIZED).await;
    let (denied, token) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::FORBIDDEN).await;
    assert_eq!(denied["error"], QUOTA_EXHAUSTED);
    assert!(token.is_empty());
    let today = playback::day(super::super::now());
    let mut yesterday: storage::parental::logout::ActiveModel =
        storage::parental::logout::Entity::find_by_id(CHILD)
            .one(&state.db)
            .await
            .unwrap()
            .unwrap()
            .into();
    yesterday.day = Set(today - 1);
    yesterday.update(&state.db).await.unwrap();
    let mut yesterday: watch::ActiveModel = watch::Entity::find_by_id(CHILD)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap()
        .into();
    yesterday.day = Set(today - 1);
    yesterday.update(&state.db).await.unwrap();
    let (_, child) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::OK).await;
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        60
    );
    query(&app, "/api/session", &second, S::UNAUTHORIZED).await;
    let mut balance: watch::ActiveModel = watch::Entity::find_by_id(CHILD)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap()
        .into();
    balance.day = Set(today);
    balance.used_millis = Set(60_000);
    balance.update(&state.db).await.unwrap();
    call(
        &app,
        Method::POST,
        PLAYBACK,
        &child,
        json!({"playerId":A,"sequence":1,"playing":true}),
        S::UNAUTHORIZED,
    )
    .await;
    query(&app, "/api/session", &child, S::UNAUTHORIZED).await;
    call(
        &app,
        Method::PATCH,
        &path,
        &owner,
        json!({"section":"time","timePolicyId":policy_id,"exhaustionAction":"rest"}),
        S::NO_CONTENT,
    )
    .await;
    let (_, child) = call(&app, Method::POST, LOGIN, "", updated.clone(), S::OK).await;
    assert_eq!(
        query(&app, TIME, &child, S::OK).await["remainingSeconds"],
        0
    );
    switch(&app, &owner, false, S::OK).await;
    assert_eq!(
        query(&app, LOGIN, "", S::OK).await,
        json!({"enabled":false,"children":[]})
    );
    query(&app, "/api/session", &child, S::UNAUTHORIZED).await;
    switch(&app, &owner, true, S::OK).await;
    query(&app, "/api/session", &child, S::UNAUTHORIZED).await;
    call(
        &app,
        Method::DELETE,
        &path,
        &owner,
        Value::Null,
        S::NO_CONTENT,
    )
    .await;
    assert!(
        watch::Entity::find_by_id(CHILD)
            .one(&state.db)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(query(&app, LOGIN, "", S::OK).await["children"], json!([]));
    call(
        &app,
        Method::DELETE,
        &policy_path,
        &owner,
        Value::Null,
        S::NO_CONTENT,
    )
    .await;
    call(&app, Method::POST, LOGIN, "", updated, S::UNAUTHORIZED).await;
    fixture.abort();
    state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn child_access_playback_and_restore_sqlite() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let url = format!("sqlite://{}?mode=rwc", file.path().display());
    let db = storage::connect(&url).await.unwrap();
    db.execute_unprepared("DROP TABLE child_quota_logout")
        .await
        .unwrap();
    storage::save_setting(&db, "schema_version", &7.into())
        .await
        .unwrap();
    db.close().await.unwrap();
    contract(&url).await;
}

#[tokio::test]
#[ignore = "requires LUNE_TEST_POSTGRES_URL with permission to create a temporary schema"]
async fn postgres_child_access_playback_and_restore() {
    let address = std::env::var("LUNE_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(&address).await.unwrap();
    let schema = format!("lune_child_{:016x}", rand::random::<u64>());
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
