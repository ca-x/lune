use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    account::licensing::Licenses,
    storage::entities::{session, viewer},
};

const MARKET: &str = "/api/plugins/market";
const FIXTURE: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:12\n#EXTINF:12,\nbefore.ts\n#EXT-X-CUE-OUT:4\n#EXTINF:4,\nad.ts\n#EXT-X-CUE-IN\n#EXTINF:12,\nafter.ts\n#EXT-X-ENDLIST\n";

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    payload: Value,
    expected: StatusCode,
) -> (String, HeaderMap) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), MANIFEST_LIMIT)
        .await
        .unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert_eq!(status, expected, "{path}: {body}");
    (body, headers)
}

async fn fixture_session(state: &AppState, username: &str, marker: u8, admin: bool) -> String {
    viewer::ActiveModel {
        username: Set(username.into()),
        hash: Set("market-fixture".into()),
        admin: Set(admin),
        banned: Set(false),
        created: Set(1),
        ..Default::default()
    }
    .insert(&state.db)
    .await
    .unwrap();
    let cookie = format!("user_auth={marker:064x}");
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, cookie.parse().unwrap());
    session::ActiveModel {
        digest: Set(crate::account::session_digest(&headers).unwrap()),
        username: Set(username.into()),
        expires: Set(i64::MAX),
    }
    .insert(&state.db)
    .await
    .unwrap();
    cookie
}

#[test]
fn marketplace_requires_owner_and_recognizes_both_license_tiers() {
    for (role, admin) in [("owner", true), ("admin", true), ("user", false)] {
        let user = User {
            username: "a".into(),
            role,
            admin,
        };
        let check = serde_json::from_value(json!({"expectedUser": "a"})).unwrap();
        assert_eq!(manage(&user, &check).is_ok(), role == "owner");
    }
    assert!(Requirement::Free.available(false));
    assert!(!Requirement::Professional.available(false));
    assert!(Requirement::Professional.available(true));
    assert!(valid_id("future-plugin-2"));
    assert!(!valid_id("../plugin"));
    assert!(Capability::supported("future-plugin-2").is_none());
}

