use super::*;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::OriginalUri,
    http::{HeaderMap, Request},
    response::Response,
    routing::get,
};
use tower::ServiceExt;

mod automatic;
pub(super) use automatic::fixture_destination;

const DOUBAN: &str = "https://movie.douban.com/j/search_subjects?tag=a%26b&page_limit=20";
const COVER: &str = "https://img9.doubanio.com/view/photo/public/p1.jpg?size=small&rev=1";
const BGM: &str = "https://api.bgm.tv/v0/subjects/17";
const BGM_COVER: &str = "https://lain.bgm.tv/pic/cover/l/12/34/17.jpg";

#[test]
fn fixed_mirrors_keep_the_original_path_and_query() {
    for (channel, src, route, host) in [
        (DoubanData, DOUBAN, Direct, "movie.douban.com"),
        (
            DoubanData,
            DOUBAN,
            CmliussssCdnTencent,
            "movie.douban.cmliussss.net",
        ),
        (
            DoubanData,
            DOUBAN,
            CmliussssCdnAli,
            "movie.douban.cmliussss.com",
        ),
        (DoubanData, DOUBAN, CmliussssUnified, UNIFIED),
        (
            DoubanData,
            "https://m.douban.com/rexxar/api/v2/tv/17",
            CmliussssCdnTencent,
            "m.douban.cmliussss.net",
        ),
        (
            DoubanData,
            "https://m.douban.com/rexxar/api/v2/subject/recent_hot/movie",
            CmliussssCdnAli,
            "m.douban.cmliussss.com",
        ),
        (DoubanImage, COVER, Direct, "img9.doubanio.com"),
        (DoubanImage, COVER, Server, "img9.doubanio.com"),
        (DoubanImage, COVER, Img3, "img3.doubanio.com"),
        (DoubanImage, COVER, CmliussssCdnTencent, UNIFIED),
        (
            DoubanImage,
            COVER,
            CmliussssCdnAli,
            "img.doubanio.cmliussss.com",
        ),
        (BangumiData, BGM, Server, "api.bgm.tv"),
        (BangumiData, BGM, Cmliussss, UNIFIED),
        (BangumiData, BGM, Sakura, "api.bangumi.lol"),
        (BangumiImage, BGM_COVER, Direct, "lain.bgm.tv"),
        (BangumiImage, BGM_COVER, Server, "lain.bgm.tv"),
        (BangumiImage, BGM_COVER, Cmliussss, UNIFIED),
        (BangumiImage, BGM_COVER, Sakura, "lain.bangumi.lol"),
    ] {
        let original = Url::parse(src).unwrap();
        assert!(channel.permits(route));
        let url = destination(channel, route, &Value::Null, original.clone()).unwrap();
        assert_eq!(url.host_str(), Some(host));
        assert_eq!(url.path(), original.path());
        assert_eq!(url.query(), original.query());
    }
}

#[tokio::test]
async fn account_switches_keep_official_data_and_restore_each_configured_route() {
    use crate::storage::entities::{session, viewer};
    use sea_orm::{ActiveModelTrait, Set};

    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    for name in ["owner", "viewer"] {
        viewer::ActiveModel {
            username: Set(name.into()),
            hash: Set(String::new()),
            admin: Set(false),
            banned: Set(false),
            created: Set(0),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
    }
    let state = AppState {
        db,
        http: Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let config = json!({"SiteConfig":{
        "DoubanProxyType":"cmliussss-unified", "DoubanImageProxyType":"baidu",
        "BangumiApiType":"sakura", "BangumiImageProxyType":"cmliussss"
    }});
    crate::storage::save_config(&state.db, &config)
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    let cookie = format!("user_auth={:064x}", rand::random::<u128>());
    headers.insert(header::COOKIE, cookie.parse().unwrap());
    session::ActiveModel {
        username: Set("owner".into()),
        digest: Set(crate::account::session_digest(&headers).unwrap()),
        expires: Set(i64::MAX),
    }
    .insert(&state.db)
    .await
    .unwrap();
    let settings = crate::plugins::routes()
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::account::require_user,
        ))
        .with_state(state.clone());
    let toggle = |id: &str, enabled: bool| {
        settings.clone().oneshot(
            Request::put("/api/plugins")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(json!({"id":id,"enabled":enabled}).to_string()))
                .unwrap(),
        )
    };
    for (channel, src, mirror, direct) in [
        (DoubanData, DOUBAN, CmliussssUnified, Some(Direct)),
        (DoubanImage, COVER, Baidu, None),
        (BangumiData, BGM, Sakura, Some(Server)),
        (BangumiImage, BGM_COVER, Cmliussss, None),
    ] {
        let original = Url::parse(src).unwrap();
        let resolve =
            |user, requested| plan(&state, user, channel, &config, requested, original.clone());
        let site = resolve("owner", Some(Site)).await.unwrap();
        let Routes::Fixed((route, destination)) = &site else {
            panic!("a configured site route should be fixed");
        };
        assert_eq!(*route, mirror);
        assert_ne!(destination.host_str(), original.host_str());
        let id = channel.plugin_id();
        assert_eq!(toggle(id, false).await.unwrap().status(), StatusCode::OK);
        assert_eq!(resolve("viewer", None).await.unwrap(), site);
        assert_eq!(
            resolve("owner", Some(mirror)).await.unwrap_err().0,
            StatusCode::FORBIDDEN
        );
        for requested in [None, Some(Site), Some(Direct), direct] {
            let result = resolve("owner", requested).await;
            if let Some(official) = direct {
                assert_eq!(result.unwrap(), Routes::Fixed((official, original.clone())));
            } else {
                assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
            }
        }
        assert_eq!(toggle(id, true).await.unwrap().status(), StatusCode::OK);
        assert_eq!(resolve("owner", None).await.unwrap(), site);
    }
    state.plugins.shutdown().await.unwrap();
}

