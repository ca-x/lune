use super::*;
use axum::{Router, body::Body, http::Request, response::Response};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn request(app: &Router, method: Method, path: &str, cookie: &str, data: Value) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(data.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}
fn cookie(r: Response) -> String {
    assert_eq!(r.status(), StatusCode::OK);
    r.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}
fn digest(cookie: &str) -> String {
    let mut h = HeaderMap::new();
    h.insert(header::COOKIE, cookie.parse().unwrap());
    crate::account::session_digest(&h).unwrap()
}
async fn pending(
    player: &MagnetPlayer,
    state: &AppState,
    cookie: &str,
    peer: SocketAddr,
) -> Result<Arc<Job>, Error> {
    let source =
        Source::parse("magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    player
        .start(state, "viewer".into(), digest(cookie), source, Some(peer))
        .await
}
// Read through the regular authenticated HTTP route, then keep its response body
// open across the admin operation to check already-buffered data is revoked too.
async fn open_video(
    player: &MagnetPlayer,
    state: &AppState,
    app: &Router,
    cookie: &str,
    magnet: &str,
    peer: SocketAddr,
) -> (Arc<Job>, Body) {
    let job = player
        .start(
            state,
            "viewer".into(),
            digest(cookie),
            Source::parse(magnet).unwrap(),
            Some(peer),
        )
        .await
        .unwrap();
    let url = ready(&job).await.files[0].stream_url.clone();
    let response = request(app, Method::GET, &url, cookie, Value::Null).await;
    assert_eq!(response.status(), StatusCode::OK);
    (job, response.into_body())
}
async fn enable(app: &Router, cookie: &str) {
    assert_eq!(
        request(
            app,
            Method::PUT,
            "/api/plugins",
            cookie,
            json!({"id":PLUGIN,"enabled":true})
        )
        .await
        .status(),
        StatusCode::OK
    );
}

async fn state() -> AppState {
    let state = AppState {
        db: crate::storage::connect("sqlite::memory:").await.unwrap(),
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    };
    crate::config::initialize(&state).await.unwrap();
    crate::account::initialize(&state, "magnet-owner-secret")
        .await
        .unwrap();
    state
}

async fn owner_login(app: &Router) -> String {
    cookie(
        request(
            app,
            Method::POST,
            "/api/login",
            "",
            json!({"username":"owner","password":"magnet-owner-secret"}),
        )
        .await,
    )
}

fn credentials() -> Value {
    json!({"username":"viewer","password":"magnet-viewer-secret","confirmPassword":"magnet-viewer-secret"})
}

async fn success(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap()
}

fn management(action: &str, owner: &str) -> Request<Body> {
    Request::post("/api/admin/user")
        .header(header::COOKIE, owner)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"action": action, "targetUsername": "viewer"}).to_string(),
        ))
        .unwrap()
}

