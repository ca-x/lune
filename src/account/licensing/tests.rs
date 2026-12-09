use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request as HttpRequest,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use vouchkit_core::{SigningKey, encode_token, sign_master};

fn fixture() -> (SigningKey, Verifier) {
    let signer = SigningKey::from_seed(&[71; 32]);
    let verifier = Verifier::new(&[(1, signer.public())], None);
    (signer, verifier)
}

fn signed_license(
    signer: &SigningKey,
    domain: Option<&str>,
    tier: u8,
    expires_at: Option<u64>,
) -> Value {
    let host = domain.and_then(DomainBinding::parse);
    let claim = LicensePayload {
        class: Class::Standalone,
        license_id: [1; 16],
        entitlement_id: [2; 16],
        product: product_for(host.as_ref()),
        subject: "viewer@example.test".into(),
        tier,
        features: Default::default(),
        issued_at: 100,
        not_before: None,
        expires_at,
        renew_after: None,
        grace_secs: 0,
        max_app_version: None,
        max_devices: 0,
        device_pub: None,
        device_hint: None,
        tags: None,
        unlock: Vec::new(),
    };
    let token = encode_token(&sign_master(1, signer, &claim).unwrap());
    json!({"format":1,"domain":domain,"license":token})
}

fn verify_value(document: &Value, author: &Verifier) -> Result<Grant, Error> {
    verify(document.to_string().as_bytes(), author)
}

#[test]
fn licenses_bind_product_domain_key_and_edition() {
    let (key, author) = fixture();
    let selfhost = signed_license(&key, None, 1, None);
    assert_eq!(
        verify_value(&selfhost, &author).unwrap().effective(500),
        Edition::Selfhost
    );
    for (tier, edition) in [(2, Edition::Professional), (3, Edition::Ultimate)] {
        let license = signed_license(&key, Some("Video.Example.Test."), tier, Some(500));
        let grant = verify_value(&license, &author).unwrap();
        assert_eq!(grant.email, "viewer@example.test");
        assert_eq!(grant.effective(499), edition);
        assert_eq!(grant.effective(500), Edition::Selfhost);
        assert_eq!(grant.domain_label().as_deref(), Some("video.example.test"));
        for domain in [
            Value::Null,
            json!("different.example.test"),
            json!("*.example.test"),
            json!("*"),
        ] {
            let mut modified = license.clone();
            modified["domain"] = domain;
            assert!(verify_value(&modified, &author).is_err());
        }
        let mut missing_domain = license.clone();
        missing_domain.as_object_mut().unwrap().remove("domain");
        assert!(verify_value(&missing_domain, &author).is_err());
        assert!(verify_value(&license, &AUTHOR).is_err());
    }
    for (tier, expiry) in [(1, Some(500)), (2, None), (3, None), (4, Some(500))] {
        assert!(verify_value(&signed_license(&key, None, tier, expiry), &author).is_err());
    }
}

#[test]
fn only_ultimate_can_use_a_signed_wildcard() {
    let (key, author) = fixture();
    for tier in [2, 3] {
        let unbound = signed_license(&key, None, tier, Some(500));
        assert!(verify_value(&unbound, &author).is_err());
        let wildcard = signed_license(&key, Some("*"), tier, Some(500));
        if tier == 2 {
            assert!(verify_value(&wildcard, &author).is_err());
            continue;
        }
        let grant = verify_value(&wildcard, &author).unwrap();
        assert_eq!(grant.domain_label().as_deref(), Some("*"));
        assert_eq!(grant.effective(499), Edition::Ultimate);
        assert_eq!(grant.effective(500), Edition::Selfhost);
        let site = RequestSite::default().for_browser(Some("other.example.test"));
        let configured = domain::HostState::from_url(Some("https://video.example.test"));
        assert!(!Installed::Signed(grant).blocked(&site, &configured));
    }
}

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    host: &str,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = HttpRequest::builder()
        .method(method)
        .uri(path)
        .header("host", host);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    response(app, request.body(Body::empty()).unwrap()).await
}

async fn response(app: &Router, request: HttpRequest<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(request).await.unwrap();
    let status = res.status();
    let data = to_bytes(res.into_body(), 4096).await.unwrap();
    (status, serde_json::from_slice(&data).unwrap_or_default())
}

async fn state(url: &str, installed: Installed) -> AppState {
    AppState {
        db: storage::connect(url).await.unwrap(),
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
        licenses: Licenses(Arc::new(Store {
            current: RwLock::new(installed),
            ..Default::default()
        })),
    }
}