#[test]
fn configured_workers_and_prefixes_preserve_one_complete_target() {
    let cfg = json!({"VideoProxyConfig":{"proxyUrl":"https://worker.example/gateway"},"SiteConfig":{"BangumiImageProxy":"https://images.example"}});
    for (channel, route, src, expected) in [
        (
            DoubanImage,
            Baidu,
            COVER,
            "https://image.baidu.com/search/down",
        ),
        (BangumiData, Corsapi, BGM, "https://worker.example/gateway/"),
        (BangumiImage, Corsapi, BGM_COVER, "https://images.example/"),
    ] {
        let url = destination(channel, route, &cfg, Url::parse(src).unwrap()).unwrap();
        assert_eq!(url[..url::Position::AfterPath], *expected);
        assert_eq!(url.query_pairs().next().unwrap().1, src);
    }
    let url = destination(DoubanData, CorsProxyZwei, &cfg, Url::parse(DOUBAN).unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("ciao-cors.is-an.org"));
    assert_eq!(
        url::form_urlencoded::parse(&url.path().as_bytes()[1..])
            .next()
            .unwrap()
            .0,
        DOUBAN
    );
    let legacy = destination(DoubanData, CorsAnywhere, &cfg, Url::parse(DOUBAN).unwrap()).unwrap();
    assert_eq!(
        legacy.as_str(),
        format!("https://cors-anywhere.com/{DOUBAN}")
    );
    let cfg = json!({"SiteConfig":{"BangumiApiProxy":"https://catalog.example/root/?target="}});
    let url = destination(BangumiData, Custom, &cfg, Url::parse(BGM).unwrap()).unwrap();
    assert_eq!(url.query_pairs().next().unwrap().1, BGM);
}

#[test]
fn only_official_douban_data_requests_include_site_cookie() {
    let config = json!({"DoubanConfig":{"cookies":"fixture=yes"},"SiteConfig":{"DoubanProxyType":"custom","DoubanProxy":"https://catalog.example/?url="}});
    for route in [
        None,
        Some(Site),
        Some(Direct),
        Some(CmliussssUnified),
        Some(CorsProxyZwei),
    ] {
        let plan = Acceleration::<0>
            .resolve(&config, route, Url::parse(DOUBAN).unwrap())
            .unwrap();
        let req = request(DoubanData, &config, plan).unwrap().build().unwrap();
        assert_eq!(
            req.headers().contains_key(header::COOKIE),
            route == Some(Direct)
        );
        assert!(!req.headers().contains_key(header::AUTHORIZATION));
    }
    assert_eq!(
        original_image(DoubanImage, &COVER.replace("https:", "http:"))
            .unwrap()
            .as_str(),
        COVER
    );
}