async fn import_request(app: &Router, owner: &str) -> Request<Body> {
    let backup = request(
        app,
        Method::POST,
        "/api/admin/data_migration/export",
        owner,
        json!({"password":"magnet-backup"}),
    )
    .await;
    assert_eq!(backup.status(), StatusCode::OK);
    let mut form=b"--magnet\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nmagnet-backup\r\n--magnet\r\nContent-Disposition: form-data; name=\"file\"; filename=\"lune.dat\"\r\n\r\n".to_vec();
    form.extend(to_bytes(backup.into_body(), 1 << 20).await.unwrap());
    form.extend(b"\r\n--magnet--\r\n");
    Request::post("/api/admin/data_migration/import")
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=magnet")
        .header(header::COOKIE, owner)
        .body(Body::from(form))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn deletion_and_encrypted_restore_revoke_the_old_generation() {
    let state = state().await;
    let app = crate::app(state.clone());
    let player = state.plugins.service::<MagnetPlayer>().unwrap();
    let (_dir, seeder, magnet) = seed_pattern().await;
    let seed = seeder.listen_addr().unwrap();
    let peer = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = peer.local_addr().unwrap();
    let owner = owner_login(&app).await;
    let credentials = credentials();
    let first = cookie(request(&app, Method::POST, "/api/register", "", credentials.clone()).await);
    enable(&app, &first).await;
    let (previous, first_body) = open_video(&player, &state, &app, &first, &magnet, seed).await;
    // Either the simultaneous create commits before deletion and is drained, or the
    // old login fails admission after deletion. Both must leave the registry empty.
    let (deleted, raced) = tokio::join!(
        request(
            &app,
            Method::POST,
            "/api/admin/user",
            &owner,
            json!({"action":"deleteUser","targetUsername":"viewer"})
        ),
        pending(&player, &state, &first, addr)
    );
    assert_eq!(
        success(deleted).await,
        json!({"ok":true,"success":true,"cleanupPending":false})
    );
    assert!(previous.done.is_cancelled());
    assert!(to_bytes(first_body, PATTERN.len()).await.is_err());
    assert!(player.cache.is_empty());
    if let Ok(other) = raced {
        assert!(other.done.is_cancelled());
    }
    assert!(player.registry.lock().await.jobs.is_empty());
    let second =
        cookie(request(&app, Method::POST, "/api/register", "", credentials.clone()).await);
    enable(&app, &second).await;
    assert!(matches!(
        pending(&player, &state, &first, addr).await,
        Err(Error(StatusCode::UNAUTHORIZED, _))
    ));
    assert_eq!(
        request(
            &app,
            Method::GET,
            &format!("/api/magnet/jobs/{}", previous.id),
            &second,
            Value::Null
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    let (active, second_body) = open_video(&player, &state, &app, &second, &magnet, seed).await;
    // Model a request that passed require_user just before the old account was deleted.
    let new_user = crate::account::session_user(&state, &digest(&second))
        .await
        .unwrap();
    let preauthenticated = http::routes()
        .layer(axum::Extension(new_user))
        .with_state(state.clone());
    for path in [
        "/api/magnet/jobs".into(),
        format!("/api/magnet/jobs/{}", active.id),
    ] {
        assert_eq!(
            request(&preauthenticated, Method::GET, &path, &first, Value::Null)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let resolving = pending(&player, &state, &second, addr).await.unwrap();
    let import = import_request(&app, &owner).await;
    let restored = app.clone().oneshot(import).await.unwrap();
    let result = success(restored).await;
    assert_eq!(result["cleanupPending"], false, "{result}");
    assert!(active.done.is_cancelled() && resolving.done.is_cancelled());
    assert!(to_bytes(second_body, PATTERN.len()).await.is_err());
    assert!(player.cache.is_empty());
    let third = cookie(request(&app, Method::POST, "/api/login", "", credentials).await);
    let list = request(&app, Method::GET, "/api/magnet/jobs", &third, Value::Null).await;
    assert_eq!(list.status(), StatusCode::OK);
    let view: Value =
        serde_json::from_slice(&to_bytes(list.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(view, json!({"jobs":[]}));
    assert!(matches!(
        pending(&player, &state, &second, addr).await,
        Err(Error(StatusCode::UNAUTHORIZED, _))
    ));
    player.shutdown().await;
    seeder.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn committed_restore_reports_pending_cleanup_and_monitor_drains_after_query_failure() {
    cleanup_query_failure(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn committed_ban_reports_pending_cleanup_and_monitor_drains_after_query_failure() {
    cleanup_query_failure(false).await;
}

async fn cleanup_query_failure(restore: bool) {
    let state = state().await;
    let app = crate::app(state.clone());
    let owner = owner_login(&app).await;
    let credentials = credentials();
    let viewer = cookie(request(&app, Method::POST, "/api/register", "", credentials).await);
    enable(&app, &viewer).await;
    let player = state.plugins.service::<MagnetPlayer>().unwrap();
    let (_dir, seeder, magnet) = seed_pattern().await;
    let (active, body) = open_video(
        &player,
        &state,
        &app,
        &viewer,
        &magnet,
        seeder.listen_addr().unwrap(),
    )
    .await;
    let operation = if restore {
        import_request(&app, &owner).await
    } else {
        management("ban", &owner)
    };

    // Hold the purge at the registry boundary until SQLite has committed and
    // revoked the original login. Closing this test's pool then fails the first
    // cleanup query without modifying the restore transaction or adding a test hook.
    let lock = player.registry.lock().await;
    let committing = tokio::spawn(app.oneshot(operation));
    let creator = digest(&viewer);
    timeout(Duration::from_secs(60), async {
        loop {
            match crate::account::session_user(&state, &creator).await {
                Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                Err(Error(StatusCode::UNAUTHORIZED, _)) => break,
                Err(e) => panic!("unexpected pre-commit query error {e:?}"),
            }
        }
    })
    .await
    .expect("account operation commits before its cleanup");
    state.db.clone().close().await.unwrap();
    drop(lock);
    let result = success(committing.await.unwrap().unwrap()).await;
    if !restore {
        assert_eq!(
            result,
            json!({"ok":true,"success":true,"cleanupPending":true})
        );
    }
    assert_eq!(result["cleanupPending"], true, "{result}");
    timeout(Duration::from_secs(20), active.done.cancelled())
        .await
        .expect("session monitor fails closed");
    assert!(to_bytes(body, PATTERN.len()).await.is_err());
    assert!(player.registry.lock().await.jobs.is_empty() && player.cache.is_empty());
    player.shutdown().await;
    seeder.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn deletion_returns_pending_on_timeout_and_late_purge_preserves_recreated_account() {
    let state = state().await;
    let app = crate::app(state.clone());
    let owner = owner_login(&app).await;
    let player = state.plugins.service::<MagnetPlayer>().unwrap();
    let peer = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let old = cookie(request(&app, Method::POST, "/api/register", "", credentials()).await);
    enable(&app, &old).await;
    let previous = pending(&player, &state, &old, peer_addr).await.unwrap();
    let lock = player.registry.lock().await;
    // Keep the registry locked across the entire response. An unbounded purge would hang.
    let response = timeout(
        Duration::from_secs(30),
        app.clone().oneshot(management("deleteUser", &owner)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        success(response).await,
        json!({"ok":true,"success":true,"cleanupPending":true})
    );
    drop(lock);
    assert!(matches!(
        crate::account::session_user(&state, &digest(&old)).await,
        Err(Error(StatusCode::UNAUTHORIZED, _))
    ));
    let new = cookie(request(&app, Method::POST, "/api/register", "", credentials()).await);
    enable(&app, &new).await;
    let current = pending(&player, &state, &new, peer_addr).await.unwrap();
    player.purge_revoked(&state, Some("viewer")).await.unwrap();
    assert!(previous.done.is_cancelled() && !current.stop.is_cancelled());
    player.shutdown().await;
    assert!(player.registry.lock().await.jobs.is_empty() && player.cache.is_empty());
}

#[tokio::test]
async fn admin_resolves_magnet_service_before_changing_account() {
    let state = state().await;
    let app = crate::app(state.clone());
    let owner = owner_login(&app).await;
    let viewer = cookie(request(&app, Method::POST, "/api/register", "", credentials()).await);
    state.plugins.shutdown().await.unwrap();
    for action in ["ban", "deleteUser"] {
        let response = app
            .clone()
            .oneshot(management(action, &owner))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            crate::account::session_user(&state, &digest(&viewer))
                .await
                .is_ok()
        );
    }
}

#[tokio::test]
async fn reenable_waits_for_a_committed_disable_even_if_caller_disconnects() {
    let player = MagnetPlayer::default();
    let stale = player
        .registry
        .lock()
        .await
        .admit("viewer".into(), String::new())
        .unwrap();
    let clone = player.clone();
    let disable = tokio::spawn(async move {
        clone
            .change_preference("viewer".into(), false, async { Ok(()) })
            .await
    });
    stale.stop.cancelled().await;
    disable.abort();
    let granted = CancellationToken::new();
    let marker = granted.clone();
    let clone = player.clone();
    let enabling = tokio::spawn(async move {
        clone
            .change_preference("viewer".into(), true, async move {
                marker.cancel();
                Ok(())
            })
            .await
    });
    tokio::task::yield_now().await;
    assert!(!granted.is_cancelled());
    player.registry.lock().await.jobs.remove(&stale.id);
    stale.done.cancel();
    enabling.await.unwrap().unwrap();
    assert!(granted.is_cancelled());
}
