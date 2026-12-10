use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::Query,
    http::{HeaderMap, Method, Request, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

use super::{public_routes, routes};
use crate::{AppState, storage};

mod emby_plugins;

const TOKEN: &str = "device-token-with-32-or-more-characters";
const MEDIA_KEY: &str = "emby-test-key";
const ITEM: &str = "/api/emby/home/items/movie";

async fn upstream(
    axum::Extension(calls): axum::Extension<Arc<AtomicUsize>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let param = |k: &str| q.get(k).map(String::as_str);
    if uri.path() == "/cms" {
        assert!(headers.get(header::AUTHORIZATION).is_none());
        assert!(headers.get("x-emby-token").is_none());
        assert!(!q.contains_key("token"));
        assert!(!q.contains_key("url"));
        assert_eq!(param("configured"), Some("yes"));
        return Json(json!({
            "page": param("pg"),
            "class": [{"type_id":5,"type_name":"Cinema"}, {"type_id":6,"type_name":"黑絲誘惑"}],
            "spider": "omit",
            "list": [
                {"vod_id":1,"vod_name":param("wd"),"vod_content":"电影解说: 黑丝诱惑","vod_play_url":"Play$https://media.example/one.mp4"},
                {"vod_id":2,"type_name":"电影","certification":"Ｒ－１８"},
                {"vod_id":3,"type_name":"普通影片","is_adult":true}
            ]
        })).into_response();
    }
    calls.fetch_add(1, Ordering::Relaxed);
    if uri.path() == "/prefix/emby/Users/viewer/Views" && !headers.contains_key("x-emby-token") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    assert_eq!(headers.get("x-emby-token").unwrap(), MEDIA_KEY);
    assert!(!uri.to_string().contains(MEDIA_KEY));
    let item = json!({"Id":"movie","Name":"Earthrise","MediaType":"Video","Type":"Movie","ProductionYear":1968,"RunTimeTicks":1800000000u64,"Overview":"Apollo","Genres":["Space"],"MediaSources":[{"Id":"v1","Path":"hidden","DirectStreamUrl":"hidden","MediaStreams":[{"Index":0,"Type":"Video"},{"Index":3,"Type":"Audio","Language":"eng","IsDefault":true}]}]});
    let path = uri.path();
    match path {
        "/prefix/emby/Users/viewer/Views" => {
            Json(json!({"Items":[{"Id":"films","Name":"Cinema","Type":"CollectionFolder"}]}))
                .into_response()
        }
        "/prefix/emby/Users/viewer/Items" => {
            assert_eq!(param("ParentId"), Some("films"));
            assert_eq!(param("StartIndex"), Some("30"));
            assert_eq!(param("Limit"), Some("100"));
            if param("SearchTerm").is_some() {
                assert_eq!(param("SearchTerm"), Some("Moon & 水"));
                assert_eq!(param("Recursive"), Some("true"));
            }
            Json(json!({"Items":[item],"TotalRecordCount":112})).into_response()
        }
        "/prefix/emby/Users/viewer/Items/movie" => Json(item).into_response(),
        "/prefix/emby/Users/viewer/Items/song" => {
            Json(json!({"Id":"song","Name":"Orbit","MediaType":"Audio"})).into_response()
        }
        "/prefix/emby/Users/viewer/Items/moved" => {
            Redirect::temporary("/other-server").into_response()
        }
        "/prefix/emby/Videos/movie/stream" => {
            assert_eq!(param("Static"), Some("true"));
            assert_eq!(param("MediaSourceId"), Some("v1"));
            assert_eq!(param("UserId"), Some("viewer"));
            assert!(headers.get(header::COOKIE).is_none());
            if headers.get(header::RANGE).is_some_and(|v| v == "bytes=20-") {
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, "bytes */8")],
                    "private upstream error",
                )
                    .into_response();
            }
            assert_eq!(headers[header::RANGE], "bytes=2-4");
            assert_eq!(headers[header::IF_RANGE], "\"etag\"");
            let body = if method == Method::HEAD { "" } else { "cde" };
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_RANGE, "bytes 2-4/8"),
                    (header::CONTENT_LENGTH, "3"),
                    (header::CONTENT_TYPE, "video/mp4"),
                    (header::ACCEPT_RANGES, "bytes"),
                    (header::SET_COOKIE, "private"),
                ],
                body,
            )
                .into_response()
        }
        "/prefix/emby/Videos/movie/stream.mp4" => {
            assert_eq!(param("AudioStreamIndex"), Some("3"));
            assert_eq!(param("Static"), Some("false"));
            ([(header::CONTENT_TYPE, "video/mp4")], "alternate").into_response()
        }
        "/prefix/emby/Audio/song/stream" => {
            ([(header::CONTENT_TYPE, "audio/mpeg")], "song").into_response()
        }
        _ => panic!("Unexpected upstream path {path}"),
    }
}

