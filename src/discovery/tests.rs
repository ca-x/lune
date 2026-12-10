use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::json;
use tower::ServiceExt;

#[test]
fn status_applies_flags_and_redacts_private_config() {
    let config = json!({"YouTubeConfig":{"enabled":true,"apiKey":"server-secret","enableDemo":true},"BilibiliConfig":{"enabled":false},"SiteConfig":{"TMDBApiKey":"server-secret","EnableTMDBActorSearch":false},"AIRecommendConfig":{"enabled":true,"apiKey":"server-secret","model":"m","apiUrl":"file:///private"},"NetDiskConfig":{"enabled":true,"pansouUrl":"http://private-host"},"api_site":{"drama":{"type":"shortdrama","disabled":true,"api":"https://private-host/api"}}});
    let status = serde_json::to_value(settings::Providers::from_config(&config, false)).unwrap();
    let entry = |id: &str| {
        status["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap()
    };
    assert_eq!(entry("youtube")["reason"], "demo");
    assert_eq!(entry("bilibili")["reason"], "disabled");
    assert_eq!(entry("ai")["reason"], "unconfigured");
    assert_eq!(entry("shortdrama")["available"], false);
    assert_eq!(entry("netdisk")["available"], true);
    assert_eq!(status["tmdbActor"], false);
    assert_eq!(status["tmdbReleases"], true);
    assert!(!status.to_string().contains("server-secret"));
    assert!(!status.to_string().contains("private-host"));
}
#[test]
fn youtube_handles_both_id_shapes_and_next_tokens() {
    let data = json!({"nextPageToken":"opaque","items":[{"id":"i_0ytK_s9Fo","snippet":{"title":"A &amp; B"}},{"id":{"videoId":"M7lc1UVf-VE"},"snippet":{"title":"D"}},{"id":{"channelId":"channel"},"snippet":{"title":"C"}}]});
    let page = videos::youtube_page(&data).unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].title, "A & B");
    assert_eq!(
        page.items[1].url,
        "https://www.youtube.com/watch?v=M7lc1UVf-VE"
    );
    assert_eq!(page.next.as_deref(), Some("opaque"));
    assert!(videos::youtube_page(&json!({"error":{}})).is_err());
}
#[test]
fn bilibili_strips_search_highlighting_and_preserves_empty_results() {
    let data = json!({"code":0,"data":{"numPages":2,"result":[{"bvid":"BV1Ua1XzcEdN","pic":"//i.example/1","title":"<em class=\"keyword\">A</em> &amp; B"}]}});
    let page = videos::bilibili_page(&data, 1, true).unwrap();
    assert_eq!(page.items[0].title, "A & B");
    assert_eq!(page.items[0].image, "https://i.example/1");
    assert_eq!(page.next.as_deref(), Some("2"));
    assert!(videos::bilibili_page(&json!({"code":-412}), 1, true).is_err());
    assert!(
        videos::bilibili_page(&json!({"code":0,"data":{"numResults":0}}), 1, true)
            .unwrap()
            .items
            .is_empty()
    );
}
#[test]
fn douban_handles_both_catalogues_and_unsafe_covers() {
    let tag =
        json!({"subjects":[{"id":"42","title":"Film","rate":"8.4","cover":"javascript:alert(1)"}]});
    let page = catalogues::douban_page(&tag, 1, catalogues::DoubanList::Tags).unwrap();
    assert_eq!(page.items[0].rating, "8.4");
    assert!(page.items[0].image.is_empty());
    let cat =
        json!({"data":[{"id":42,"title":"Film","rate":"8.4","cover":"https://img.example/p"}]});
    assert_eq!(
        catalogues::douban_page(&cat, 1, catalogues::DoubanList::Chart)
            .unwrap()
            .next
            .as_deref(),
        None
    );
    let full =
        json!({"data":(0..20).map(|id| json!({"id":id,"title":"Film"})).collect::<Vec<_>>()});
    assert_eq!(
        catalogues::douban_page(&full, 1, catalogues::DoubanList::Chart)
            .unwrap()
            .next
            .as_deref(),
        Some("2")
    );
}

