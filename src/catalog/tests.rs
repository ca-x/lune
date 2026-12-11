use super::*;
use crate::catalog::{cms, live};

#[test]
fn keeps_longest_playable_route_and_first_tie() {
    let site = Source {
        key: "a".into(),
        name: "档案馆".into(),
        address: "http://media.test/api".into(),
        ..Source::default()
    };
    let item = json!({"vod_id":12,"vod_name":"  春日   信件 ","vod_year":"2021年","vod_content":"<p>春</p><p>风 &amp; 雨</p>","vod_play_url":"片花$https://m.test/p.m3u8$$$上$https://m.test/1.m3u8#下$https://m.test/2.m3u8$$$一$https://b.test/1.m3u8#二$https://b.test/2.m3u8"});
    let film = cms::video(&site, &item, false).expect("a playable video");
    assert_eq!(film["id"], "12");
    assert_eq!(film["title"], "春日 信件");
    assert_eq!(film["year"], "2021");
    assert_eq!(film["desc"], "春\n风 & 雨");
    assert_eq!(film["episodes_titles"], json!(["上", "下"]));
    assert_eq!(film["episodes"][1], "https://m.test/2.m3u8");
}

#[test]
fn reads_legacy_aliases_and_preserves_category_id_type() {
    let payload = json!({"class":[
        {"typeid":6,"typename":"国产剧"}, {"id":"42","name":"日韩剧"}, {"id":2},
        {"id":"27","name":"黑絲誘惑"}
    ]});
    assert_eq!(
        cms::categories(&payload),
        json!([
            {"type_id":6,"type_name":"国产剧"}, {"type_id":"42","type_name":"日韩剧"},
            {"type_id":"27","type_name":"黑絲誘惑","is_adult":true}
        ])
    );
}

#[test]
fn adult_categories_normalize_explicit_labels_and_preserve_ordinary_genres() {
    for label in [
        "黑絲誘惑",
        "制服誘惑",
        "韓國倫理",
        "理論片",
        "裏番動畫",
        "港澳臺三級",
        "電影／１８＋",
        "18&#43;",
        "１８\u{200b}禁专区",
        "Ｒ－１８",
        "影视（ＮＣ－１７）",
        "R18G",
        "国内、【ＳＷＡＧ】",
        "「ＮＳＦＷ」",
        "独家 / TV–MA",
    ] {
        assert!(adult_category(label), "{label}");
    }
    for label in [
        "家庭伦理剧",
        "社会福利纪录片",
        "影片会员福利",
        "理论教学片",
        "电影解说",
        "同性片",
        "Cosplay",
        "门事件",
        "国产传媒",
        "Young Adult",
        "Swagger",
        "2018+",
        "118+",
        "movies-xxxiv",
    ] {
        assert!(!adult_category(label), "{label}");
    }
}

#[test]
fn mixed_source_search_preserves_adult_classification() {
    let mut config = json!({
        "api_site": {"mixed": {"api": "https://cms.test/api"}},
        "SiteConfig": {"ShowAdultContent": false, "DisableYellowFilter": true}
    });
    let restricted = Sources::new(&config, "viewer");
    config["SiteConfig"]["ShowAdultContent"] = json!(true);
    let allowed = Sources::new(&config, "viewer");
    let site = restricted.site("mixed").unwrap();

    for (category, class, adult) in [
        ("喜剧片", "喜剧,爱情,情色", true),
        ("写真热舞", "", true),
        ("寫真熱舞", "", true),
        ("惊悚片", "剧情、Ｒ－１８", true),
        ("喜剧片", "喜剧,爱情", false),
        ("家庭倫理劇", "喜剧,电影解说", false),
    ] {
        let row = json!({
            "vod_id": 1,
            "vod_name": "Fixture · 情色与家庭伦理",
            "vod_remarks": "电影解说",
            "vod_content": "黑丝诱惑只出现在剧情简介中",
            "vod_play_url": "https://media.test/feature.m3u8",
            "type_name": category,
            "vod_class": class,
        });
        let search_result = cms::video(site, &row, false).unwrap();
        assert_eq!(restricted.permits_item(site, &row), !adult, "{row}");
        assert_eq!(
            restricted.permits_item(site, &search_result),
            !adult,
            "{search_result}"
        );
        assert!(allowed.permits_item(site, &search_result));
    }
}

