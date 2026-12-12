use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Semaphore;
use tower::ServiceExt;

use crate::{
    account::licensing::Licenses,
    storage::entities::{session, viewer},
};

const MARKET: &str = "/api/plugins/market";
const FIXTURE: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:12\n#EXTINF:12,\nbefore.ts\n#EXT-X-CUE-OUT:4\n#EXTINF:4,\nad.ts\n#EXT-X-CUE-IN\n#EXTINF:12,\nafter.ts\n#EXT-X-ENDLIST\n";
const CLEAN: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:12\n#EXTINF:12,\nbefore.ts\n#EXT-X-ENDLIST\n";

#[tokio::test]
#[ignore = "downloads a signed release catalog through LUNE_TEST_GITHUB_MIRROR"]
async fn signed_catalog_through_mirror() {
    let mirror = std::env::var("LUNE_TEST_GITHUB_MIRROR").unwrap();
    let base = format!("https://github.com/{REPOSITORY}/releases/latest/download");
    let load = |name: &str, limit| {
        let url = mirror_asset(&mirror, &format!("{base}/{name}"));
        async move { fetch_with(&HTTP, &url, limit, None).await.unwrap() }
    };
    let (catalog, signature, certificate, certificate_signature) = tokio::join!(
        load(CATALOG, MANIFEST_LIMIT),
        load(SIGNATURE, 64),
        load(CERTIFICATE, 4096),
        load(CERT_SIGNATURE, 64)
    );
    let proof = Proof {
        catalog,
        signature,
        certificate,
        certificate_signature,
    };
    assert_eq!(proof.verify().unwrap().repository, REPOSITORY);
}
#[test]
fn mirror_accepts_base_and_prefixed_github_addresses() {
    let target = "https://github.com/example/project/releases/download/v1/plugin.so";
    for mirror in [
        "https://mirror.example",
        "https://mirror.example/https://github.com/",
    ] {
        assert_eq!(
            mirror_asset(mirror, target),
            format!("https://mirror.example/{target}")
        );
    }
}
#[tokio::test]
async fn market_proxy_probe_never_falls_back_to_direct() {
    for scheme in ["socks5", "socks5h", "https", "http"] {
        let address = format!("{scheme}://127.0.0.1:1");
        assert_eq!(normalize_address(&address, false).unwrap(), address);
        proxy_client(&address).unwrap();
        assert!(probe(address, false).await.is_none());
    }
    assert!(normalize_address("socks5://localhost:1080", true).is_err());
    assert!(normalize_address("socks5://localhost:1080/path", false).is_err());
}

#[tokio::test]
async fn market_download_uses_configured_forward_proxy() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let proxy = Router::new().fallback(|uri: axum::http::Uri| async move {
        assert_eq!(uri.host(), Some("market-fixture.invalid"));
        "sample asset"
    });
    let task = tokio::spawn(async move { axum::serve(listener, proxy).await.unwrap() });
    let mut network = Network {
        download: vec![format!("http://{address}/")],
        github_release: Vec::new(),
    };
    network.normalize().unwrap();
    let bytes = fetch(&network, "http://market-fixture.invalid/sample", 128)
        .await
        .unwrap();
    assert_eq!(bytes, b"sample asset");
    task.abort();
}

#[tokio::test]
async fn catalog_retries_failures_and_retains_verified_listings() {
    let cache = CatalogCache::<Vec<&str>>::default();
    let offline = |_| async { Err(Error::upstream("GitHub unavailable")) };
    let online = |_| async { Ok((vec![HLS], false)) };

    assert_eq!(cache.get(false, offline).await, (vec![], true));
    assert_eq!(cache.get(false, online).await, (vec![], true));

    cache.0.lock().await.checked_at = Some(Instant::now() - RETRY_AFTER);
    assert_eq!(cache.get(false, online).await, (vec![HLS], false));
    cache.0.lock().await.checked_at = Some(Instant::now() - MANUAL_REFRESH_AFTER);
    assert_eq!(cache.get(false, offline).await, (vec![HLS], false));
    assert_eq!(cache.get(true, offline).await, (vec![HLS], true));

    cache.0.lock().await.checked_at = Some(Instant::now() - RETRY_AFTER);
    let updated = |_| async { Ok((vec![HLS, PARENTAL], false)) };
    assert_eq!(
        cache.get(false, updated).await,
        (vec![HLS, PARENTAL], false)
    );
}

#[tokio::test]
async fn concurrent_manual_catalog_requests_share_one_refresh() {
    let cache = CatalogCache::<Vec<&str>>::default();
    let requests = AtomicUsize::new(0);
    let load = |_| async {
        requests.fetch_add(1, Ordering::Relaxed);
        tokio::task::yield_now().await;
        Ok((vec![HLS], false))
    };
    let (first, second) = tokio::join!(cache.get(true, load), cache.get(true, load));
    assert_eq!(first, second);
    assert_eq!(requests.load(Ordering::Relaxed), 1);
}

struct CacheFixture {
    ads_requested: AtomicUsize,
    block_tail: AtomicBool,
    tail_ready: Semaphore,
}

fn signed_bundle(directory: &Path, id: &str) -> (Proof, Vec<u8>) {
    let read = |name: &str| std::fs::read(directory.join(name)).unwrap();
    let proof = Proof {
        catalog: read(CATALOG),
        signature: read(SIGNATURE),
        certificate: read(CERTIFICATE),
        certificate_signature: read(CERT_SIGNATURE),
    };
    let catalog = proof.verify().unwrap();
    let plugin = catalog
        .plugins
        .iter()
        .find(|plugin| plugin.id == id)
        .unwrap();
    let binary = &plugin.binaries[&platform()];
    assert_eq!(catalog.repository, REPOSITORY);
    assert!(matches!(plugin.license, Requirement::Professional));
    (proof, read(&binary.name))
}