#[test]
fn douban_person_credits_match_the_requested_role() {
    let data = json!({
        "total": 2,
        "items": [
            {
                "target_type": "movie",
                "target": {
                    "id": "1",
                    "title": "A film",
                    "card_subtitle": "中国大陆 / 剧情 / 张艺谋 / 张若昀 李沁",
                    "cover_url": "https://img.example/a.jpg",
                    "year": "2024",
                    "rating": {"value": 8.1}
                }
            },
            {
                "target_type": "tv",
                "target": {
                    "id": "2",
                    "title": "A series",
                    "card_subtitle": "中国大陆 / 剧情 / 张若昀 / 李沁",
                    "year": "2023"
                }
            }
        ]
    });
    let actor =
        catalogues::person_listing(&data, 1, "张若昀", catalogues::PersonRole::Actor).unwrap();
    assert_eq!(
        actor.items.len(),
        1,
        "actor role must only match the cast field"
    );
    assert_eq!(actor.items[0].id, "1");
    assert_eq!(
        actor.total, 1,
        "the count describes matched credits, not upstream rows"
    );
    let director =
        catalogues::person_listing(&data, 1, "张若昀", catalogues::PersonRole::Director).unwrap();
    assert_eq!(
        director.items.len(),
        1,
        "director role must only match the director field"
    );
    assert_eq!(director.items[0].id, "2");
    let unrelated =
        catalogues::person_listing(&data, 1, "巩俐", catalogues::PersonRole::Actor).unwrap();
    assert!(unrelated.items.is_empty());
}
#[test]
fn rss_handles_cdata_escaping_and_rejects_html_or_invalid_links() {
    let xml=br#"<rss><channel><item><guid>unique</guid><title><![CDATA[A & B]]></title><link>https://example.org/?a=1&amp;b=2</link><pubDate>Sat, 1 Aug 2026 00:00:00 GMT</pubDate></item><item><title>Bad</title><link>data:text/html,bad</link></item></channel></rss>"#;
    let out = feeds::parse(xml, feeds::Feed::Mikan, 1).unwrap();
    assert_eq!(out.items.len(), 1);
    assert_eq!(out.items[0].title, "A & B");
    assert!(out.items[0].url.ends_with("a=1&b=2"));
    assert!(out.next.is_none());
    assert!(feeds::parse(b"<html/>", feeds::Feed::Mikan, 1).is_err());
}
#[test]
fn calendar_only_accepts_valid_dates() {
    for s in ["2024-02-29", "2026-12-31", "2000-02-29"] {
        assert!(tmdb::date(s), "{s}");
    }
    for s in [
        "2025-02-29",
        "2026-04-31",
        "1900-02-29",
        "2026-00-10",
        "2026-01-00",
        "bad",
        "20界-月-日",
    ] {
        assert!(!tmdb::date(s), "{s}");
    }
}
#[test]
fn netdisk_filters_clouds_and_propagates_application_errors() {
    let data = json!({"code":0,"data":{"merged_by_type":{"quark":[{"url":"https://pan.example/r","note":"Film","password":"ABCD"}],"other":[{"url":"https://other.example/"}]}}});
    let page = services::pansou_page(&data, &["quark"]).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].access_code, "ABCD");
    assert!(services::pansou_page(&json!({"code":500}), &[]).is_err());
}