#[test]
fn handles_empty_results_and_generates_only_one_search_variant() {
    let s = Source::default();
    assert!(cms::video(&s, &json!({"vod_id":2,"vod_name":"no stream"}), false).is_none());
    assert_eq!(
        cms::variants(" 中国奇谭第二季 "),
        ["中国奇谭第二季", "中国奇谭2"]
    );
    assert_eq!(
        cms::variants("极速车魂第3季"),
        ["极速车魂第3季", "极速车魂第三季"]
    );
    assert_eq!(cms::variants("天空：第二季"), ["天空：第二季", "天空：2"]);
    assert_eq!(cms::variants("春風"), ["春風", "春风"]);
}

#[test]
fn request_overrides_a_subscription_action_but_keeps_source_parameters() {
    let source = Source {
        address: "https://source.test/api?ac=list&category=family%2Bfriends&ac=videolist".into(),
        ..Default::default()
    };
    let url = source.endpoint(&[("ac", "detail"), ("ids", "93")]).unwrap();
    assert_eq!(
        url.query_pairs().into_owned().collect::<Vec<_>>(),
        [
            ("category".into(), "family+friends".into()),
            ("ac".into(), "detail".into()),
            ("ids".into(), "93".into())
        ]
    );
}

#[test]
fn m3u_maps_channel_ids_and_resolves_relative_streams() {
    let raw = "\u{feff}#EXTM3U url-tvg=\"/tv.xml\"\r\n#EXTINF:-1 tvg-id=\"c1\" tvg-logo=\"/logo.png\" group-title=\"本地\",新闻\r\nstreams/1.m3u8\r\n#EXTINF:-1 tvg-name=\"体育\",\r\nhttps://cdn.test/2.m3u8\n";
    let list = live::playlist(
        "a",
        &Url::parse("https://host.test/tv/list.m3u").unwrap(),
        raw,
    );
    assert_eq!(list.channels.len(), 2);
    assert_eq!(list.channels[0].id, "a-0");
    assert_eq!(list.channels[0].url, "https://host.test/tv/streams/1.m3u8");
    assert_eq!(list.channels[0].group, "本地");
    assert_eq!(list.channels[1].name, "体育");
    assert_eq!(list.epg, "https://host.test/tv.xml");
}

#[test]
fn excludes_disabled_sources_and_honors_configured_cache_lifetime() {
    let conf = Sources::new(
        &json!({"cache_time":10,"api_site":{"one":{"name":"一","api":"https://s.test/a"},"off":{"api":"https://s.test/off","disabled":true}},"lives":{"d":{"url":"http://s.test/tv","name":"TV"}}}),
        "admin",
    );
    assert_eq!(conf.sites.len(), 1);
    assert_eq!(conf.sites[0].key, "one");
    assert_eq!(conf.lives[0].key, "d");
    assert_eq!(conf.ttl, Duration::from_secs(10));
}

#[tokio::test]
async fn signed_urls_play_and_preserve_query_string() {
    let s = Source::default();
    let film=cms::video(&s,&json!({"vod_id":"x1","vod_name":"A","vod_play_url":"正片$https://cdn.test/play.m3u8?sig=a%2Fb&quality=2"}),false).expect("playable signed manifest");
    assert_eq!(
        film["episodes"][0],
        "https://cdn.test/play.m3u8?sig=a%2Fb&quality=2"
    );
}