async fn check_real_subscription(state: &AppState, app: &Router, cookie: &str) {
    let (Ok(subscription), Ok(source), Ok(id)) = (
        std::env::var("LUNE_TEST_HLS_SUBSCRIPTION"),
        std::env::var("LUNE_TEST_HLS_SOURCE"),
        std::env::var("LUNE_TEST_HLS_VOD_ID"),
    ) else {
        return;
    };
    let config = crate::config::decode_subscription(&std::fs::read(subscription).unwrap()).unwrap();
    crate::storage::save_config(&state.db, &config)
        .await
        .unwrap();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("source", &source)
        .append_pair("id", &id)
        .finish();
    let (details, _) = request(
        app,
        Method::GET,
        &format!("/api/detail?{query}"),
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let details: Value = serde_json::from_str(&details).unwrap();
    let playlist = details["playback_urls"][0].as_str().unwrap();
    let mut manifests = Vec::new();
    for enabled in [false, true] {
        request(
            app,
            Method::PUT,
            "/api/plugins",
            cookie,
            json!({"id": HLS, "enabled": enabled}),
            StatusCode::OK,
        )
        .await;
        let (mut body, mut headers) = request(
            app,
            Method::GET,
            playlist,
            cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        if body.contains("#EXT-X-STREAM-INF") {
            let variant = body.lines().find(|line| line.starts_with('/')).unwrap();
            (body, headers) = request(
                app,
                Method::GET,
                variant,
                cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await;
        }
        assert!(body.contains("#EXT-X-ENDLIST"));
        assert_eq!(headers.contains_key("x-lune-hls-ad-skipped"), enabled);
        manifests.push(body);
    }
    let count = |doc: &str| doc.matches("#EXTINF:").count();
    assert!(
        count(&manifests[1]) < count(&manifests[0]),
        "expected the real sample to contain removable segments"
    );
    eprintln!(
        "PASS real subscription {source}/{id}: {} → {} HLS segments",
        count(&manifests[0]),
        count(&manifests[1])
    );
}

#[tokio::test]
#[ignore = "downloads the real signed Linux plugin release from GitHub"]
async fn public_release_install_relay_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    let state = AppState {
        owner: "root".into(),
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Licenses::test_ultimate(),
        plugins: crate::plugins::Runtime::start()
            .await
            .unwrap()
            .with_test_market(plugin_dir.clone()),
    };
    let cookie = fixture_session(&state, "root", 1, true).await;
    let admin = fixture_session(&state, "admin", 2, true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let media = format!("HD${base}/index.m3u8");
    let upstream = Router::new()
        .route(
            "/cms",
            get(move || async move {
                Json(json!({"list":[{"vod_id":"1","vod_name":"Fixture","vod_play_url":media}]}))
            }),
        )
        .route(
            "/index.m3u8",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
                    FIXTURE,
                )
            }),
        )
        .route("/before.ts", get(|| async { "before" }))
        .route("/ad.ts", get(|| async { "ad" }))
        .route("/after.ts", get(|| async { "after" }));
    let upstream = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    crate::storage::save_config(
        &state.db,
        &json!({"api_site":{"fixture":{"api":format!("{base}/cms")}}}),
    )
    .await
    .unwrap();
    let app = crate::app(state.clone());

    let (body, _) = request(
        &app,
        Method::GET,
        MARKET,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let market: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(market["unavailable"], false, "{market}");
    let catalog = market["plugins"].as_array().unwrap();
    let install = |id: &str| {
        let plugin = catalog
            .iter()
            .find(|item| item["id"] == id && item["repository"] == REPOSITORY)
            .unwrap();
        assert_eq!(plugin["supported"], true);
        assert_eq!(plugin["license"], "professional");
        json!({"id": id, "repository": REPOSITORY, "release": plugin["release"]})
    };
    request(
        &app,
        Method::POST,
        MARKET,
        &admin,
        install(HLS),
        StatusCode::FORBIDDEN,
    )
    .await;
    let selfhost = crate::app(AppState {
        licenses: Licenses::default(),
        ..state.clone()
    });
    request(
        &selfhost,
        Method::POST,
        MARKET,
        &cookie,
        install(HLS),
        StatusCode::FORBIDDEN,
    )
    .await;
    for id in [HLS, PARENTAL] {
        request(
            &app,
            Method::POST,
            MARKET,
            &cookie,
            install(id),
            StatusCode::OK,
        )
        .await;
        request(
            &app,
            Method::PUT,
            "/api/plugins",
            &cookie,
            json!({"id": id, "enabled": true}),
            StatusCode::OK,
        )
        .await;
    }
    let loaded = Runtime::load_dir(plugin_dir.clone());
    assert!(loaded.module(HLS, false).is_none());
    assert_eq!(
        loaded
            .module(PARENTAL, true)
            .unwrap()
            .normalize("  Ａ\u{200b}Ｂ 電影 ")
            .as_deref(),
        Some("ab电影")
    );

    let parental_login = "/api/parental-control/login";
    let (options, _) = request(
        &app,
        Method::GET,
        parental_login,
        "",
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&options).unwrap()["enabled"],
        true
    );
    request(
        &app,
        Method::DELETE,
        &format!("{MARKET}/{PARENTAL}"),
        &cookie,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let (options, _) = request(
        &app,
        Method::GET,
        parental_login,
        "",
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&options).unwrap()["enabled"],
        false
    );
    assert!(!plugin_dir.join(PARENTAL).exists());
    assert!(plugin_dir.join(HLS).exists());

    let (details, _) = request(
        &app,
        Method::GET,
        "/api/detail?source=fixture&id=1",
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let details: Value = serde_json::from_str(&details).unwrap();
    let playlist = details["playback_urls"][0].as_str().unwrap();
    let (filtered, headers) = request(
        &app,
        Method::GET,
        playlist,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
    assert_eq!(filtered.matches("#EXTINF:").count(), 2, "{filtered}");
    let mut segments = Vec::new();
    for segment in filtered.lines().filter(|line| line.starts_with('/')) {
        segments.push(
            request(
                &app,
                Method::GET,
                segment,
                &cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await
            .0,
        );
    }
    assert_eq!(segments, ["before", "after"]);

    let path = plugin_dir.join(HLS);
    let mut installed = std::fs::read(&path).unwrap();
    *installed.last_mut().unwrap() ^= 1;
    std::fs::write(path, installed).unwrap();
    assert!(Runtime::load_dir(plugin_dir).module(HLS, true).is_none());
    request(
        &app,
        Method::DELETE,
        &format!("{MARKET}/{HLS}"),
        &cookie,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let (original, headers) = request(
        &app,
        Method::GET,
        playlist,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
    assert_eq!(original.matches("#EXTINF:").count(), 3);
    if std::env::var_os("LUNE_TEST_HLS_SUBSCRIPTION").is_some() {
        request(
            &app,
            Method::POST,
            MARKET,
            &cookie,
            install(HLS),
            StatusCode::OK,
        )
        .await;
        check_real_subscription(&state, &app, &cookie).await;
    }
    upstream.abort();
    state.plugins.shutdown().await.unwrap();
}