async fn fixture(OriginalUri(uri): OriginalUri, headers: HeaderMap) -> Response {
    assert!(!headers.contains_key(header::COOKIE));
    assert!(!headers.contains_key(header::AUTHORIZATION));
    if uri.path() == "/catalog/calendar" {
        return Json(json!([{"weekday":{"id":1},"items":[{"id":17,"name_cn":"番組","images":{"common":BGM_COVER}}]}])).into_response();
    }
    if uri.path() == "/catalog/v0/subjects/17" {
        return Json(json!({"name":"Season","summary":"Plot","images":{"large":BGM_COVER}}))
            .into_response();
    }
    let status = match uri.path() {
        "/catalog/v0/subjects/18" => Some(StatusCode::NOT_FOUND),
        "/catalog/v0/subjects/19" => Some(StatusCode::SERVICE_UNAVAILABLE),
        "/catalog/v0/subjects/20" => Some(StatusCode::UNAUTHORIZED),
        "/catalog/v0/subjects/21" => Some(StatusCode::TOO_MANY_REQUESTS),
        _ => None,
    };
    if let Some(status) = status {
        return status.into_response();
    }
    let (_, target) = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
        .next()
        .unwrap();
    let url = Url::parse(&target).unwrap();
    match url.path() {
        "/j/search_subjects" => {
            assert!(url.query_pairs().any(|p| p.0 == "tag" && p.1 == "a&b"));
            Json(json!({"subjects":[{"id":17,"title":"Film","cover":COVER}]})).into_response()
        }
        "/rexxar/api/v2/subject/recent_hot/tv" => {
            Json(json!({"items":[{"id":17,"title":"Film","pic":{"normal":COVER}}]})).into_response()
        }
        "/rexxar/api/v2/movie/recommend" => {
            Json(json!({"items":[{"id":17,"type":"movie","title":"Film"}]})).into_response()
        }
        "/rexxar/api/v2/tv/17" => {
            Json(json!({"title":"Film","intro":"Plot","pic":{"large":COVER}})).into_response()
        }
        "/view/photo/public/p1.jpg" | "/pic/cover/l/12/34/17.jpg" => (
            [(header::CONTENT_TYPE, "application/octet-stream")],
            include_bytes!("../../../web/public/icon-64.png").as_slice(),
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
async fn configured_site_serves_both_catalogues_details_and_posters() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let upstream = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(get(fixture)))
            .await
            .unwrap()
    });
    let prefix = format!("{base}/fetch?url=");
    let mut config = json!({"SiteConfig":{"DoubanProxyType":"custom","DoubanProxy":prefix,"DoubanImageProxyType":"custom","DoubanImageProxy":prefix,"BangumiApiType":"custom","BangumiApiProxy":format!("{base}/catalog/"),"BangumiImageProxyType":"custom","BangumiImageProxy":prefix},"DoubanConfig":{"cookies":"fixture=yes"}});
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(&db, &config).await.unwrap();
    let state = AppState {
        db: db.clone(),
        http: Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let app = super::super::routes()
        .merge(crate::config::routes())
        .route("/api/server-config", get(crate::config::public))
        .layer(axum::Extension(crate::account::User {
            username: "owner".into(),
            role: "owner",
            admin: true,
        }))
        .with_state(state);
    async fn fetch(app: &Router, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let res = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let (parts, body) = res.into_parts();
        (
            parts.status,
            parts.headers,
            to_bytes(body, 1024 * 1024).await.unwrap().to_vec(),
        )
    }
    let (_, _, public) = fetch(&app, "/api/server-config").await;
    let public = String::from_utf8(public).unwrap();
    assert!(!public.contains(&base));
    assert!(!public.contains("fixture=yes"));
    assert_eq!(
        serde_json::from_str::<Value>(&public).unwrap()["providerRoutes"],
        json!({"doubanData":"custom","doubanImage":"custom","bangumiData":"custom","bangumiImage":"custom"})
    );
    for (path, pointer, expected) in [
        ("/api/douban?tag=a%26b", "/items/0/title", "Film"),
        (
            "/api/douban/categories?kind=tv&category=all&type=all",
            "/items/0/image",
            COVER,
        ),
        ("/api/douban/recommends", "/items/0/title", "Film"),
        (
            "/api/douban/details?id=17&type=tv&route=site",
            "/summary",
            "Plot",
        ),
        ("/api/bangumi/calendar?weekday=1", "/items/0/title", "番組"),
        ("/api/bangumi/details?id=17", "/image", BGM_COVER),
    ] {
        let (status, headers, body) = fetch(&app, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(
            serde_json::from_slice::<Value>(&body)
                .unwrap()
                .pointer(pointer)
                .unwrap(),
            expected
        );
        if pointer.starts_with("/items/") && path.starts_with("/api/douban") {
            assert_eq!(headers[header::CACHE_CONTROL], "private, no-cache");
            let conditional = app
                .clone()
                .oneshot(
                    Request::get(path)
                        .header(header::IF_NONE_MATCH, "*")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(conditional.status(), StatusCode::NOT_MODIFIED, "{path}");
            assert_eq!(conditional.headers()[header::ETAG], headers[header::ETAG]);
        }
    }
    for (provider, original) in [("douban", COVER), ("bangumi", BGM_COVER)] {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("url", original)
            .finish();
        let (status, headers, bytes) =
            fetch(&app, &format!("/api/provider-image/{provider}?{query}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            bytes,
            include_bytes!("../../../web/public/icon-64.png").as_slice()
        );
    }
    for (id, expected) in [
        (18, StatusCode::NOT_FOUND),
        (19, StatusCode::SERVICE_UNAVAILABLE),
        (20, StatusCode::UNAUTHORIZED),
        (21, StatusCode::TOO_MANY_REQUESTS),
    ] {
        let (status, _, body) = fetch(&app, &format!("/api/bangumi/details?id={id}")).await;
        assert_eq!(status, expected);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"],
            format!("Provider returned HTTP {}", expected.as_u16())
        );
    }
    assert_eq!(crate::storage::config(&db).await.unwrap().unwrap(), config);
    let response = app
        .oneshot(
            Request::post("/api/admin/site")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"Announcement":"fixture announcement"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    config["SiteConfig"]["Announcement"] = json!("fixture announcement");
    assert_eq!(crate::storage::config(&db).await.unwrap().unwrap(), config);
    upstream.abort();
}

#[tokio::test]
async fn douban_listing_revalidates_with_the_upstream_and_checks_live_access() {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use crate::storage::entities::{session, viewer};
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};

    const UPSTREAM_TAG: &str = "\"proxy-version-1\"";
    const LAST_MODIFIED: &str = "Wed, 21 Oct 2015 07:28:00 GMT";
    const PATH: &str = "/api/douban/recommends";
    let film = |title, extra| {
        Json(json!({"items":[{"id":17,"type":"movie","title":title,"extra":extra}]}))
    };
    let official = |title, extra| {
        (
            [
                (header::CACHE_CONTROL, "must-revalidate, no-cache, private"),
                (header::EXPIRES, "Sun, 01 Jan 2006 00:00:00 GMT"),
            ],
            film(title, extra),
        )
            .into_response()
    };
    let replies = Arc::new(Mutex::new(VecDeque::from([
        (
            [
                (header::ETAG, UPSTREAM_TAG),
                (header::LAST_MODIFIED, LAST_MODIFIED),
            ],
            film("Film", 1),
        )
            .into_response(),
        StatusCode::NOT_MODIFIED.into_response(),
        ([(header::LAST_MODIFIED, LAST_MODIFIED)], film("Film", 2)).into_response(),
        StatusCode::NOT_MODIFIED.into_response(),
        official("Film", 3),
        official("Film", 4),
        official("Updated", 5),
        StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Json(json!({"items":[false]})).into_response(),
        StatusCode::NOT_MODIFIED.into_response(),
        official("Updated", 6),
    ])));
    let (requests, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let upstream = tokio::spawn(async move {
        let handler = move |OriginalUri(uri): OriginalUri, headers: HeaderMap| {
            let reply = replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted request");
            requests.send((uri, headers)).unwrap();
            async { reply }
        };
        axum::serve(listener, Router::new().route("/fetch", get(handler)))
            .await
            .unwrap()
    });

    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(
        &db,
        &json!({"SiteConfig":{"DoubanProxyType":"custom","DoubanProxy":format!("{base}/fetch?url=")}}),
    )
    .await
    .unwrap();
    viewer::ActiveModel {
        username: Set("owner".into()),
        hash: Set(String::new()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let cookie = format!("user_auth={:064x}", rand::random::<u128>());
    let mut auth = HeaderMap::new();
    auth.insert(header::COOKIE, cookie.parse().unwrap());
    let digest = crate::account::session_digest(&auth).unwrap();
    session::ActiveModel {
        username: Set("owner".into()),
        digest: Set(digest.clone()),
        expires: Set(i64::MAX),
    }
    .insert(&db)
    .await
    .unwrap();
    let state = AppState {
        db,
        http: Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let catalog = state
        .plugins
        .service::<crate::discovery::DoubanCatalog>()
        .unwrap();
    let app = crate::app(state.clone());
    let fetch = |tag: &HeaderValue| {
        app.clone().oneshot(
            Request::get(PATH)
                .header(header::COOKIE, &cookie)
                .header(header::IF_NONE_MATCH, tag)
                .body(Body::empty())
                .unwrap(),
        )
    };
    let assert_upstream = |headers: &HeaderMap, etag, last_modified| {
        assert_eq!(
            headers
                .get(header::IF_NONE_MATCH)
                .map(|v| v.to_str().unwrap()),
            etag
        );
        assert_eq!(
            headers
                .get(header::IF_MODIFIED_SINCE)
                .map(|v| v.to_str().unwrap()),
            last_modified
        );
        assert!(!headers.contains_key(header::COOKIE));
        assert!(!headers.contains_key(header::AUTHORIZATION));
    };
    let initial = fetch(&HeaderValue::from_static("\"browser-supplied\""))
        .await
        .unwrap();
    assert_eq!(initial.status(), StatusCode::OK);
    assert_eq!(
        initial.headers()[header::CACHE_CONTROL],
        "private, no-cache"
    );
    assert_eq!(initial.headers()[header::VARY], "Cookie, Accept-Encoding");
    let first_tag = initial.headers()[header::ETAG].clone();
    assert!(first_tag.to_str().unwrap().starts_with("W/\""));
    let (uri, headers) = observed.try_recv().unwrap();
    assert_upstream(&headers, None, None);
    let key = ListKey::new(
        &(Custom, Url::parse(&format!("{base}{uri}")).unwrap()),
        "",
        DoubanList::Recommendations,
    );

    let strong = first_tag.to_str().unwrap().strip_prefix("W/").unwrap();
    let alternatives = format!("\"another,unrelated\", {strong}").parse().unwrap();
    let hit = fetch(&alternatives).await.unwrap();
    assert_eq!(hit.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(hit.headers()[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(hit.headers()[header::VARY], "Cookie, Accept-Encoding");
    assert_eq!(hit.headers()[header::ETAG], first_tag);
    assert!(to_bytes(hit.into_body(), 32).await.unwrap().is_empty());
    assert!(observed.try_recv().is_err(), "fresh hit fetched upstream");

    for (etag, last_modified) in [
        (Some(UPSTREAM_TAG), Some(LAST_MODIFIED)), // 304 retains both validators
        (Some(UPSTREAM_TAG), Some(LAST_MODIFIED)), // 200 replaces the validator set
        (None, Some(LAST_MODIFIED)),               // 304 with Last-Modified alone
        (None, Some(LAST_MODIFIED)),               // 200 with no source validators
        (None, None), // Same normalized value after an unconditional 200
    ] {
        catalog.cache.expire_listing(&key).await;
        let response = fetch(&first_tag).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(response.headers()[header::ETAG], first_tag);
        assert_upstream(&observed.try_recv().unwrap().1, etag, last_modified);
    }

    catalog.cache.expire_listing(&key).await;
    let changed = fetch(&first_tag).await.unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    let current_tag = changed.headers()[header::ETAG].clone();
    assert_ne!(current_tag, first_tag);
    let body = to_bytes(changed.into_body(), 1024).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["items"][0]["title"],
        "Updated"
    );
    assert_upstream(&observed.try_recv().unwrap().1, None, None);

    for failure in ["temporary outage", "malformed payload"] {
        catalog.cache.expire_listing(&key).await;
        let fallback = fetch(&current_tag).await.unwrap();
        assert_eq!(fallback.status(), StatusCode::NOT_MODIFIED, "{failure}");
        assert_eq!(fallback.headers()[header::ETAG], current_tag);
        assert_upstream(&observed.try_recv().unwrap().1, None, None);
        let cooled = fetch(&first_tag).await.unwrap();
        assert_eq!(cooled.status(), StatusCode::OK);
        assert_eq!(to_bytes(cooled.into_body(), 1024).await.unwrap(), body);
        assert!(observed.try_recv().is_err(), "cooldown fetched upstream");
    }
    catalog.cache.expire_listing(&key).await;
    let unsolicited = fetch(&current_tag).await.unwrap();
    assert_eq!(unsolicited.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        unsolicited.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert!(!unsolicited.headers().contains_key(header::ETAG));
    assert_upstream(&observed.try_recv().unwrap().1, None, None);

    assert_eq!(
        fetch(&current_tag).await.unwrap().status(),
        StatusCode::NOT_MODIFIED
    );
    assert_upstream(&observed.try_recv().unwrap().1, None, None);
    let opt_out = app
        .clone()
        .oneshot(
            Request::put("/api/plugins")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"id":"douban-catalog","enabled":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(opt_out.status(), StatusCode::OK);
    let denied = fetch(&current_tag).await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(!denied.headers().contains_key(header::ETAG));

    session::Entity::delete_by_id(digest)
        .exec(&state.db)
        .await
        .unwrap();
    let logged_out = fetch(&current_tag).await.unwrap();
    assert_eq!(logged_out.status(), StatusCode::UNAUTHORIZED);
    assert!(!logged_out.headers().contains_key(header::ETAG));
    assert!(
        observed.try_recv().is_err(),
        "denied request fetched upstream"
    );
    upstream.abort();
    state.plugins.shutdown().await.unwrap();
}