#[tokio::test]
async fn routes_gate_disabled_providers_and_reject_unknown_arguments() {
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    let config = json!({"YouTubeConfig":{"enabled":false,"apiKey":"unused"},"BilibiliConfig":{"enabled":false},"AcgConfig":{"enabled":false},"SiteConfig":{"TMDBApiKey":"unused","EnableTMDBActorSearch":false},"NetDiskConfig":{"enabled":true,"pansouUrl":"http://127.0.0.1","enabledCloudTypes":[]}});
    crate::storage::save_config(&db, &config).await.unwrap();
    let state = AppState {
        db,
        http: reqwest::Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let app = routes().with_state(state.clone());
    for (path, status) in [
        ("/api/youtube/popular", 403),
        ("/api/youtube/video?id=M7lc1UVf-VE", 403),
        ("/api/bilibili/video?id=BV1Ua1XzcEdN", 403),
        ("/api/bilibili/video?id=BV1Ua1XzcEdN&url=other", 400),
        ("/api/bilibili/search?q=hi", 403),
        ("/api/acg/mikan?q=hi", 403),
        ("/api/tmdb/actor?actor=hi", 403),
        (
            "/api/release-calendar?dateFrom=2026-04-31&dateTo=2026-04-31",
            400,
        ),
        ("/api/netdisk/search?q=film&url=https://other.test", 400),
        ("/api/douban?type=podcast&tag=hot", 400),
        ("/api/acg/unknown?q=hi", 400),
        ("/api/netdisk/search?q=film", 200),
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::from_u16(status).unwrap(),
            "{path}"
        );
        if status == 200 {
            let body = to_bytes(response.into_body(), 2048).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"items":[]})
            );
        }
    }
    crate::storage::save_config(
        &state.db,
        &json!({"YouTubeConfig":{"enabled":true,"apiKey":"unused"},"BilibiliConfig":{"enabled":true}}),
    )
    .await
    .unwrap();
    for path in [
        "/api/youtube/video?id=https%3A%2F%2Fexample.test",
        "/api/bilibili/video?id=BV1Ua1XzcEdN%2F",
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn configured_services_call_only_the_configured_operations() {
    use axum::{
        extract::Query,
        http::HeaderMap,
        routing::{get, post},
    };
    use std::collections::HashMap;
    let upstream = Router::new()
        .route("/pan/api/search",post(async |Json(body):Json<Value>| {
            assert_eq!(body,json!({"kw":"a & b","res":"merge","cloud_types":["quark"]}));
            Json(json!({"data":{"merged_by_type":{"quark":[{"note":"Drive match","url":"https://pan.example/r"}]}}}))
        }))
        .route("/v1/chat/completions",post(async |headers:HeaderMap,Json(body):Json<Value>| {
            assert_eq!(headers["authorization"],"Bearer local-test-key");
            assert_eq!(body["model"],"test-model");assert_eq!(body["max_tokens"],300);assert_ne!(body["stream"],true);
            assert!(body["messages"][0]["content"].as_str().unwrap().contains("English"));
            assert_eq!(body["messages"][1],json!({"role":"user","content":"Film request"}));
            Json(json!({"choices":[{"message":{"content":"A recommendation"}}]}))
        }))
        .route("/cms",get(async |Query(q):Query<HashMap<String,String>>| {
            if q["ac"]=="list" {return Json(json!({"class":[{"type_id":"8","type_name":"短剧精选"},{"type_id":2,"type_name":"电影"},{"type_id":9,"type_name":"短剧·黑丝诱惑"}]}));}
            assert_eq!(q["ac"],"detail");assert_eq!(q["pg"],"1");
            assert!(q.get("wd").is_some_and(|w|w=="show")||q.get("t").is_some_and(|id|id=="8"));
            Json(json!({"pagecount":"2","list":[
                {"type_id":8,"vod_name":"Drama","vod_id":"3","vod_class":"电影解说"},
                {"type_id":2,"vod_name":"Other","vod_id":"4"},
                {"type_id":8,"vod_name":"Restricted drama","vod_id":"5","certification":"Ｒ－１８"}
            ]}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let cfg = json!({"NetDiskConfig":{"enabled":true,"pansouUrl":format!("{base}/pan/"),"enabledCloudTypes":["quark"]},"AIRecommendConfig":{"enabled":true,"apiUrl":format!("{base}/v1/chat/completions"),"model":"test-model","apiKey":"local-test-key","maxTokens":300},"api_site":{"drama x":{"type":"shortdrama","api":format!("{base}/cms")}}});
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(&db, &cfg).await.unwrap();
    let state = AppState {
        db,
        http: reqwest::Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let app = routes()
        .with_state(state.clone())
        .layer(axum::Extension(crate::account::User {
            username: "viewer".into(),
            admin: false,
            role: "user",
        }));
    let post_prompt = || {
        Request::post("/api/ai-recommend")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"prompt":" Film request ","lang":"en"}"#))
            .unwrap()
    };
    assert_eq!(
        app.clone().oneshot(post_prompt()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    async fn ai_status(app: Router) -> Value {
        let response = app
            .oneshot(
                Request::get("/api/discovery/providers?expectedUser=viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        body["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|status| status["id"] == "ai")
            .unwrap()
            .clone()
    }
    assert_eq!(ai_status(app.clone()).await["available"], false);
    use sea_orm::{ActiveModelTrait, Set};
    crate::storage::entities::viewer::ActiveModel {
        username: Set("viewer".into()),
        hash: Set("test-hash".into()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&state.db)
    .await
    .unwrap();
    crate::storage::put(
        &state.db,
        "viewer",
        crate::plugins::preferences::OPT_IN,
        &crate::plugins::preferences::key(AI_PLUGIN_ID),
        json!(AI_PLUGIN_ID),
    )
    .await
    .unwrap();
    assert_eq!(ai_status(app.clone()).await["available"], true);
    let wrong_account = Request::post("/api/ai-recommend?expectedUser=someone-else")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"prompt":"should never reach the provider"}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(wrong_account).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    for (req, expected) in [
        (post_prompt(), json!({"text":"A recommendation"})),
        (
            Request::get("/api/netdisk/search?q=a%20%26%20b")
                .body(Body::empty())
                .unwrap(),
            json!({"items":[{"id":"https://pan.example/r","title":"Drive match","url":"https://pan.example/r","subtitle":"quark"}]}),
        ),
        (
            Request::get("/api/shortdrama/list")
                .body(Body::empty())
                .unwrap(),
            json!({"items":[{"id":"drama x:3","title":"Drama","url":"/play?source=drama+x&id=3","subtitle":"drama x"}],"next":"2"}),
        ),
        (
            Request::get("/api/shortdrama/search?q=show")
                .body(Body::empty())
                .unwrap(),
            json!({"items":[{"id":"drama x:3","title":"Drama","url":"/play?source=drama+x&id=3","subtitle":"drama x"}],"next":"2"}),
        ),
    ] {
        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 4096).await.unwrap())
                .unwrap(),
            expected
        );
    }
    crate::storage::save_config(&state.db, &json!({}))
        .await
        .unwrap();
    assert_eq!(
        app.oneshot(post_prompt()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    task.abort();
}

#[tokio::test]
async fn drama_sources_follow_the_viewers_catalog_permissions() {
    let cfg = json!({"UserConfig":{"Users":[{"username":"tagged","tags":["family"]},{"username":"override","tags":["family"],"enabledApis":["other"]}],"Tags":[{"name":"family","enabledApis":["family"]}]},"api_site":{"family":{"type":"shortdrama","api":"https://a.test/"},"other":{"type":"shortdrama","api":"https://b.test/"},"hidden":{"type":"shortdrama","disabled":true,"api":"https://c.test/"}}});
    let state = AppState {
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
        http: reqwest::Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
    };
    for (user, expected) in [
        ("tagged", vec!["family"]),
        ("override", vec!["other"]),
        ("new user", vec!["family", "other"]),
    ] {
        let keys: Vec<_> = settings::drama_sources(&state, &cfg, user)
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.key)
            .collect();
        assert_eq!(keys, expected);
    }
}

#[test]
fn bangumi_filters_days_and_falls_back_to_the_original_title() {
    let data = json!([{"weekday":{"id":7},"items":[{"id":1,"name":"Original","name_cn":"中文名"}]},{"weekday":{"id":1},"items":[{"id":2,"name":"Original only","name_cn":""}]}]);
    let week = catalogues::bangumi_calendar(&data, None).unwrap();
    assert_eq!(week.items[0].title, "中文名");
    assert_eq!(week.items[0].subtitle, "Original");
    let day = catalogues::bangumi_calendar(&data, Some(1)).unwrap();
    assert_eq!(day.items.len(), 1);
    assert_eq!(day.items[0].title, "Original only");
    assert_eq!(day.items[0].url, "https://bgm.tv/subject/2");
}
#[test]
fn tmdb_maps_tv_and_movie_dates_and_stops_at_the_last_page() {
    use catalogues::Media;
    let tv = json!({"total_pages":2,"results":[{"id":9,"name":"Pilot","first_air_date":"2026-06-15","vote_average":8.27,"poster_path":"/poster.jpg"}]});
    let page = tmdb::release_results(&tv, Media::Tv, 1).unwrap();
    assert_eq!(page.next.as_deref(), Some("2"));
    assert_eq!(page.items[0].url, "https://www.themoviedb.org/tv/9");
    assert_eq!(page.items[0].date, "2026-06-15");
    assert_eq!(page.items[0].rating, "8.3");
    let movie = json!({"total_pages":2,"results":[{"id":8,"title":"Premiere","release_date":"2026-09-16"}]});
    let page = tmdb::release_results(&movie, Media::Movie, 2).unwrap();
    assert!(page.next.is_none());
    assert_eq!(page.items[0].date, "2026-09-16");
    assert_eq!(page.items[0].title, "Premiere");
}

#[test]
fn top_charts_preserve_upstream_order_and_stop_at_250() {
    let douban = json!({"total":250,"subject_collection_items":[
        {"id":"323","title":"First","rating":{"value":9.4},"pic":{"normal":"https://img.doubanio.com/cover.jpg"}},
        {"id":"123","title":"Second","rating":{"value":9.5}}
    ]});
    let first = catalogues::douban_page(&douban, 1, catalogues::DoubanList::Top250).unwrap();
    assert_eq!(first.items[0].id, "323");
    assert_eq!(first.items[0].rating, "9.4");
    assert_eq!(first.next.as_deref(), Some("2"));
    let douban_last = json!({"total":500,"subject_collection_items":(1..=20).map(|id| json!({"id":id,"title":"Film"})).collect::<Vec<_>>()});
    let last = catalogues::douban_page(&douban_last, 13, catalogues::DoubanList::Top250).unwrap();
    assert_eq!(last.items.len(), 10);
    assert!(last.next.is_none());

    let tmdb = json!({"total_pages":200,"results":(1..=20).map(|id| json!({"id": id, "name": "TV", "vote_average": 8.2})).collect::<Vec<_>>()});
    let last = tmdb::title_results(&tmdb, catalogues::Media::Tv, 13, Some(10)).unwrap();
    assert_eq!(last.items.len(), 10);
    assert_eq!(last.items[9].url, "https://www.themoviedb.org/tv/10");
    assert!(last.next.is_none());
}

#[test]
fn video_ids_must_be_exact_before_linking_to_a_player() {
    let bad_youtube = json!({"items":[{"id":"spaces here","snippet":{"title":"invalid"}},{"id":"tooShort","snippet":{"title":"invalid"}},{"id":"M7lc1UVf-VE/","snippet":{"title":"invalid"}}]});
    assert!(videos::youtube_page(&bad_youtube).unwrap().items.is_empty());
    let bad_bili = json!({"code":0,"data":{"list":[{"bvid":"BV","title":"short"},{"bvid":"BV1Xx/y12345","title":"invalid characters"},{"bvid":"BV2Ua1XzcEdN","title":"invalid prefix"}]}});
    assert!(
        videos::bilibili_page(&bad_bili, 1, false)
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn rss_keeps_the_enclosure_alongside_its_release_page() {
    let hash = "magnet:?xt=urn:btih:0123456789012345678901234567890123456789";
    let xml = format!(
        r#"<rss><channel><item><title>Both</title><link>https://a.test/page</link><enclosure url="{hash}"/></item><item><title>Only torrent</title><enclosure href="https://a.test/test.torrent"/></item><item><title>Invalid</title><enclosure url="magnet:?xt=urn:btih:no"/></item><item><title>Bad link</title><enclosure url="javascript:alert(1)"/></item></channel></rss>"#
    );
    let list = feeds::parse(xml.as_bytes(), feeds::Feed::Dmhy, 1).unwrap();
    assert_eq!(list.items.len(), 2);
    assert_eq!(list.items[0].url, "https://a.test/page");
    assert_eq!(list.items[0].enclosure, hash);
    assert!(list.items[1].url.is_empty());
    assert_eq!(list.items[1].enclosure, "https://a.test/test.torrent");
}