fn try_install_bundle(state: &AppState, directory: &Path, id: &str) -> Result<Listing, Error> {
    let (proof, bytes) = signed_bundle(directory, id);
    state
        .plugins
        .market()
        .install(id, Capability::supported(id).unwrap(), proof, &bytes)
}

fn install_from_bundle(state: &AppState, directory: &Path, id: &str) {
    try_install_bundle(state, directory, id).unwrap();
}

#[tokio::test]
#[ignore = "requires LUNE_TEST_PLUGIN_PREVIOUS_DIR and LUNE_TEST_PLUGIN_RELEASE_DIR signed bundles"]
async fn signed_page_upgrade_survives_restart_and_rejects_downgrade() {
    let previous = std::env::var("LUNE_TEST_PLUGIN_PREVIOUS_DIR").unwrap();
    let current = std::env::var("LUNE_TEST_PLUGIN_RELEASE_DIR").unwrap();
    let dir = tempfile::tempdir().unwrap();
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
            .with_test_market(dir.path().to_owned()),
    };
    let cookie = fixture_session(&state, "root", 1, true).await;
    let app = crate::app(state.clone());
    let catalog: Catalog =
        serde_json::from_slice(&std::fs::read(Path::new(&current).join(CATALOG)).unwrap()).unwrap();
    let mut listings: Vec<_> = catalog
        .plugins
        .iter()
        .map(|plugin| catalog.listing(plugin))
        .collect();
    let mut updated = Vec::new();
    for id in [HLS, PARENTAL, CONTENT] {
        let old = try_install_bundle(&state, Path::new(&previous), id).unwrap();
        mark_updates(&mut listings, &state.plugins.market().list());
        let available = listings.iter().find(|item| item.id == id).unwrap();
        if available.version == old.version {
            assert!(!available.update_available);
            continue;
        }
        assert!(available.update_available);
        updated.push(id);
        request(
            &app,
            Method::PUT,
            "/api/plugins",
            &cookie,
            json!({"id":id,"enabled":true}),
            StatusCode::OK,
        )
        .await;
        let endpoint = format!("/api/plugins/{id}/host/v1");
        let write = json!({"expectedUser":"root","command":{"method":"settings.write","revision":0,"values":{"from":old.version}}});
        request(
            &app,
            Method::POST,
            &endpoint,
            &cookie,
            write,
            StatusCode::OK,
        )
        .await;
        let settings = "/api/plugins/market/updates?expectedUser=root";
        let selection = json!({"hours":6,"selected":{(id):REPOSITORY}});
        request(
            &app,
            Method::PUT,
            settings,
            &cookie,
            selection.clone(),
            StatusCode::OK,
        )
        .await;
        updates::check_current(&state, &old).await.unwrap();
        request(
            &app,
            Method::PUT,
            settings,
            &cookie,
            json!({"hours":0,"selected":{}}),
            StatusCode::OK,
        )
        .await;
        assert!(updates::check_current(&state, &old).await.is_err());
        request(
            &app,
            Method::PUT,
            settings,
            &cookie,
            selection,
            StatusCode::OK,
        )
        .await;
        let (proof, bytes) = signed_bundle(Path::new(&current), id);
        let Json(new) = apply_install(
            &state,
            id.into(),
            Capability::supported(id).unwrap(),
            available.license,
            proof,
            bytes,
            Origin::Automatic(&old),
        )
        .await
        .unwrap();
        assert!(updates::check_current(&state, &old).await.is_err());
        assert_ne!(old.version, new.version);
        assert!(new.page.as_deref().is_some_and(|html| !html.is_empty()));
        assert!(try_install_bundle(&state, Path::new(&previous), id).is_err());
        let restored = Runtime::load_dir(dir.path().to_owned());
        assert_eq!(restored.page(id, true), new.page);
        assert!(restored.page(id, false).is_none());
        let (catalog_body, _) = request(
            &app,
            Method::GET,
            "/api/plugins",
            &cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        let entries: Value = serde_json::from_str(&catalog_body).unwrap();
        let entry = entries["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)
            .unwrap();
        assert_eq!(entry["page"].as_str(), new.page.as_deref());
        let (body, _) = request(
            &app,
            Method::POST,
            &endpoint,
            &cookie,
            json!({"expectedUser":"root","command":{"method":"settings.read"}}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"revision":1,"values":{"from":old.version}})
        );
    }
    assert!(!updated.is_empty());
    mark_updates(&mut listings, &state.plugins.market().list());
    assert!(!listings.iter().any(|item| item.update_available));
    println!("Updated plugins: {updated:?}");
}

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
    let body = to_bytes(response.into_body(), 12 * 1024 * 1024)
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