async fn fixture() -> (AppState, Router, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let server = Router::new()
        .fallback(upstream)
        .layer(axum::Extension(calls.clone()));
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let db = storage::connect("sqlite::memory:").await.unwrap();
    let config = json!({"emby":{"sources":[{"id":"home","name":"Home","user_id":"viewer","api_key":MEDIA_KEY,"url":format!("http://{address}/prefix/emby/")},{"id":"bad","url":"file:///x"}]},
        "tvbox":{"enabled":true,"public_url":"https://lune.example","device_token":TOKEN},"api_site":{"archive":{"api":format!("http://{address}/cms?configured=yes")},"off":{"api":"https://disabled.example","disabled":true},"jar":{"api":"https://disabled.example/spider.jar"}}});
    storage::save_config(&db, &config).await.unwrap();
    let state = AppState {
        db,
        http: reqwest::Client::new(),
        owner: "owner".into(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
        catalog: Default::default(),
    };
    let current = crate::account::User {
        username: "viewer".into(),
        admin: false,
        role: "user",
    };
    let app = routes()
        .layer(axum::Extension(current))
        .merge(public_routes())
        .with_state(state.clone());
    (state, app, calls)
}
async fn request(app: &Router, method: Method, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut req = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}
async fn body(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec()
}
async fn read_json(app: &Router, path: &str, headers: &[(&str, &str)]) -> Value {
    let response = request(app, Method::GET, path, headers).await;
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    serde_json::from_slice(&body(response).await).unwrap()
}

#[tokio::test]
async fn emby_browse_search_and_detail_project_only_display_metadata() {
    let (_, app, _) = fixture().await;
    assert_eq!(
        read_json(&app, "/api/emby/sources", &[]).await,
        json!([{"id":"home","name":"Home"}])
    );
    let views = read_json(&app, "/api/emby/home/views", &[]).await;
    assert_eq!(views["items"][0]["folder"], true);
    assert_eq!(views["total"], 1);
    for suffix in [
        "items?parent=films&start=30&limit=500",
        "search?parent=films&start=30&limit=500&q=Moon%20%26%20%E6%B0%B4",
    ] {
        let page = read_json(&app, &format!("/api/emby/home/{suffix}"), &[]).await;
        assert_eq!(page["total"], 112);
        assert_eq!(page["items"][0]["name"], "Earthrise");
        assert!(page["items"][0].get("MediaSources").is_none());
    }
    let item = read_json(&app, ITEM, &[]).await;
    assert_eq!(item["minutes"], 3);
    assert_eq!(item["genres"], json!(["Space"]));
    assert!(!item.to_string().contains("hidden"));
    let tracks = read_json(&app, &format!("{ITEM}/audio"), &[]).await;
    assert_eq!(tracks.as_array().unwrap().len(), 1);
    assert_eq!(tracks[0]["index"], 3);
    let moved = request(&app, Method::GET, "/api/emby/home/items/moved", &[]).await;
    assert_eq!(moved.status(), StatusCode::BAD_GATEWAY);
    assert!(moved.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn streams_forward_ranges_and_validators_and_drop_upstream_cookies() {
    let (_, app, _) = fixture().await;
    let path = format!("{ITEM}/stream");
    for method in [Method::GET, Method::HEAD] {
        let res = request(
            &app,
            method.clone(),
            &path,
            &[
                ("range", "bytes=2-4"),
                ("if-range", "\"etag\""),
                ("cookie", "browser=private"),
            ],
        )
        .await;
        assert_eq!(res.status(), 206);
        assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes 2-4/8");
        assert_eq!(res.headers()[header::CONTENT_LENGTH], "3");
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");
        assert!(res.headers().get(header::SET_COOKIE).is_none());
        if method == Method::GET {
            assert_eq!(body(res).await, b"cde")
        } else {
            assert!(body(res).await.is_empty())
        }
    }
    let res = request(&app, Method::GET, &path, &[("range", "bytes=20-")]).await;
    assert_eq!(res.status(), 416);
    assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes */8");
    assert!(body(res).await.is_empty());
    let alt = request(&app, Method::GET, &format!("{path}?audio=3"), &[]).await;
    assert_eq!(alt.status(), 200);
    assert_eq!(body(alt).await, b"alternate");
    assert_eq!(
        request(&app, Method::GET, &format!("{path}?audio=99"), &[])
            .await
            .status(),
        400
    );
    assert_eq!(
        body(request(&app, Method::GET, "/api/emby/home/items/song/stream", &[]).await).await,
        b"song"
    );
}

#[tokio::test]
async fn device_config_and_cms_only_use_configured_sites_and_dedicated_credentials() {
    let (state, app, _) = fixture().await;
    let status = read_json(&app, "/api/tvbox/status", &[]).await;
    assert_eq!(status["sites"], json!([{"id":"archive","name":"archive"}]));
    assert!(!status.to_string().contains(TOKEN));
    let bearer = format!("Bearer {TOKEN}");
    let auth = [("authorization", bearer.as_str())];
    let config = read_json(&app, "/api/tvbox/config", &auth).await;
    let cms = format!("/api/tvbox/site/archive/{TOKEN}");
    assert_eq!(
        config["sites"][0]["api"],
        format!("https://lune.example{cms}")
    );
    assert_eq!(config["sites"][0]["type"], 1);
    assert!(config.get("spider").is_none());
    assert_eq!(
        read_json(&app, &format!("/api/tvbox/config?token={TOKEN}"), &[]).await,
        config
    );
    let result = read_json(
        &app,
        "/api/tvbox/search?source=archive&wd=film%26x&pg=2",
        &auth,
    )
    .await;
    assert_eq!(result["list"][0]["vod_name"], "film&x");
    assert_eq!(result["list"].as_array().unwrap().len(), 1);
    assert_eq!(result["page"], "2");
    assert!(result.get("spider").is_none());
    let cat = read_json(
        &app,
        &format!("{cms}?ac=detail&t=5&ids=12&url=ignored"),
        &[],
    )
    .await;
    assert_eq!(cat["class"][0]["type_id"], 5);
    assert_eq!(cat["class"].as_array().unwrap().len(), 1);
    assert!(cat["list"][0]["vod_play_url"].is_string());
    for path in [
        "/api/tvbox/config",
        "/api/tvbox/search",
        "/api/tvbox/search?source=archive&wd=x",
        "/api/tvbox/site/archive/wrong?pg=x",
    ] {
        assert_eq!(
            request(
                &app,
                Method::GET,
                path,
                &[("cookie", "lune_session=browser-only")]
            )
            .await
            .status(),
            401
        );
    }
    assert_eq!(
        request(
            &app,
            Method::GET,
            "/api/tvbox/search?source=off&wd=x",
            &auth
        )
        .await
        .status(),
        403
    );
    let mut raw = state.config().await.unwrap();
    raw["tvbox"]["device_token"] = json!("a-different-32-character-device-token");
    storage::save_config(&state.db, &raw).await.unwrap();
    assert_eq!(request(&app, Method::GET, &cms, &[]).await.status(), 401);
    raw["tvbox"]["enabled"] = json!(false);
    storage::save_config(&state.db, &raw).await.unwrap();
    assert_eq!(
        read_json(&app, "/api/tvbox/status", &[]).await["enabled"],
        false
    );
}

#[tokio::test]
async fn session_routes_reject_device_auth_and_anonymous_access_in_app_router() {
    let (state, _, _) = fixture().await;
    let app = crate::app(state);
    let bearer = format!("Bearer {TOKEN}");
    for path in [
        "/api/emby/sources",
        "/api/emby/home/items/movie/stream",
        "/api/tvbox/status",
    ] {
        assert_eq!(request(&app, Method::GET, path, &[]).await.status(), 401);
        assert_eq!(
            request(&app, Method::GET, path, &[("authorization", &bearer)])
                .await
                .status(),
            401
        );
    }
    assert_eq!(
        request(
            &app,
            Method::GET,
            "/api/tvbox/config",
            &[("authorization", &bearer)]
        )
        .await
        .status(),
        200
    );
}

async fn sign_in(state: &AppState, username: &str) -> String {
    use crate::storage::entities::{session, viewer};
    use sea_orm::{ActiveModelTrait, Set};
    use sha2::{Digest, Sha256};

    // Exercise the real cookie middleware with an existing session, independently of login rate limits.
    let viewer = viewer::ActiveModel {
        username: Set(username.into()),
        hash: Set(String::new()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&state.db)
    .await
    .unwrap();
    let session_token = format!("{:x}", Sha256::digest(username));
    session::ActiveModel {
        digest: Set(format!("{:x}", Sha256::digest(session_token.as_bytes()))),
        username: Set(viewer.username),
        expires: Set(i64::MAX),
    }
    .insert(&state.db)
    .await
    .unwrap();
    format!("user_auth={session_token}")
}

#[tokio::test]
async fn signed_in_browser_can_seek_media_but_needs_a_separate_tvbox_token() {
    let (state, _, _) = fixture().await;
    let cookie = sign_in(&state, "viewer").await;
    let app = crate::app(state);
    let range = request(
        &app,
        Method::GET,
        &format!("{ITEM}/stream"),
        &[
            ("cookie", &cookie),
            ("range", "bytes=2-4"),
            ("if-range", "\"etag\""),
            ("accept-encoding", "br, gzip"),
        ],
    )
    .await;
    assert_eq!(range.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(range.headers()[header::CONTENT_RANGE], "bytes 2-4/8");
    assert_eq!(body(range).await, b"cde");
    assert_eq!(
        request(
            &app,
            Method::GET,
            "/api/tvbox/config",
            &[("cookie", &cookie)]
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn emby_owner_tests_drafts_and_saved_tokens_without_writing_or_revealing_them() {
    let (state, member, calls) = fixture().await;
    let original = state.config().await.unwrap();
    let owner = routes()
        .layer(axum::Extension(crate::account::User {
            username: state.owner.clone(),
            role: "owner",
            admin: true,
        }))
        .with_state(state.clone());
    async fn probe(app: &Router, row: &Value) -> Response {
        let req = Request::post("/api/emby/admin/test")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(row.to_string()))
            .unwrap();
        app.clone().oneshot(req).await.unwrap()
    }
    let mut masked = original.clone();
    super::mask_emby_keys(&mut masked);
    assert!(!masked.to_string().contains(MEDIA_KEY));
    let mut row = masked["emby"]["sources"][0].clone();
    assert_eq!(probe(&member, &row).await.status(), StatusCode::FORBIDDEN);
    for draft in [&row, &original["emby"]["sources"][0]] {
        let result = probe(&owner, draft).await;
        assert_eq!(result.status(), StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&body(result).await).unwrap(),
            json!({"ok":true,"authenticated":true})
        );
    }
    row["url"] = "/changed".into();
    assert_eq!(probe(&owner, &row).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    super::restore_emby_keys(&mut masked, &original).unwrap();
    assert_eq!(masked, original);
    assert_eq!(state.config().await.unwrap(), original);
}