#[tokio::test]
async fn search_serves_first_source_while_another_is_waiting_and_caches_success() {
    use axum::body::to_bytes;
    use futures_util::StreamExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::{net::TcpListener, sync::Notify};
    use tower::ServiceExt;
    let hits = Arc::new(AtomicUsize::new(0));
    let ready = Arc::new(Notify::new());
    let hit = hits.clone();
    let ready_upstream = ready.clone();
    let server=Router::new().route("/fast",get(move ||{let count=hit.clone();async move{count.fetch_add(1,Ordering::Relaxed);Json(json!({"list":[{"vod_id":1,"vod_name":"one","vod_play_url":"HD$https://cdn.test/one.m3u8"}],"pagecount":1}))}}))
        .route("/slow",get(move ||{let ready=ready_upstream.clone();async move{ready.notified().await;StatusCode::SERVICE_UNAVAILABLE}}));
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(&db,&json!({"api_site":{"fast":{"api":format!("http://{address}/fast"),"name":"first"},"slow":{"api":format!("http://{address}/slow"),"name":"second"}}})).await.unwrap();
    let state = AppState {
        db,
        http: Client::new(),
        owner: "admin".into(),
        catalog: Catalog::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let router = routes()
        .layer(axum::Extension(crate::account::User {
            username: "admin".into(),
            admin: true,
            role: "owner",
        }))
        .with_state(state);
    let request = |path: &str| {
        axum::http::Request::builder()
            .uri(path)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let stale = router
        .clone()
        .oneshot(request(
            "/api/source-browser/list?source=fast&expectedConfigVersion=stale",
        ))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
    let response = router
        .clone()
        .oneshot(request("/api/search/ws?q=one"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let mut received = String::new();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !received.contains("source_result") {
            let bytes = stream.next().await.unwrap().unwrap();
            received.push_str(std::str::from_utf8(&bytes).unwrap());
        }
    })
    .await
    .expect("fast results arrive without slow source");
    assert!(!received.contains("complete\""));
    ready.notify_one();
    while let Some(bytes) = stream.next().await {
        received.push_str(std::str::from_utf8(&bytes.unwrap()).unwrap());
    }
    assert!(received.contains("source_error"));
    assert!(received.contains("\"totalResults\":1"));
    let response = router
        .oneshot(request("/api/search/one?resourceId=fast&q=one"))
        .await
        .unwrap();
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["results"][0]["title"], "one");
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    upstream.abort();
}

#[test]
fn applies_user_and_group_source_overrides_before_listing_or_playback() {
    let mut cfg = json!({"SiteConfig":{"ShowAdultContent":false},"SourceConfig":[{"key":"a","api":"https://a.test","name":"Family"},{"key":"b","api":"https://b.test","is_adult":true},{"key":"c","api":"https://c.test"}],"UserConfig":{"Tags":[{"name":"g","enabledApis":["b","c"],"showAdultContent":true}],"Users":[{"username":"u","tags":["g"],"enabledApis":["a","b"],"showAdultContent":false}]}});
    let keys = |value: &Value, user: &str| {
        Sources::new(value, user)
            .sites
            .into_iter()
            .map(|s| s.key)
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&cfg, "u"), ["a"]);
    cfg["UserConfig"]["Users"][0]
        .as_object_mut()
        .unwrap()
        .remove("showAdultContent");
    assert_eq!(keys(&cfg, "u"), ["a", "b"]);
    cfg["UserConfig"]["Users"][0]["enabledApis"] = json!([]);
    assert_eq!(keys(&cfg, "u"), ["b", "c"]);
    assert_eq!(keys(&cfg, "other"), ["a", "c"]);
}

#[test]
fn cms_subscription_age_labels_follow_the_viewers_source_permissions() {
    let config = json!({
        "api_site": {
            "ordinary": {"name":"影片资料馆", "api":"https://films.test/"},
            "labelled": {"name":"🔞片源", "api":"https://labelled.test/"},
            "edited": {"name":"片源 🔞", "api":"https://edited.test/", "is_adult":false}
        },
        "UserConfig": {"Users":[{"username":"permitted","showAdultContent":true}]}
    });
    let hidden = Sources::new(&config, "other");
    assert_eq!(hidden.sites.len(), 1);
    assert!(hidden.site("ordinary").is_ok());

    let allowed = Sources::new(&config, "permitted");
    for key in ["labelled", "edited"] {
        let site = allowed.site(key).unwrap();
        assert!(site.adult);
        assert!(allowed.include_adult_categories(site));
        assert!(!site.child_allowed());
    }
}