#[tokio::test]
async fn plugin_host_isolates_viewers_and_serializes_competing_writes() {
    let state = AppState {
        owner: "root".into(),
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Licenses::test_ultimate(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    let owner = fixture_session(&state, "root", 1, true).await;
    let member = fixture_session(&state, "member", 2, false).await;
    let app = crate::app(state.clone());
    let path = "/api/plugins/smart-source/host/v1";
    for id in ["douban-catalog", "ai-recommend"] {
        let endpoint = format!("/api/plugins/{id}/admin-page");
        request(
            &app,
            Method::GET,
            &endpoint,
            &member,
            Value::Null,
            StatusCode::FORBIDDEN,
        )
        .await;
        let (body, _) = request(
            &app,
            Method::GET,
            &endpoint,
            &owner,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        assert!(body.contains("discovery.edit"));
    }
    let write = json!({"expectedUser":"root", "command":{"method":"settings.write", "revision":0, "values":{"key":"value"}}});
    let read = |user: &str| json!({"expectedUser":user,"command":{"method":"settings.read"}});
    let submit = || {
        app.clone().oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::COOKIE, &owner)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(write.to_string()))
                .unwrap(),
        )
    };
    let (first, second) = tokio::join!(submit(), submit());
    let mut statuses = [first.unwrap().status(), second.unwrap().status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let (body, _) = request(
        &app,
        Method::POST,
        path,
        &owner,
        read("root"),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"revision":1,"values":{"key":"value"}})
    );
    for (cookie, user, endpoint) in [
        (&member, "member", path),
        (&owner, "root", "/api/plugins/douban-data/host/v1"),
    ] {
        let (body, _) = request(
            &app,
            Method::POST,
            endpoint,
            cookie,
            read(user),
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"revision":0,"values":{}})
        );
    }
    request(
        &app,
        Method::POST,
        path,
        &member,
        write,
        StatusCode::CONFLICT,
    )
    .await;
    request(
        &app,
        Method::POST,
        "/api/plugins/absent/host/v1",
        &owner,
        read("root"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &app,
        Method::PUT,
        "/api/plugins?expectedUser=root",
        &owner,
        json!({"id":"smart-source","enabled":false}),
        StatusCode::OK,
    )
    .await;
    request(
        &app,
        Method::POST,
        path,
        &owner,
        read("root"),
        StatusCode::FORBIDDEN,
    )
    .await;
    state.plugins.shutdown().await.unwrap();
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

async fn wait_for_cache(app: &Router, cookie: &str, id: &str, ready: bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (body, _) = request(
                app,
                Method::GET,
                "/api/video-cache?expectedUser=root",
                cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await;
            let response: Value = serde_json::from_str(&body).unwrap();
            let job = response["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == id)
                .expect("cache job listed");
            assert!(job["error"].is_null(), "{job}");
            if if ready {
                job["status"] == "ready"
            } else {
                job["status"] == "running" && job["parts"].as_u64().unwrap_or(0) > 0
            } {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("cache reached the expected state");
}

async fn check_ad_filtered_cache(
    state: &AppState,
    app: &Router,
    cookie: &str,
    playlist: &str,
    fixture: &CacheFixture,
) {
    let professional = crate::app(AppState {
        licenses: Licenses::test_professional(),
        ..state.clone()
    });
    let toggle = |id, enabled| async move {
        request(
            app,
            Method::PUT,
            "/api/plugins",
            cookie,
            json!({"id": id, "enabled": enabled}),
            StatusCode::OK,
        )
        .await;
    };
    async fn add(app: &Router, cookie: &str, episode: usize) -> String {
        let (body, _) = request(
            app,
            Method::POST,
            "/api/video-cache?expectedUser=root&playback=true",
            cookie,
            json!({"source":"fixture","videoId":"1","episode":episode}),
            StatusCode::OK,
        )
        .await;
        serde_json::from_str::<Value>(&body).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    let cached_url = |id: &str| format!("/api/video-cache/{id}/index.m3u8?expectedUser=root");
    toggle(crate::player_tools::ARCHIVE_PLUGIN, true).await;
    toggle(HLS, false).await;
    let raw = add(&professional, cookie, 1).await;
    wait_for_cache(app, cookie, &raw, true).await;
    let (body, headers) = request(
        app,
        Method::GET,
        playlist,
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(headers["x-lune-cache"], raw);
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
    assert_eq!(body.matches("#EXTINF:").count(), 3);
    let raw_ads = fixture.ads_requested.load(Ordering::Relaxed);
    assert!(raw_ads > 0);

    toggle(HLS, true).await;
    request(
        app,
        Method::GET,
        &cached_url(&raw),
        cookie,
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    let (body, headers) = request(
        app,
        Method::GET,
        playlist,
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert!(!headers.contains_key("x-lune-cache"));
    assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
    assert_eq!(body.matches("#EXTINF:").count(), 2);

    fixture.block_tail.store(true, Ordering::Relaxed);
    let filtered = add(&professional, cookie, 1).await;
    assert_ne!(filtered, raw);
    wait_for_cache(app, cookie, &filtered, false).await;
    for viewer in [&professional, app] {
        let (body, headers) = request(
            viewer,
            Method::GET,
            playlist,
            cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        assert_eq!(headers["x-lune-cache"], filtered);
        assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
        assert_eq!(headers["server-timing"], "lune-ad-skipped");
        let segments: Vec<_> = body.lines().filter(|line| line.starts_with('/')).collect();
        assert_eq!(segments.len(), 2, "{body}");
        assert!(segments.iter().all(|line| line.contains("/live/")));
        let (first, _) = request(
            viewer,
            Method::GET,
            segments[0],
            cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        assert_eq!(first, "before");
    }
    let (body, _) = request(
        &professional,
        Method::GET,
        "/api/video-cache?expectedUser=root",
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let response: Value = serde_json::from_str(&body).unwrap();
    let partial = response["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == filtered)
        .unwrap();
    assert_eq!(partial["playableRanges"], json!([[0.0, 12.0]]));
    assert_eq!(partial["durationSeconds"], 24.0);
    assert_eq!(partial["canStream"], true);
    let explicit = format!("/api/video-cache/{filtered}/play.m3u8?expectedUser=root");
    let (body, _) = request(
        &professional,
        Method::GET,
        &explicit,
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let first = body.lines().find(|line| line.starts_with('/')).unwrap();
    assert!(first.contains(&format!("/{filtered}/live/")));
    assert_eq!(
        request(
            &professional,
            Method::GET,
            first,
            cookie,
            Value::Null,
            StatusCode::OK
        )
        .await
        .0,
        "before"
    );
    fixture.block_tail.store(false, Ordering::Relaxed);
    fixture.tail_ready.close();
    wait_for_cache(app, cookie, &filtered, true).await;
    for url in [playlist.to_owned(), cached_url(&filtered), explicit] {
        let (body, headers) =
            request(app, Method::GET, &url, cookie, Value::Null, StatusCode::OK).await;
        assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
        let mut segments = Vec::new();
        for segment in body.lines().filter(|line| line.starts_with('/')) {
            assert!(segment.contains("/asset/"));
            segments.push(
                request(
                    app,
                    Method::GET,
                    segment,
                    cookie,
                    Value::Null,
                    StatusCode::OK,
                )
                .await
                .0,
            );
        }
        assert_eq!(segments, ["before", "after"]);
    }
    assert_eq!(fixture.ads_requested.load(Ordering::Relaxed), raw_ads);

    let clean = add(app, cookie, 2).await;
    wait_for_cache(app, cookie, &clean, true).await;
    let (_, headers) = request(
        app,
        Method::GET,
        &cached_url(&clean),
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));

    toggle(HLS, false).await;
    let (body, headers) = request(
        app,
        Method::GET,
        &cached_url(&raw),
        cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
    assert_eq!(body.matches("#EXTINF:").count(), 3);
    toggle(crate::player_tools::ARCHIVE_PLUGIN, false).await;
    toggle(HLS, true).await;
    eprintln!(
        "PASS Professional and Ultimate progressive cache; completed cache skipped the ad without downloading it"
    );
}

#[tokio::test]
#[ignore = "uses the real signed Linux release from GitHub or LUNE_TEST_PLUGIN_RELEASE_DIR"]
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
        plugins: crate::plugins::Runtime::start_with_cache(
            crate::player_tools::Cache::with_data_dir(dir.path()),
        )
        .await
        .unwrap()
        .with_test_market(plugin_dir.clone()),
    };
    let cookie = fixture_session(&state, "root", 1, true).await;
    let admin = fixture_session(&state, "admin", 2, true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let media = format!("HD${base}/index.m3u8#Clean${base}/clean.m3u8");
    let cache_fixture = Arc::new(CacheFixture {
        ads_requested: AtomicUsize::new(0),
        block_tail: AtomicBool::new(false),
        tail_ready: Semaphore::new(0),
    });
    let ad = cache_fixture.clone();
    let tail = cache_fixture.clone();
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
        .route(
            "/clean.m3u8",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
                    CLEAN,
                )
            }),
        )
        .route("/before.ts", get(|| async { "before" }))
        .route(
            "/ad.ts",
            get(move || async move {
                ad.ads_requested.fetch_add(1, Ordering::Relaxed);
                "ad"
            }),
        )
        .route(
            "/after.ts",
            get(move || async move {
                if tail.block_tail.load(Ordering::Relaxed) {
                    let _ = tail.tail_ready.acquire().await;
                }
                "after"
            }),
        );
    let upstream = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    crate::storage::save_config(
        &state.db,
        &json!({"api_site":{"fixture":{"api":format!("{base}/cms")}}}),
    )
    .await
    .unwrap();
    let app = crate::app(state.clone());

    let net = "/api/plugins/market/network";
    let routes =
        json!({"download":["http://localhost:3128"],"githubRelease":["https://mirror.example/"]});
    request(
        &app,
        Method::PUT,
        net,
        &admin,
        routes.clone(),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &app,
        Method::GET,
        net,
        &admin,
        Value::Null,
        StatusCode::FORBIDDEN,
    )
    .await;
    request(&app, Method::PUT, net, &cookie, routes, StatusCode::OK).await;
    let (saved, _) = request(&app, Method::GET, net, &cookie, Value::Null, StatusCode::OK).await;
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["githubRelease"][0],
        "https://mirror.example"
    );
    request(
        &app,
        Method::PUT,
        net,
        &cookie,
        json!({"download":[],"githubRelease":[]}),
        StatusCode::OK,
    )
    .await;
    let bundle = std::env::var_os("LUNE_TEST_PLUGIN_RELEASE_DIR").map(std::path::PathBuf::from);
    let market = if bundle.is_none() {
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
        market
    } else {
        Value::Null
    };
    let install = |id: &str| {
        let plugin = market["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id && item["repository"] == REPOSITORY)
            .unwrap();
        assert_eq!(plugin["supported"], true);
        assert_eq!(plugin["license"], "professional");
        json!({"id": id, "repository": REPOSITORY, "release": plugin["release"]})
    };
    if bundle.is_none() {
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
    }
    for id in [HLS, PARENTAL] {
        if let Some(directory) = &bundle {
            install_from_bundle(&state, directory, id);
        } else {
            request(
                &app,
                Method::POST,
                MARKET,
                &cookie,
                install(id),
                StatusCode::OK,
            )
            .await;
        }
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
    if let Some(directory) = &bundle {
        let catalog: Catalog =
            serde_json::from_slice(&std::fs::read(directory.join(CATALOG)).unwrap()).unwrap();
        let filename = &catalog
            .plugins
            .iter()
            .find(|p| p.id == CONTENT)
            .unwrap()
            .binaries[&platform()]
            .name;
        let mut body = Vec::new();
        for name in [CATALOG, SIGNATURE, CERTIFICATE, CERT_SIGNATURE, filename] {
            body.extend(format!("--lune-test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n").bytes());
            body.extend(std::fs::read(directory.join(name)).unwrap());
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--lune-test--\r\n");
        let upload = |cookie: &str, data: Vec<u8>| {
            app.clone().oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/plugins/market/upload")
                    .header(header::COOKIE, cookie)
                    .header(
                        header::CONTENT_TYPE,
                        "multipart/form-data; boundary=lune-test",
                    )
                    .body(Body::from(data))
                    .unwrap(),
            )
        };
        assert_eq!(
            upload(&admin, body.clone()).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut corrupt = body.clone();
        let index = corrupt.len() - 32;
        corrupt[index] ^= 1;
        assert!(
            !upload(&cookie, corrupt)
                .await
                .unwrap()
                .status()
                .is_success()
        );
        assert_eq!(
            upload(&cookie, body).await.unwrap().status(),
            StatusCode::OK
        );
        request(
            &app,
            Method::PUT,
            "/api/plugins",
            &cookie,
            json!({"id":"content-source","enabled":true}),
            StatusCode::OK,
        )
        .await;
        let (body, _) = request(
            &app,
            Method::GET,
            "/api/plugins/content-source",
            &cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        let summary: Value = serde_json::from_str(&body).unwrap();
        assert!(
            summary["presets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == "vod")
        );
        if let Ok(url) = std::env::var("LUNE_TEST_ADULT_SUBSCRIPTION") {
            let (body, _) = request(
                &app,
                Method::PUT,
                "/api/plugins/content-source",
                &cookie,
                json!({"url":url}),
                StatusCode::OK,
            )
            .await;
            let config: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(config["subscriptions"][0]["hiddenAdultSources"], true);
            assert!(config["providers"].as_array().unwrap().is_empty());
            let original = state.config().await.unwrap();
            let mut allowed = original.clone();
            allowed["SiteConfig"]["ShowAdultContent"] = json!(true);
            crate::storage::save_config(&state.db, &allowed)
                .await
                .unwrap();
            let (body, _) = request(
                &app,
                Method::GET,
                "/api/plugins/content-source",
                &cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await;
            let visible: Value = serde_json::from_str(&body).unwrap();
            let providers = visible["providers"].as_array().unwrap();
            assert!(!providers.is_empty());
            assert!(providers.iter().all(|p| p["mature"] == true));
            crate::storage::save_config(&state.db, &original)
                .await
                .unwrap();
        }
        if let Ok(url) = std::env::var("LUNE_TEST_CONTENT_SUBSCRIPTION") {
            request(
                &app,
                Method::PUT,
                "/api/plugins/content-source",
                &cookie,
                json!({"url":url}),
                StatusCode::OK,
            )
            .await;
            let provider = std::env::var("LUNE_TEST_CONTENT_PROVIDER").unwrap();
            let query = std::env::var("LUNE_TEST_CONTENT_QUERY").unwrap();
            let source = format!("content-source:{provider}");
            let path = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("source", &source)
                .append_pair("q", &query)
                .finish();
            let (body, _) = request(
                &app,
                Method::GET,
                &format!("/api/source-browser/search?{path}"),
                &cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await;
            let results: Value = serde_json::from_str(&body).unwrap();
            let id = results["items"][0]["id"]
                .as_str()
                .expect("expected a search hit");
            let (body, _) = request(
                &app,
                Method::GET,
                &format!("/api/detail?source={source}&id={id}"),
                &cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await;
            let film: Value = serde_json::from_str(&body).unwrap();
            let marker = film["episodes"][0]
                .as_str()
                .expect("expected a playable episode");
            let (_, headers) = request(
                &app,
                Method::GET,
                marker,
                &cookie,
                Value::Null,
                StatusCode::TEMPORARY_REDIRECT,
            )
            .await;
            let mut path = headers[header::LOCATION].to_str().unwrap().to_owned();
            for _ in 0..4 {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(&path)
                            .header(header::COOKIE, &cookie)
                            .header(header::RANGE, "bytes=0-65535")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert!(
                    response.status().is_success(),
                    "media response {}",
                    response.status()
                );
                let mut stream = response.into_body().into_data_stream();
                let chunk = stream.next().await.unwrap().unwrap();
                if !chunk.starts_with(b"#EXTM3U") {
                    assert!(!chunk.is_empty());
                    break;
                }
                let mut manifest = chunk.to_vec();
                while let Some(chunk) = stream.next().await {
                    manifest.extend_from_slice(&chunk.unwrap());
                }
                path = std::str::from_utf8(&manifest)
                    .unwrap()
                    .lines()
                    .find(|line| line.starts_with("/api/"))
                    .unwrap()
                    .to_owned();
            }
        }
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
    check_ad_filtered_cache(&state, &app, &cookie, playlist, &cache_fixture).await;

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
        if let Some(directory) = &bundle {
            install_from_bundle(&state, directory, HLS);
        } else {
            request(
                &app,
                Method::POST,
                MARKET,
                &cookie,
                install(HLS),
                StatusCode::OK,
            )
            .await;
        }
        check_real_subscription(&state, &app, &cookie).await;
    }
    upstream.abort();
    state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "replays the live FFzy subscription and a Linux learning plugin"]
async fn hls_filters_first_play_and_learns_from_real_cms_works() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState {
        owner: "root".into(),
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Licenses::test_ultimate(),
        plugins: crate::plugins::Runtime::start_with_cache(
            crate::player_tools::Cache::with_data_dir(dir.path()),
        )
        .await
        .unwrap()
        .with_test_market(dir.path().join("plugins")),
    };
    if let Some(bundle) = std::env::var_os("LUNE_TEST_PLUGIN_RELEASE_DIR") {
        install_from_bundle(&state, Path::new(&bundle), HLS);
    } else {
        let binary = std::env::var_os("LUNE_TEST_HLS_LEARNING_LIBRARY")
            .expect("local .so for learning test");
        state
            .plugins
            .market()
            .local_hls_fixture(&std::fs::read(binary).unwrap());
    }
    let cookie = fixture_session(&state, "root", 1, true).await;
    let input = std::env::var_os("LUNE_TEST_HLS_SUBSCRIPTION").expect("test subscription");
    let config = crate::config::decode_subscription(&std::fs::read(input).unwrap()).unwrap();
    crate::storage::save_config(&state.db, &config)
        .await
        .unwrap();
    let app = crate::app(state.clone());
    let toggle = |id, enabled| {
        request(
            &app,
            Method::PUT,
            "/api/plugins",
            &cookie,
            json!({"id":id,"enabled":enabled}),
            StatusCode::OK,
        )
    };
    let (rows, _) = request(
        &app,
        Method::GET,
        "/api/plugins",
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let rows: Value = serde_json::from_str(&rows).unwrap();
    assert!(
        rows["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == hls::OPTION && row["enabled"] == false)
    );
    async fn hls(app: &Router, cookie: &str, url: &str) -> (String, HeaderMap) {
        let (body, headers) =
            request(app, Method::GET, url, cookie, Value::Null, StatusCode::OK).await;
        if body.contains("#EXT-X-STREAM-INF") {
            let variant = body.lines().find(|line| line.starts_with('/')).unwrap();
            request(
                app,
                Method::GET,
                variant,
                cookie,
                Value::Null,
                StatusCode::OK,
            )
            .await
        } else {
            (body, headers)
        }
    }
    let (details, _) = request(
        &app,
        Method::GET,
        "/api/detail?source=ffzyapi.com&id=97846",
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let details: Value = serde_json::from_str(&details).unwrap();
    let original = details["playback_urls"][0].as_str().unwrap();
    let (unfiltered, headers) = hls(&app, &cookie, original).await;
    assert_eq!(unfiltered.matches("#EXTINF:").count(), 800);
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
    eprintln!("PASS filter off: all 800 HLS segments unchanged");

    toggle(HLS, true).await;
    let (body, headers) = hls(&app, &cookie, original).await;
    assert_eq!(
        body.matches("#EXTINF:").count(),
        791,
        "empty-library first play"
    );
    assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
    let duration = |manifest: &str| -> f64 {
        manifest
            .lines()
            .filter_map(|line| {
                line.strip_prefix("#EXTINF:")?
                    .split_once(',')?
                    .0
                    .parse::<f64>()
                    .ok()
            })
            .sum()
    };
    assert!((duration(&unfiltered) - duration(&body) - 37.0).abs() < 0.1);
    assert!(
        crate::storage::items(&state.db, "root", hls::KIND)
            .await
            .unwrap()
            .is_empty()
    );
    eprintln!(
        "PASS filter on, first play with learning off: 800 → 791 HLS segments, 37 seconds removed"
    );

    // Keep the real bytes and timecodes, but make only the first insert observable.
    let asset = crate::catalog::episode_address(&state, "root", "ffzyapi.com", "97846", 1)
        .await
        .unwrap();
    let (base, response) = state
        .catalog
        .hls_probe_response(&asset.source, asset.address, HeaderMap::new())
        .await
        .unwrap();
    let raw = response.text().await.unwrap();
    let (base, raw) = if raw.contains("#EXT-X-STREAM-INF") {
        let variant = raw
            .lines()
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .unwrap();
        let (base, response) = state
            .catalog
            .hls_probe_response(&asset.source, base.join(variant).unwrap(), HeaderMap::new())
            .await
            .unwrap();
        (base, response.text().await.unwrap())
    } else {
        (base, raw)
    };
    let settings_path = "/api/hls-ad-filter/settings?expectedUser=root";
    let (settings, _) = request(
        &app,
        Method::GET,
        settings_path,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let settings: Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(settings["automatic"], true);
    assert_eq!(settings["keywordPreset"], false);
    assert_eq!(settings["rules"], json!([]));
    if settings["keywordPresetSupported"] == true {
        request(
            &app,
            Method::PUT,
            settings_path,
            &cookie,
            json!({"automatic":false,"keywordPreset":true,"rules":[]}),
            StatusCode::OK,
        )
        .await;
        let fixture = concat!(
            "#EXTM3U\n#EXTINF:4,\nmain.ts\n",
            "#EXT-X-DISCONTINUITY\n#EXTINF:4,\n/ADS/second.ts?signature=abc%2B\n",
            "#EXT-X-DISCONTINUITY\n#EXTINF:4,\nnext.ts?signature=def%2B\n#EXT-X-ENDLIST\n"
        );
        let filter = hls::Filter::load(&state, "root").await.unwrap();
        let (filtered, _) = filter
            .clean(
                &state,
                hls::Media {
                    user: "root",
                    source: &asset.source,
                    source_revision: &asset.source_revision,
                    episode: None,
                },
                fixture,
                &base,
            )
            .await;
        let filtered = filtered.unwrap();
        assert_eq!(filtered.matches("#EXTINF:").count(), 2);
        assert!(filtered.contains("#EXT-X-DISCONTINUITY\n#EXTINF:4,\nnext.ts?signature=def%2B"));
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 800);
        assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
        eprintln!(
            "PASS built-in keywords: removed /ADS/ in the fixture and kept all 800 segments in the unmatched real sample"
        );
    }
    if settings["manualSupported"] == true {
        let urls: Vec<_> = raw
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        // Match one ad segment by its URL path regex and the next by a literal.
        let regex = regex::escape(base.join(urls[89]).unwrap().path());
        let literal = base.join(urls[90]).unwrap().path().to_owned();
        let save = |automatic, source: &str| {
            request(
                &app,
                Method::PUT,
                settings_path,
                &cookie,
                json!({"automatic":automatic,"rules":[
                    {"source":source,"kind":"regex","pattern":format!("{regex}(?:[?#]|$)")},
                    {"source":source,"kind":"contains","pattern":literal},
                ]}),
                StatusCode::OK,
            )
        };
        save(false, "different-source").await;
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 800);
        assert!(!headers.contains_key("x-lune-hls-ad-skipped"));

        save(false, "ffzyapi.com").await;
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 798);
        assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
        toggle(HLS, false).await;
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 800);
        assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
        toggle(HLS, true).await;

        save(true, "ffzyapi.com").await;
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 791);
        assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
        let extra = base.join(urls[10]).unwrap().path().to_owned();
        request(
            &app,
            Method::PUT,
            settings_path,
            &cookie,
            json!({"automatic":true,"rules":[{"source":"ffzyapi.com","kind":"contains","pattern":extra}]}),
            StatusCode::OK,
        )
        .await;
        let (body, headers) = hls(&app, &cookie, original).await;
        assert_eq!(body.matches("#EXTINF:").count(), 790);
        assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
        request(
            &app,
            Method::PUT,
            settings_path,
            &cookie,
            json!({"automatic":true,"rules":[]}),
            StatusCode::OK,
        )
        .await;
        eprintln!(
            "PASS manual rules: 800 on another source, 798 in manual-only mode, 800 with plugin off, 791 with overlapping results and 790 with one additional match"
        );
    }
    let mut position = 0;
    let single = raw
        .lines()
        .filter(|line| {
            if !line.is_empty() && !line.starts_with('#') {
                position += 1;
            }
            *line != "#EXT-X-DISCONTINUITY" || !matches!(position, 424 | 428)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let identity = hls::Episode {
        work: "97846".into(),
        number: 1,
    };
    let media = || hls::Media {
        user: "root",
        source: &asset.source,
        source_revision: &asset.source_revision,
        episode: Some(&identity),
    };

    toggle(hls::OPTION, true).await;
    let filter = hls::Filter::load(&state, "root").await.unwrap();
    assert!(
        filter
            .clean(&state, media(), &single, &base)
            .await
            .0
            .is_none()
    );
    for (id, expected, skip) in [(97846, 791, true), (99805, 646, true), (7466, 685, true)] {
        let (details, _) = request(
            &app,
            Method::GET,
            &format!("/api/detail?source=ffzyapi.com&id={id}"),
            &cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        let details: Value = serde_json::from_str(&details).unwrap();
        let url = details["playback_urls"][0].as_str().unwrap();
        let (body, headers) = hls(&app, &cookie, url).await;
        assert_eq!(body.matches("#EXTINF:").count(), expected, "CMS work {id}");
        assert_eq!(
            headers.contains_key("x-lune-hls-ad-skipped"),
            skip,
            "CMS work {id}"
        );
        eprintln!("PASS CMS work {id}: {expected} segments, ad skipped {skip}");
    }
    let filter = hls::Filter::load(&state, "root").await.unwrap();
    let (body, _) = filter.clean(&state, media(), &single, &base).await;
    assert_eq!(body.unwrap().matches("#EXTINF:").count(), 795);
    eprintln!(
        "PASS learned rule matches one verified insert without the second set of splice boundaries: 800 → 795"
    );
    let (body, headers) = hls(&app, &cookie, original).await;
    assert_eq!(body.matches("#EXTINF:").count(), 791);
    assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
    toggle(crate::player_tools::ARCHIVE_PLUGIN, true).await;
    let (job, _) = request(
        &app,
        Method::POST,
        "/api/video-cache?expectedUser=root&playback=true",
        &cookie,
        json!({"source":"ffzyapi.com","videoId":"97846","episode":1}),
        StatusCode::OK,
    )
    .await;
    let job: Value = serde_json::from_str(&job).unwrap();
    let id = job["id"].as_str().unwrap();
    wait_for_cache(&app, &cookie, id, false).await;
    let (body, headers) = hls(&app, &cookie, original).await;
    assert_eq!(headers["x-lune-cache"], id);
    assert_eq!(headers["x-lune-hls-ad-skipped"], "1");
    assert_eq!(body.matches("#EXTINF:").count(), 791);
    request(
        &app,
        Method::POST,
        &format!("/api/video-cache/{id}/pause?expectedUser=root"),
        &cookie,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    eprintln!("PASS progressive cache exposes the same 791-segment plan");

    toggle(HLS, false).await;
    let (body, headers) = hls(&app, &cookie, original).await;
    assert_eq!(body.matches("#EXTINF:").count(), 800);
    assert!(!headers.contains_key("x-lune-hls-ad-skipped"));
    assert!(!headers.contains_key("x-lune-cache"));
    eprintln!(
        "PASS filter off after learning: bypasses the filtered cache and returns 800 segments"
    );
    state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn automatic_cache_coalesces_concurrent_sources_and_hands_off_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState {
        owner: "root".into(),
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Licenses::test_professional(),
        plugins: crate::plugins::Runtime::start_with_cache(
            crate::player_tools::Cache::with_data_dir(dir.path()),
        )
        .await
        .unwrap(),
    };
    let cookie = fixture_session(&state, "root", 1, true).await;
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let media_base = base.clone();
    let tail = Arc::new(Semaphore::new(0));
    let tail_gate = tail.clone();
    let upstream = Router::new()
        .route("/{source}/cms", get(move |axum::extract::Path(source): axum::extract::Path<String>| async move {
            let media = format!("第01集${media_base}/{source}/first.m3u8#第02集${media_base}/{source}/second.m3u8");
            Json(json!({"list":[{"vod_id":"1","vod_name":"Fixture","vod_year":"2024","vod_play_url":media}]}))
        }))
        .route("/{source}/first.m3u8", get(|| async { FIXTURE }))
        .route("/{source}/second.m3u8", get(|| async { CLEAN }))
        .route("/{source}/before.ts", get(|| async { "before" }))
        .route("/{source}/ad.ts", get(|| async { "ad" }))
        .route("/{source}/after.ts", get(move || async move {
            let _ = tail_gate.acquire().await;
            "after"
        }));
    let server = tokio::spawn(async move { axum::serve(socket, upstream).await.unwrap() });
    crate::storage::save_config(
        &state.db,
        &json!({"api_site":{"a":{"api":format!("{base}/a/cms")},"b":{"api":format!("{base}/b/cms")}}}),
    )
    .await
    .unwrap();
    let database = state.db.clone();
    let app = crate::app(state);
    request(
        &app,
        Method::PUT,
        "/api/plugins",
        &cookie,
        json!({"id":crate::player_tools::ARCHIVE_PLUGIN,"enabled":true}),
        StatusCode::OK,
    )
    .await;
    async fn start(app: &Router, cookie: &str, source: &str, episode: u8, query: &str) -> Value {
        let (body, _) = request(
            app,
            Method::POST,
            &format!("/api/video-cache?expectedUser=root{query}"),
            cookie,
            json!({"source":source,"videoId":"1","episode":episode}),
            StatusCode::OK,
        )
        .await;
        serde_json::from_str(&body).unwrap()
    }
    const AUTO: &str = "&playback=true";
    let (a, b) = tokio::join!(
        start(&app, &cookie, "a", 1, AUTO),
        start(&app, &cookie, "b", 1, AUTO)
    );
    assert_eq!(a["id"], b["id"]);
    let old = a["id"].as_str().unwrap();
    wait_for_cache(&app, &cookie, old, false).await;
    let list = || async {
        let (body, _) = request(
            &app,
            Method::GET,
            "/api/video-cache?expectedUser=root",
            &cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        serde_json::from_str::<Value>(&body).unwrap()["jobs"]
            .as_array()
            .unwrap()
            .clone()
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let rows = list().await;
            if rows.iter().any(|row| {
                row["id"] == old
                    && row["playableRanges"]
                        .as_array()
                        .is_some_and(|ranges| !ranges.is_empty())
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first owner has downloaded segments");
    let other = if a["source"] == "a" { "b" } else { "a" };
    let failure = format!("{AUTO}&failedCacheId={old}");
    let replacement = start(&app, &cookie, other, 1, &failure).await;
    assert_ne!(replacement["id"], old);
    assert_eq!(replacement["source"], other);
    assert_eq!(
        start(&app, &cookie, other, 1, &failure).await["id"],
        replacement["id"]
    );
    let replacement_id = replacement["id"].as_str().unwrap();
    wait_for_cache(&app, &cookie, replacement_id, false).await;
    assert!(
        list()
            .await
            .iter()
            .any(|row| row["id"] == replacement_id && row["canStream"] == true)
    );
    let play_url = format!("/api/video-cache/{replacement_id}/play.m3u8?expectedUser=root");
    let (playlist, _) = request(
        &app,
        Method::GET,
        &play_url,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let segments: Vec<_> = playlist
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect();
    assert_eq!(segments.len(), 3);
    assert!(
        segments
            .iter()
            .all(|line| line.starts_with(&format!("/api/video-cache/{replacement_id}/live/")))
    );
    assert_eq!(
        request(
            &app,
            Method::GET,
            segments[0],
            &cookie,
            Value::Null,
            StatusCode::OK
        )
        .await
        .0,
        "before"
    );
    request(
        &app,
        Method::GET,
        &play_url.replace("expectedUser=root", "expectedUser=other"),
        &cookie,
        Value::Null,
        StatusCode::CONFLICT,
    )
    .await;
    tail.close();
    wait_for_cache(&app, &cookie, replacement_id, true).await;
    assert_eq!(
        request(
            &app,
            Method::GET,
            segments[2],
            &cookie,
            Value::Null,
            StatusCode::OK
        )
        .await
        .0,
        "after"
    );
    let (completed, _) = request(
        &app,
        Method::GET,
        &play_url,
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert!(completed.contains(&format!("/api/video-cache/{replacement_id}/asset/")));
    let manual = start(&app, &cookie, "a", 2, "").await;
    wait_for_cache(&app, &cookie, manual["id"].as_str().unwrap(), true).await;
    let protected = start(
        &app,
        &cookie,
        "b",
        2,
        &format!("{AUTO}&failedCacheId={}", manual["id"].as_str().unwrap()),
    )
    .await;
    assert_eq!(protected["id"], manual["id"]);
    let (body, _) = request(
        &app,
        Method::GET,
        "/api/video-cache?expectedUser=root",
        &cookie,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let listing: Value = serde_json::from_str(&body).unwrap();
    let rows = listing["jobs"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let retired = rows.iter().find(|row| row["id"] == old).unwrap();
    assert_eq!(retired["superseded"], true);
    assert!(retired["bytes"].as_u64().unwrap() > 0);
    assert_eq!(protected["superseded"], false);
    crate::storage::save_config(&database, &json!({"api_site":{}}))
        .await
        .unwrap();
    let inaccessible = list().await;
    assert_eq!(inaccessible.len(), rows.len());
    assert!(
        inaccessible
            .iter()
            .all(|job| job["status"] == "unavailable")
    );
    for lookup in [
        "matchTitle=Fixture".to_owned(),
        "matchTitle=other&matchSource=a&matchVideoId=1".to_owned(),
        format!("jobId={replacement_id}"),
    ] {
        let (body, _) = request(
            &app,
            Method::GET,
            &format!("/api/video-cache?expectedUser=root&{lookup}"),
            &cookie,
            Value::Null,
            StatusCode::OK,
        )
        .await;
        let scoped: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(scoped["jobs"], json!([]));
        assert!(scoped.get("used").is_none());
    }
    server.abort();
}