#[tokio::test]
async fn cache_limits_and_progressive_access_follow_the_effective_license() {
    let (signer, verifier) = fixture();
    let expiry = unix_time() + 3600;
    let professional = signed_license(&signer, Some("video.example.test"), 2, Some(expiry));
    let ultimate = signed_license(&signer, Some("*"), 3, Some(expiry));
    let expired = signed_license(&signer, Some("video.example.test"), 2, Some(500));
    for (installed, eligible, limit) in [
        (Installed::Included, false, json!(2)),
        (
            Installed::Signed(verify_value(&professional, &verifier).unwrap()),
            true,
            json!(8),
        ),
        (
            Installed::Signed(verify_value(&ultimate, &verifier).unwrap()),
            true,
            Value::Null,
        ),
        (
            Installed::Signed(verify_value(&expired, &verifier).unwrap()),
            false,
            json!(2),
        ),
    ] {
        let state = state("sqlite::memory:", installed).await;
        storage::seed_config(&state.db, json!({})).await.unwrap();
        super::super::create_fixture(&state.db, "owner", "fixture".into())
            .await
            .unwrap();
        let cookie = format!(
            "user_auth={}",
            super::super::issue(&state.db, "owner").await.unwrap()
        );
        let app = crate::app(state);
        let host = "video.example.test";
        let (status, data) = request(&app, Method::GET, "/api/server-config", host, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            data["videoCache"],
            json!({"playbackEligible": eligible, "autoCache": eligible, "taskLimit": limit})
        );

        let (status, _) = response(
            &app,
            HttpRequest::builder()
                .method(Method::PUT)
                .uri("/api/plugins")
                .header("host", host)
                .header("cookie", &cookie)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"id":"server-video-download","enabled":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = request(
            &app,
            Method::GET,
            "/api/video-cache?expectedUser=owner",
            host,
            Some(&cookie),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = request(
            &app,
            Method::GET,
            "/api/video-cache/00000000000000000000000000000000/live/1.ts?expectedUser=owner",
            host,
            Some(&cookie),
        )
        .await;
        assert_eq!(
            status,
            if eligible {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::FORBIDDEN
            }
        );
    }
}

#[tokio::test]
async fn a_paid_site_checks_the_domain_before_every_application_route() {
    let (key, author) = fixture();
    let grant = verify_value(
        &signed_license(&key, Some("video.example.test"), 2, Some(500)),
        &author,
    )
    .unwrap();
    assert!(grant.expired(unix_time()));
    let state = state("sqlite::memory:", Installed::Signed(grant)).await;
    super::super::create_fixture(&state.db, "viewer", "fixture".into())
        .await
        .unwrap();
    let cookie = format!(
        "user_auth={}",
        super::super::issue(&state.db, "viewer").await.unwrap()
    );
    let app = crate::app(state);
    let session = "/api/session";
    for host in [
        "video.example.test",
        "VIDEO.EXAMPLE.TEST.:443",
        "127.0.0.1:4321",
        "[fd00::1]",
        "nas.home.arpa",
        "lune.mynas.heiyu.space",
    ] {
        assert_eq!(
            request(&app, Method::GET, session, host, Some(&cookie))
                .await
                .0,
            StatusCode::OK,
            "{host}"
        );
    }
    for host in [
        "another.example.test",
        "evilheiyu.space",
        "heiyu.space.example.test",
        "sub.video.example.test",
        "8.8.8.8",
    ] {
        for (method, path) in [
            (Method::GET, session),
            (Method::GET, "/api/watch-room/rooms/missing/ws"),
            (Method::GET, "/api/media/relay/missing/video.m3u8"),
            (Method::GET, "/api/source-browser/list"),
            (Method::POST, "/api/login"),
            (Method::POST, "/api/register"),
            (Method::POST, "/api/parental-control/login"),
        ] {
            let (status, data) = request(&app, method, path, host, Some(&cookie)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{host} {path}");
            assert_eq!(data["error"], DOMAIN_MISMATCH);
        }
    }
    let (_, status) = request(
        &app,
        Method::GET,
        "/api/license/site?host=another.example.test",
        "video.example.test",
        None,
    )
    .await;
    assert_eq!(status["status"], "domainMismatch");
    assert_eq!(status["domain"], "video.example.test");
    assert!(status.get("email").is_none());
}

#[tokio::test]
async fn only_the_owner_can_set_reminders_and_remove_a_paid_license_within_selfhost_caps() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(FILE);
    let (signer, verifier) = fixture();
    let document = signed_license(&signer, Some("video.example.test"), 2, Some(500));
    std::fs::write(&path, document.to_string()).unwrap();
    let grant = verify_value(&document, &verifier).unwrap();
    let mut state = state("sqlite::memory:", Installed::Included).await;
    state.licenses = Licenses(Arc::new(Store {
        path: Some(path.clone()),
        current: RwLock::new(Installed::Signed(grant)),
        ..Default::default()
    }));
    for (name, hash) in [
        ("owner", "fixture"),
        ("member", "fixture"),
        ("child_a", CHILD),
        ("child_b", CHILD),
    ] {
        super::super::create_fixture(&state.db, name, hash.into())
            .await
            .unwrap();
    }
    let owner = format!(
        "user_auth={}",
        super::super::issue(&state.db, "owner").await.unwrap()
    );
    let member = format!(
        "user_auth={}",
        super::super::issue(&state.db, "member").await.unwrap()
    );
    let db = state.db.clone();
    let app = crate::app(state);
    let host = "video.example.test";
    let (_, status) = request(&app, Method::GET, "/api/license", host, Some(&owner)).await;
    assert_eq!(status["status"], "expired");
    assert_eq!(status["licensedEdition"], "professional");
    assert_eq!(status["edition"], "selfhost");
    assert_eq!(status["reminderDays"], 0);
    assert!(status["licenseId"].is_string());
    assert_eq!(status["canRemove"], true);

    let reminder = |cookie: &str, days: u16| {
        HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/license/reminder")
            .header("host", host)
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .body(Body::from(json!({"reminderDays": days}).to_string()))
            .unwrap()
    };
    assert_eq!(
        response(&app, reminder(&member, 7)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        response(&app, reminder(&owner, 366)).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        response(&app, reminder(&owner, 7)).await.1["reminderDays"],
        7
    );
    let (_, status) = request(&app, Method::GET, "/api/license", host, Some(&owner)).await;
    assert_eq!(status["reminderDays"], 7);

    let (_, member_status) = request(&app, Method::GET, "/api/license", host, Some(&member)).await;
    assert_eq!(member_status["canRemove"], false);
    assert!(member_status["licenseId"].is_null());
    let remove = |host, cookie| request(&app, Method::DELETE, "/api/license", host, Some(cookie));
    assert_eq!(remove(host, &member).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        remove("wrong.example.test", &owner).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        remove(host, &owner).await,
        (StatusCode::CONFLICT, json!({"error": CHILD_LIMIT_REACHED}))
    );
    assert!(path.exists());

    viewer::Entity::delete_by_id("child_b")
        .exec(&db)
        .await
        .unwrap();
    for _ in 0..2 {
        let (code, status) = remove(host, &owner).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(status["status"], "included");
        assert_eq!(status["canRemove"], false);
        assert_eq!(status["userCount"], 2);
        assert_eq!(status["childCount"], 1);
        assert_eq!(status["reminderDays"], 7);
    }
    assert!(!path.exists());
    let reloaded = Licenses::load(directory.path(), None).await;
    assert!(matches!(reloaded.current(), Installed::Included));
    assert_eq!(
        request(
            &app,
            Method::GET,
            "/api/session",
            "other.example.test",
            Some(&owner)
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn account_caps_share_the_transaction_and_count_children_separately() {
    account_caps("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires LUNE_TEST_POSTGRES_URL with permission to create a temporary schema"]
async fn postgres_license_account_caps() {
    let address = std::env::var("LUNE_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(&address).await.unwrap();
    let schema = format!("lune_license_{:016x}", rand::random::<u64>());
    db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut uri = url::Url::parse(&address).unwrap();
    uri.query_pairs_mut()
        .append_pair("options", &format!("-c search_path={schema}"));
    account_caps(uri.as_str()).await;
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

async fn account_caps(uri: &str) {
    let state = state(uri, Installed::Included).await;
    let site = RequestSite::default();
    for i in 0..19 {
        super::super::create_fixture(&state.db, &format!("member_{i}"), "fixture".into())
            .await
            .unwrap();
    }
    super::super::create_fixture(&state.db, "owner", "fixture".into())
        .await
        .unwrap();
    async fn add(state: &AppState, site: &RequestSite, name: &str) -> Result<(), Error> {
        let tx = state.db.begin().await?;
        state.licenses.reserve_account(&tx, "owner", site).await?;
        super::super::insert_viewer(&tx, name, "fixture".into()).await?;
        tx.commit().await?;
        Ok(())
    }
    let (a, b) = tokio::join!(add(&state, &site, "racer_a"), add(&state, &site, "racer_b"));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    for result in [a, b].into_iter().filter_map(Result::err) {
        assert_eq!(result.1, LIMIT_REACHED);
    }
    assert_eq!(account_count(&state.db, "owner").await.unwrap(), 20);
    viewer::Entity::delete_by_id("member_1")
        .exec(&state.db)
        .await
        .unwrap();
    viewer::Entity::delete_by_id("member_2")
        .exec(&state.db)
        .await
        .unwrap();
    let tx = state.db.begin().await.unwrap();
    state
        .licenses
        .reserve_child(&tx, "owner", &site)
        .await
        .unwrap();
    super::super::insert_viewer(&tx, "first_child", CHILD.to_owned())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let tx = state.db.begin().await.unwrap();
    assert_eq!(
        state
            .licenses
            .reserve_child(&tx, "owner", &site)
            .await
            .unwrap_err()
            .1,
        CHILD_LIMIT_REACHED
    );
    tx.rollback().await.unwrap();
    assert_eq!(child_count(&state.db).await.unwrap(), 1);
}