#[tokio::test]
async fn diagnostics_probe_bypasses_cache_and_only_owner_can_clear_it() {
    use crate::account::User;
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use std::sync::atomic::{AtomicU32, Ordering};
    use tower::ServiceExt;
    let hits = Arc::new(AtomicU32::new(0));
    let inc = hits.clone();
    let server=Router::new().route("/cms",get(move||{inc.fetch_add(1,Ordering::Relaxed);async{Json(json!({"code":1,"list":[{"vod_id":1,"vod_name":"草原","vod_play_url":"HD$https://media.test/a.m3u8"}]}))}}));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(
        &db,
        &json!({"api_site":{"a":{"api":format!("http://{addr}/cms")}}}),
    )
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
    let app = |name: &str, admin| {
        routes()
            .layer(Extension(User {
                username: name.into(),
                admin,
                role: if admin { "owner" } else { "user" },
            }))
            .with_state(state.clone())
    };
    let get = |uri: &str| Request::builder().uri(uri).body(Body::empty()).unwrap();
    let clear = || {
        Request::builder()
            .method("DELETE")
            .uri("/api/admin/cache?type=search")
            .body(Body::empty())
            .unwrap()
    };
    let owner = app("owner", true);
    let viewer = app("viewer", false);
    assert_eq!(
        viewer
            .clone()
            .oneshot(get("/api/source-test/sources"))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        viewer
            .clone()
            .oneshot(get("/api/search?q=%E8%8D%89%E5%8E%9F"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        viewer.oneshot(clear()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let probe = owner
        .clone()
        .oneshot(get("/api/source-test?source=a&q=%E8%8D%89%E5%8E%9F"))
        .await
        .unwrap();
    assert_eq!(probe.status(), StatusCode::OK);
    let result: Value =
        serde_json::from_slice(&to_bytes(probe.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(result["topMatches"], json!(["草原"]));
    assert_eq!(hits.load(Ordering::Relaxed), 2);
    let response = owner.oneshot(clear()).await.unwrap();
    let data: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(data["data"]["clearedCount"], 1);
    task.abort();
}

#[tokio::test]
async fn tracking_uses_exact_id_and_warm_cache_but_rechecks_current_viewer_permissions() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let handler = move || {
        count.fetch_add(1, Ordering::SeqCst);
        async {
            Json(json!({"list":[
                {"vod_id":"wrong", "vod_name":"Other", "vod_play_url":"1$https://media.test/1.mp4"},
                {"vod_id":"42", "vod_name":"Series", "vod_play_url":"1$https://media.test/1.mp4#2$https://media.test/2.mp4"}
            ]}))
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(socket, Router::new().route("/cms", get(handler)))
            .await
            .unwrap()
    });
    let state = AppState {
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        http: Client::new(),
        owner: "owner".into(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
        catalog: Default::default(),
    };
    let mut cfg = json!({"api_site":{"a":{"api":format!("http://{addr}/cms")}}, "UserConfig":{"Users":[{"username":"viewer", "tags":["family"]}], "Tags":[{"name":"family", "enabledApis":["a"]}]}});
    crate::storage::save_config(&state.db, &cfg).await.unwrap();
    for _ in 0..2 {
        let series = tracked_series(&state, "viewer", "a", "42").await.unwrap();
        assert_eq!(series.episodes, 2);
        assert_eq!(series.title, "Series");
        assert_eq!(series.latest_episode, Some(2));
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    cfg["UserConfig"]["Tags"][0]["enabledApis"] = json!(["other"]);
    crate::storage::save_config(&state.db, &cfg).await.unwrap();
    assert_eq!(
        tracked_series(&state, "viewer", "a", "42")
            .await
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        tracked_series(&state, "owner", "a", "unknown")
            .await
            .unwrap_err()
            .0,
        StatusCode::NOT_FOUND
    );
    server.abort();
}

#[test]
fn tracking_links_only_numbered_and_ordered_episode_lists() {
    let labels = json!(["第１集", "02", "EP03"]);
    assert_eq!(
        numbered_latest_episode(labels.as_array().unwrap(), 3),
        Some(3)
    );
    for labels in [
        json!(["01", "预告", "02"]),
        json!(["03", "02", "01"]),
        json!(["01", "01", "02"]),
        json!(["01", "03", "04"]),
        json!(["01", "02"]),
    ] {
        assert_eq!(numbered_latest_episode(labels.as_array().unwrap(), 3), None);
    }
}

#[test]
fn source_cache_identity_uses_unique_labels_across_reordered_catalogues() {
    let film = json!({"episodes":["a","b","c","d"],"episodes_titles":["Ｓ０２Ｅ０３","第 02 集","EP2","预告"]});
    assert_eq!(episode_identity(&film, 0).as_deref(), Some("label:s2e3"));
    assert_eq!(episode_identity(&film, 1), None);
    assert_eq!(episode_identity(&film, 2), None);
    assert_eq!(episode_identity(&film, 3).as_deref(), Some("label:预告"));
    assert_eq!(episode_identity(&film, 4), None);
    assert_eq!(
        episode_identity(&json!({"episodes":["a"]}), 0).as_deref(),
        Some("single")
    );
}
