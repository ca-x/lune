use super::*;

async fn toggle(app: &Router, cookie: &str, id: &str, enabled: bool) -> StatusCode {
    let request = Request::put("/api/plugins")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .body(Body::from(json!({"id":id,"enabled":enabled}).to_string()))
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn emby_plugin_is_per_server_and_per_account_and_gates_previously_used_streams() {
    let (state, _, calls) = fixture().await;
    let mut config = state.config().await.unwrap();
    let sources = config["emby"]["sources"].as_array_mut().unwrap();
    let first = sources[0].clone();
    for (id, name, disabled) in [
        ("home", "Unreachable duplicate", false),
        ("other", "Second library", false),
        ("off", "Disabled library", true),
    ] {
        let mut source = first.clone();
        source["id"] = json!(id);
        source["name"] = json!(name);
        source["disabled"] = json!(disabled);
        sources.push(source);
    }
    storage::save_config(&state.db, &config).await.unwrap();
    let viewer = sign_in(&state, "viewer").await;
    let peer = sign_in(&state, "peer").await;
    let app = crate::app(state.clone());
    let headers = [("cookie", viewer.as_str())];
    let peer_headers = [("cookie", peer.as_str())];

    let plugins = read_json(&app, "/api/plugins", &headers).await;
    let entries: Vec<_> = plugins["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["id"].as_str().unwrap().starts_with("emby:"))
        .collect();
    assert_eq!(
        json!(entries),
        json!([
            {"id":"emby:home","kind":"playback","name":"Home","enabled":true},
            {"id":"emby:other","kind":"playback","name":"Second library","enabled":true}
        ])
    );
    let listing = read_json(&app, "/api/emby/sources", &headers).await;
    assert_eq!(
        listing,
        json!([{"id":"home","name":"Home"},{"id":"other","name":"Second library"}])
    );
    let stream = format!("{ITEM}/stream");
    let range = [
        ("cookie", viewer.as_str()),
        ("range", "bytes=2-4"),
        ("if-range", "\"etag\""),
    ];
    let warm = request(&app, Method::GET, &stream, &range).await;
    assert_eq!(warm.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(warm.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(body(warm).await, b"cde");

    assert_eq!(
        toggle(&app, &viewer, "emby:home", false).await,
        StatusCode::OK
    );
    assert_eq!(
        read_json(&app, "/api/emby/sources", &headers).await,
        json!([{"id":"other","name":"Second library"}])
    );
    let before = calls.load(Ordering::Relaxed);
    for (method, path) in [
        (Method::GET, "/api/emby/home/views"),
        (Method::GET, "/api/emby/home/items"),
        (Method::GET, "/api/emby/home/search?q=Moon"),
        (Method::GET, ITEM),
        (Method::GET, "/api/emby/home/items/movie/audio"),
        (Method::GET, &stream),
        (Method::HEAD, &stream),
        (Method::GET, "/api/emby/home/items/movie/stream?audio=3"),
    ] {
        let response = request(&app, method, path, &range).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        let message = String::from_utf8(body(response).await).unwrap();
        assert!(
            !message.contains("Home")
                && !message.contains(MEDIA_KEY)
                && !message.contains("Earthrise")
        );
    }
    assert_eq!(calls.load(Ordering::Relaxed), before);
    assert_eq!(
        read_json(&app, "/api/emby/sources", &peer_headers).await,
        listing
    );
    assert_eq!(
        read_json(&app, ITEM, &peer_headers).await["name"],
        "Earthrise"
    );
    assert_eq!(
        read_json(&app, "/api/emby/other/items/movie", &headers).await["name"],
        "Earthrise"
    );

    assert_eq!(
        toggle(&app, &viewer, "emby:home", true).await,
        StatusCode::OK
    );
    assert_eq!(
        read_json(&app, "/api/emby/sources", &headers).await,
        listing
    );
    assert_eq!(
        body(request(&app, Method::GET, &stream, &range).await).await,
        b"cde"
    );
    config["emby"]["sources"][0]["is_adult"] = json!(true);
    config["UserConfig"] = json!({
        "Tags":[{"name":"library","enabledEmbySources":["home"],"showAdultContent":true}],
        "Users":[{"username":"viewer","tags":["library"],"showAdultContent":false},
                 {"username":"peer","tags":["library"]}]
    });
    storage::save_config(&state.db, &config).await.unwrap();
    assert_eq!(
        read_json(&app, "/api/emby/sources", &headers).await,
        json!([])
    );
    assert_eq!(
        read_json(&app, "/api/emby/sources", &peer_headers).await,
        json!([{"id":"home","name":"Home"}])
    );
    let before = calls.load(Ordering::Relaxed);
    assert_eq!(
        request(&app, Method::GET, &stream, &range).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(calls.load(Ordering::Relaxed), before);
    config["UserConfig"]["Users"][0]["enabledEmbySources"] = json!(["other"]);
    storage::save_config(&state.db, &config).await.unwrap();
    assert_eq!(
        read_json(&app, "/api/emby/sources", &headers).await,
        json!([{"id":"other","name":"Second library"}])
    );
    // The site's removal takes effect for all sessions even after this stream was served.
    config["emby"]["sources"] = json!([]);
    storage::save_config(&state.db, &config).await.unwrap();
    assert_eq!(
        read_json(&app, "/api/emby/sources", &peer_headers).await,
        json!([])
    );
    assert_eq!(
        toggle(&app, &viewer, "emby:home", true).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, Method::GET, &stream, &range).await.status(),
        StatusCode::FORBIDDEN
    );
}
