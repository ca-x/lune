use super::*;
use axum::{Router, routing::get};

#[tokio::test]
async fn subscription_requests_always_carry_a_user_agent() {
    let default_agent = DEFAULT_USER_AGENT;
    let custom_agent = "configured-client";
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", socket.local_addr().unwrap())).unwrap();
    let upstream = Router::new().route(
        "/feed",
        get(move |headers: HeaderMap| {
            let default_agent = default_agent.to_owned();
            async move {
                let agent = headers
                    .get(header::USER_AGENT)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                assert!(agent == default_agent || agent == custom_agent);
                agent.to_owned()
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, upstream).await.unwrap() });
    let relay = Relay::default();
    let target = base.join("feed").unwrap();
    let (_, response) = relay
        .document(Some(&target), "", target.clone())
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), DEFAULT_USER_AGENT);
    let (_, response) = relay
        .document(Some(&target), custom_agent, target.clone())
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), custom_agent);
    server.abort();
}

#[tokio::test]
async fn configured_source_honors_process_proxy_and_local_sources_stay_direct() {
    const CHILD_ORIGIN: &str = "LUNE_TEST_RELAY_CHILD_ORIGIN";
    // Run the client in a child so concurrent tests never share changed proxy variables.
    if let Ok(local) = std::env::var(CHILD_ORIGIN) {
        let relay = Relay::default();
        for (address, expected) in [
            ("http://cms.example.invalid/feed", "proxied"),
            (local.as_str(), "direct"),
        ] {
            let target = Url::parse(address).unwrap();
            let (_, response) = relay
                .document(Some(&target), "", target.clone())
                .await
                .unwrap();
            assert_eq!(response.text().await.unwrap(), expected);
        }
        return;
    }
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    // A forward proxy gets an absolute URI; a direct request carries only its path.
    let handler = get(|uri: axum::http::Uri| async move {
        match uri.host() {
            Some("cms.example.invalid") => "proxied",
            None => "direct",
            _ => "unexpected destination sent to proxy",
        }
    });
    let server = tokio::spawn(async move {
        axum::serve(socket, Router::new().fallback(handler))
            .await
            .unwrap()
    });
    let name = std::thread::current().name().unwrap().to_owned();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD_ORIGIN, format!("{origin}/local"))
            .env("HTTP_PROXY", &origin)
            .env("NO_PROXY", "")
            .env_remove("no_proxy")
            .env_remove("REQUEST_METHOD")
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    server.abort();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
#[tokio::test]
async fn catalog_negotiates_and_decodes_gzip_but_media_preserves_range_bytes() {
    use std::io::Write;

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", socket.local_addr().unwrap())).unwrap();
    let upstream = Router::new()
        .route(
            "/cms",
            get(|headers: HeaderMap| async move {
                let accepts = headers[header::ACCEPT_ENCODING].to_str().unwrap();
                assert!(accepts.contains("gzip") && accepts.contains("br"));
                let mut gzip =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                gzip.write_all(br#"{"list":[]}"#).unwrap();
                ([(header::CONTENT_ENCODING, "gzip")], gzip.finish().unwrap())
            }),
        )
        .route(
            "/media",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::ACCEPT_ENCODING], "identity");
                assert_eq!(headers[header::RANGE], "bytes=2-4");
                assert_eq!(headers[header::IF_RANGE], "\"v1\"");
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, "bytes 2-4/10")],
                    b"234",
                )
            }),
        );
    let task = tokio::spawn(async move { axum::serve(socket, upstream).await.unwrap() });
    let relay = Relay::default();
    let (_, doc) = relay
        .document(Some(&base), "", base.join("cms").unwrap())
        .await
        .unwrap();
    assert_eq!(doc.bytes().await.unwrap().as_ref(), br#"{"list":[]}"#);
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, "bytes=2-4".parse().unwrap());
    headers.insert(header::IF_RANGE, "\"v1\"".parse().unwrap());
    let (_, media) = relay
        .response(Some(&base), "", base.join("media").unwrap(), Some(&headers))
        .await
        .unwrap();
    assert_eq!(media.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(media.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
    assert_eq!(media.bytes().await.unwrap().as_ref(), b"234");
    task.abort();
}

#[tokio::test]
async fn native_playlist_probes_get_complete_local_lengths_and_extensionless_audio_keeps_ranges() {
    use axum::{
        body::to_bytes,
        extract::Extension,
        http::{Method, Request},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let audio_calls = Arc::new(AtomicUsize::new(0));
    let hits = audio_calls.clone();
    let origin = Router::new()
        .route("/master.M3U8", get(|headers:HeaderMap| async move {
            assert!(!headers.contains_key(header::RANGE) && !headers.contains_key(header::IF_RANGE));
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"main\",URI=\"audio\"\n#EXT-X-STREAM-INF:BANDWIDTH=128000,AUDIO=\"audio\"\nvideo.m3u8\n"
        }))
        .route("/audio", get(move |headers:HeaderMap| { let hits=hits.clone(); async move {
            hits.fetch_add(1,Ordering::SeqCst);
            if headers.contains_key(header::RANGE) {
                assert_eq!(headers[header::RANGE], "bytes=0-");
                return (StatusCode::PARTIAL_CONTENT, [(header::CONTENT_TYPE,"audio/mpegurl; charset=utf-8")], "#EXTM3U");
            }
            assert!(!headers.contains_key(header::IF_RANGE));
            (StatusCode::OK, [(header::CONTENT_TYPE,"audio/mpegurl")], "#EXTM3U\n#EXTINF:2.0,\nchunk\n#EXT-X-ENDLIST\n")
        }}))
        .route("/chunk", get(|headers:HeaderMap| async move {
            assert_eq!(headers[header::RANGE],"bytes=1-3");
            assert_eq!(headers[header::IF_RANGE], "\"v1\"");
            (StatusCode::PARTIAL_CONTENT,[(header::CONTENT_TYPE,"audio/aac"),(header::CONTENT_RANGE,"bytes 1-3/6")],b"123")
        }));
    let server = tokio::spawn(async move { axum::serve(socket, origin).await.unwrap() });
    let config = json!({"api_site":{"source":{"api":format!("{base}/cms")}}});
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::save_config(&db, &config).await.unwrap();
    let state = AppState {
        db,
        http: Client::new(),
        owner: "owner".into(),
        rooms: Default::default(),
        licenses: Default::default(),
        catalog: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let sources = Sources::new(&config, "viewer");
    let master = state.catalog.relay.mint(
        &sources,
        sources.site("source").unwrap(),
        Feed::Vod,
        &format!("{base}/master.M3U8"),
    );
    let app = super::super::routes()
        .with_state(state)
        .layer(Extension(crate::account::User {
            username: "viewer".into(),
            admin: false,
            role: "user",
        }));
    let send = |method: Method, path: &str, range: &str| {
        app.clone().oneshot(
            Request::builder()
                .uri(path)
                .method(method)
                .header(header::RANGE, range)
                .header(header::IF_RANGE, "\"v1\"")
                .body(Body::empty())
                .unwrap(),
        )
    };
    let response = send(Method::GET, &master, "bytes=0-").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::CONTENT_RANGE));
    let len = response.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let body = to_bytes(response.into_body(), MAX_RENDERED_MANIFEST)
        .await
        .unwrap();
    assert_eq!(body.len(), len);
    let response = send(Method::HEAD, &master, "bytes=0-").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], len.to_string());
    assert!(to_bytes(response.into_body(), 1).await.unwrap().is_empty());
    let manifest = std::str::from_utf8(&body).unwrap();
    let audio = URI.captures(manifest).unwrap().get(2).unwrap().as_str();
    let response = send(Method::GET, audio, "bytes=0-").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(audio_calls.load(Ordering::SeqCst), 2);
    let audio = to_bytes(response.into_body(), MAX_RENDERED_MANIFEST)
        .await
        .unwrap();
    let segment = std::str::from_utf8(&audio)
        .unwrap()
        .lines()
        .find(|line| line.starts_with('/'))
        .unwrap();
    let response = send(Method::GET, segment, "bytes=1-3").await.unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 1-3/6");
    assert_eq!(
        to_bytes(response.into_body(), 64).await.unwrap().as_ref(),
        b"123"
    );
    server.abort();
}
