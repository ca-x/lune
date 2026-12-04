use super::*;
use crate::{
    account,
    storage::{
        self,
        entities::{session, viewer},
    },
};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use base64::engine::general_purpose::STANDARD;
use openidconnect::{
    JsonWebKeyId, PrivateSigningKey,
    core::{CoreEdDsaPrivateSigningKey, CoreJwsSigningAlgorithm},
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, PaginatorTrait};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use url::Url;

const SITE: &str = "https://lune.example";
const ISSUER: &str = "https://id.example/tenant";
async fn state(cfg: &Value) -> AppState {
    let db = storage::connect("sqlite::memory:").await.unwrap();
    storage::save_config(&db, cfg).await.unwrap();
    AppState {
        db,
        owner: "owner".into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    }
}
fn no_oidc() -> oidc::Transport {
    oidc::Transport(Box::new(|_| panic!("unexpected OIDC request")))
}
async fn call(app: &Router, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Response {
    let mut req = Request::builder().uri(path);
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let req = if let Some(body) = body {
        req.method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
    } else {
        req.body(Body::empty())
    };
    app.clone().oneshot(req.unwrap()).await.unwrap()
}
async fn json_body(r: Response) -> Value {
    serde_json::from_slice(&to_bytes(r.into_body(), 64 * 1024).await.unwrap()).unwrap()
}
fn cookie(r: &Response) -> &str {
    r.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
}
fn location(r: &Response) -> &str {
    r.headers()[header::LOCATION].to_str().unwrap()
}

#[test]
fn settings_fail_closed_without_falling_back_to_another_provider() {
    for base in [
        "http://lune.example",
        "https://user@lune.example",
        "https://lune.example/path",
        "https://lune.example?",
        "https://lune.example/#fragment",
        " HTTPS://lune.example",
    ] {
        assert!(config::site_base(base).is_none(), "{base}");
    }
    assert_eq!(
        config::site_base("https://lune.example:443/"),
        Some(SITE.into())
    );
    let legacy = json!({"enabled":true,"issuer":ISSUER,"clientId":"lune"});
    let p = config::providers(&json!({"OIDCAuthConfig":legacy}))
        .pop()
        .unwrap();
    assert_eq!(p.callback_path(), "/api/auth/oidc/callback");
    let mut modern = legacy.clone();
    modern["id"] = "work".into();
    for rows in [json!([]), json!({}), json!([modern, modern])] {
        assert!(
            config::providers(&json!({"OIDCProviders":rows,"OIDCAuthConfig":legacy})).is_empty()
        );
    }
    for (key, val) in [
        ("enabled", false.into()),
        ("issuer", "http://id.example".into()),
        ("minTrustLevel", 1.into()),
        ("id", "../bad".into()),
        ("clientId", "".into()),
    ] {
        let mut invalid = modern.clone();
        invalid[key] = val;
        assert!(config::providers(&json!({"OIDCProviders":[invalid]})).is_empty());
    }
    assert!(!config::registration(
        &json!({"UserConfig":{"RequireInviteCode":true}}),
        true
    ));
    assert!(!config::registration(
        &json!({"UserConfig":{"AllowRegister":false}}),
        true
    ));
}

#[tokio::test]
async fn binding_survives_login_and_refuses_collisions_bans_and_owner() {
    let mut state = state(&json!({"SiteConfig":{"DefaultUserTags":["members"]}})).await;
    let id = ["oidc", ISSUER, "owner"];
    account::create_fixture(&state.db, "owner", "existing hash".into())
        .await
        .unwrap();
    storage::put(
        &state.db,
        "owner",
        "favorite",
        "movie",
        json!({"title":"private"}),
    )
    .await
    .unwrap();
    assert!(
        identity::sign_in(&state, &Default::default(), id, None, |_| Ok(false))
            .await
            .is_err()
    );
    let local = Default::default();
    let (first, second) = tokio::join!(
        identity::sign_in(&state, &local, id, None, |_| Ok(true)),
        identity::sign_in(&state, &local, id, None, |_| Ok(true))
    );
    assert!(first.is_ok() && second.is_ok());
    let response = identity::sign_in(&state, &Default::default(), id, None, |_| Ok(false))
        .await
        .unwrap()
        .response;
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, cookie(&response).parse().unwrap());
    let user = account::authenticate(&state, &headers).await.unwrap();
    assert_eq!(user.role, "user");
    assert_ne!(user.username, "owner");
    assert_eq!(
        state.config().await.unwrap()["UserConfig"]["Users"][0],
        json!({"username":user.username,"tags":["members"]})
    );
    assert!(
        storage::items(&state.db, &user.username, "favorite")
            .await
            .unwrap()
            .is_empty()
    );
    let view = viewer::Entity::find_by_id(&user.username)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    assert!(view.hash.starts_with("$argon2id$"));
    let mut banned: viewer::ActiveModel = view.into();
    banned.banned = Set(true);
    banned.update(&state.db).await.unwrap();
    assert!(
        identity::sign_in(&state, &Default::default(), id, None, |_| Ok(true))
            .await
            .is_err()
    );
    let other = identity::sign_in(
        &state,
        &Default::default(),
        ["oidc", "https://second.example", "owner"],
        None,
        |_| Ok(true),
    )
    .await
    .unwrap()
    .response;
    headers.insert(header::COOKIE, cookie(&other).parse().unwrap());
    assert_ne!(
        account::authenticate(&state, &headers)
            .await
            .unwrap()
            .username,
        user.username
    );
    state.owner = user.username.clone();
    assert!(
        identity::sign_in(&state, &Default::default(), id, None, |_| Ok(true))
            .await
            .is_err()
    );
    state.owner = "owner".into();
    let existing = viewer::Entity::find_by_id(&user.username)
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    storage::remove_viewer(&state.db, existing).await.unwrap();
    account::create_fixture(&state.db, &user.username, "local hash".into())
        .await
        .unwrap();
    assert!(
        identity::sign_in(&state, &Default::default(), id, None, |_| Ok(true))
            .await
            .is_err()
    );
    assert_eq!(
        viewer::Entity::find_by_id(&user.username)
            .one(&state.db)
            .await
            .unwrap()
            .unwrap()
            .hash,
        "local hash"
    );
    assert_eq!(
        viewer::Entity::find_by_id("owner")
            .one(&state.db)
            .await
            .unwrap()
            .unwrap()
            .hash,
        "existing hash"
    );
}

fn signing_key() -> CoreEdDsaPrivateSigningKey {
    // RFC 8410 PKCS#8 Ed25519 prefix plus a fresh per-test seed.
    let mut der = vec![
        0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20,
    ];
    let mut seed = [0; 32];
    OsRng.fill_bytes(&mut seed);
    der.extend_from_slice(&seed);
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der)
    );
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, Some(JsonWebKeyId::new("fixture".into())))
        .unwrap()
}

// The browser and fixture provider communicate only through public routes and normal HTTP messages.
// Sign each response with the key whose public half was served from the discovered JWKS endpoint.
fn provider_transport(authorization: Arc<Mutex<HashMap<String, String>>>) -> oidc::Transport {
    provider_with_scopes(authorization, &["openid", "profile"])
}

fn provider_with_scopes(
    authorization: Arc<Mutex<HashMap<String, String>>>,
    scopes: &'static [&'static str],
) -> oidc::Transport {
    let key = signing_key();
    oidc::Transport(Box::new(move |req| {
        let response = match req.uri().path() {
            "/tenant/.well-known/openid-configuration" => {
                let mut metadata = json!({"issuer":ISSUER,"authorization_endpoint":"https://id.example/authorize","jwks_uri":"https://id.example/keys","token_endpoint":"https://id.example/token","response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["EdDSA"],"token_endpoint_auth_methods_supported":["client_secret_basic"],"scopes_supported":scopes});
                if scopes.contains(&"profile") {
                    metadata["userinfo_endpoint"] = "https://id.example/userinfo".into();
                }
                metadata
            }
            "/keys" => json!({"keys":[key.as_verification_key()]}),
            "/token" => {
                assert_eq!(req.method(), "POST");
                assert!(req.headers().contains_key(header::AUTHORIZATION));
                let form: HashMap<_, _> = url::form_urlencoded::parse(req.body())
                    .into_owned()
                    .collect();
                let params = authorization.lock().unwrap();
                assert_eq!(form["redirect_uri"], params["redirect_uri"]);
                assert_eq!(
                    URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())),
                    params["code_challenge"]
                );
                let now = chrono::Utc::now().timestamp();
                let code = form["code"].as_str();
                let mut claims = json!({"iss":ISSUER,"sub":"owner","preferred_username":"owner","aud":"lune","exp":now+300,"iat":now,"nonce":params["nonce"]});
                if code.starts_with("profile-") {
                    claims["sub"] = code.into();
                    claims.as_object_mut().unwrap().remove("preferred_username");
                }
                match code {
                    "wrong-nonce" => claims["nonce"] = "other".into(),
                    "wrong-aud" => claims["aud"] = "other".into(),
                    "wrong-iss" => claims["iss"] = "https://other.example".into(),
                    "expired" => claims["exp"] = (now - 1).into(),
                    "wrong-azp" => claims["azp"] = "other".into(),
                    "wrong-hash" => claims["at_hash"] = "other".into(),
                    "setup-owner" => claims["groups"] = json!(["ADMIN"]),
                    "setup-member" => claims["groups"] = json!(["MEMBER"]),
                    "ok" => {
                        claims["at_hash"] = URL_SAFE_NO_PAD
                            .encode(&sha2::Sha512::digest(b"fixture-access")[..32])
                            .into()
                    }
                    "profile-mismatch" | "profile-offline" => {
                        claims["nickname"] = "Signed profile".into();
                    }
                    _ => {}
                }
                let signing_input = format!(
                    "{}.{}",
                    URL_SAFE_NO_PAD.encode(br#"{"kid":"fixture","alg":"EdDSA"}"#),
                    URL_SAFE_NO_PAD.encode(claims.to_string())
                );
                let mut signature = key
                    .sign(&CoreJwsSigningAlgorithm::EdDsa, signing_input.as_bytes())
                    .unwrap();
                if code == "wrong-signature" {
                    signature[0] ^= 1;
                }
                let token = if code.starts_with("profile-") {
                    code
                } else {
                    "fixture-access"
                };
                let mut tokens = json!({"access_token":token,"token_type":"Bearer"});
                if code != "missing-id-token" {
                    tokens["id_token"] =
                        format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature)).into();
                }
                tokens
            }
            "/userinfo" => match req.headers()[header::AUTHORIZATION].to_str().unwrap() {
                "Bearer profile-match" => {
                    json!({"sub":"profile-match","preferred_username":"stellar","nickname":"Stella"})
                }
                "Bearer profile-conflict" => {
                    json!({"sub":"profile-conflict","preferred_username":"czyt","name":"Separate viewer"})
                }
                "Bearer profile-mismatch" => {
                    json!({"sub":"different-subject","preferred_username":"mismatch","nickname":"Wrong viewer"})
                }
                "Bearer profile-offline" | "Bearer fixture-access" => {
                    return Box::pin(std::future::ready(Ok(axum::http::Response::builder()
                        .status(StatusCode::SERVICE_UNAVAILABLE)
                        .body(Vec::new())
                        .unwrap())));
                }
                token => panic!("unexpected UserInfo fixture token {token}"),
            },
            path => panic!("unexpected endpoint {path}"),
        };
        Box::pin(std::future::ready(Ok(axum::http::Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .body(response.to_string().into_bytes())
            .unwrap())))
    }))
}

#[tokio::test]
async fn oidc_routes_use_discovery_pkce_browser_binding_and_verified_id_tokens() {
    let p = json!({"id":"work","name":"Work","issuer":ISSUER,"clientId":"lune","clientSecret":"fixture-secret","enabled":true,"enableRegistration":true});
    let state = state(&json!({"OIDCProviders":[p,{"enabled":false,"id":"off"}]})).await;
    let auth = Arc::new(Mutex::new(HashMap::new()));
    let app = router(Some(SITE.into()), provider_transport(auth.clone())).with_state(state.clone());
    assert_eq!(
        json_body(call(&app, "/api/auth/providers", &[], None).await).await,
        json!({"oidc":[{"id":"work","name":"Work"}],"telegram":false})
    );
    for code in [
        "wrong-nonce",
        "wrong-aud",
        "wrong-iss",
        "expired",
        "wrong-azp",
        "wrong-hash",
        "wrong-signature",
        "missing-id-token",
        "ok",
    ] {
        let start = call(
            &app,
            "/api/auth/oidc/login?provider=work",
            &[("x-forwarded-host", "untrusted.example")],
            None,
        )
        .await;
        let flow_cookie = cookie(&start);
        let url = Url::parse(location(&start)).unwrap();
        assert_eq!(
            url.as_str().split('?').next(),
            Some("https://id.example/authorize")
        );
        let params: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            params["redirect_uri"],
            format!("{SITE}/api/auth/oidc/callback/work")
        );
        assert_eq!(params["scope"], "openid profile");
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["code_challenge_method"], "S256");
        let callback = format!(
            "/api/auth/oidc/callback/work?code={code}&state={}",
            params["state"]
        );
        *auth.lock().unwrap() = params;
        let no_cookie = call(&app, &callback, &[], None).await;
        assert!(location(&no_cookie).starts_with("/login?"));
        let wrong = call(
            &app,
            &callback,
            &[("cookie", &format!("{COOKIE}={}", random()))],
            None,
        )
        .await;
        assert!(location(&wrong).starts_with("/login?"));
        let result = call(&app, &callback, &[("cookie", flow_cookie)], None).await;
        if code == "ok" {
            assert_eq!(location(&result), "/");
            let mut h = HeaderMap::new();
            h.insert(header::COOKIE, cookie(&result).parse().unwrap());
            assert_eq!(
                account::authenticate(&state, &h).await.unwrap().role,
                "user"
            );
        } else {
            assert!(!result.headers().contains_key(header::SET_COOKIE), "{code}");
            assert!(location(&result).starts_with("/login?"), "{code}");
        }
        assert!(
            location(&call(&app, &callback, &[("cookie", flow_cookie)], None).await)
                .starts_with("/login?")
        );
    }
    assert_eq!(session::Entity::find().count(&state.db).await.unwrap(), 1);
}

async fn complete_profile_login(
    app: &Router,
    auth: &Mutex<HashMap<String, String>>,
    code: &str,
    scope: &str,
) -> Response {
    let start = call(app, "/api/auth/oidc/login?provider=work", &[], None).await;
    let params: HashMap<_, _> = Url::parse(location(&start))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(params["scope"], scope);
    let path = format!(
        "/api/auth/oidc/callback/work?code={code}&state={}",
        params["state"]
    );
    *auth.lock().unwrap() = params;
    call(app, &path, &[("cookie", cookie(&start))], None).await
}

#[tokio::test]
async fn github_login_uses_pkce_and_keeps_the_account_when_the_login_name_changes() {
    let state = state(&json!({"OIDCProviders":[{
        "id":"github", "protocol":"github", "issuer":github::ISSUER, "clientId":"lune",
        "clientSecret":"fixture-only", "enabled":true, "enableRegistration":true,
    }]}))
    .await;
    let authorization = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let expected = authorization.clone();
    let transport = oidc::Transport(Box::new(move |req| {
        let url = req.uri().to_string();
        let value = match url.as_str() {
            "https://github.com/login/oauth/access_token" => {
                let form: HashMap<_, _> = url::form_urlencoded::parse(req.body()).collect();
                let expected = expected.lock().unwrap();
                assert_eq!(form["redirect_uri"], expected["redirect_uri"]);
                assert_eq!(form["client_id"], expected["client_id"]);
                assert_eq!(form["client_secret"], "fixture-only");
                assert_eq!(
                    URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())),
                    expected["code_challenge"]
                );
                json!({"access_token":form["code"], "token_type":"bearer"})
            }
            "https://api.github.com/user" => {
                let login = req.headers()[header::AUTHORIZATION]
                    .to_str()
                    .unwrap()
                    .strip_prefix("Bearer ")
                    .unwrap();
                json!({"id":42, "login":login, "name":"Fixture user"})
            }
            _ => panic!("unexpected GitHub fixture endpoint {url}"),
        };
        Box::pin(std::future::ready(Ok(axum::http::Response::new(
            value.to_string().into_bytes(),
        ))))
    }));
    let app =
        router_with_policy(Some(SITE.into()), transport, None, false).with_state(state.clone());
    for name in ["fixturefirst", "fixturerenamed"] {
        let start = call(&app, "/api/auth/oidc/login?provider=github", &[], None).await;
        let url = Url::parse(location(&start)).unwrap();
        assert_eq!(url.path(), "/login/oauth/authorize");
        let params: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(
            params["redirect_uri"],
            format!("{SITE}/api/auth/oidc/callback/github")
        );
        let path = format!(
            "/api/auth/oidc/callback/github?code={name}&state={}",
            params["state"]
        );
        *authorization.lock().unwrap() = params;
        let response = call(&app, &path, &[("cookie", cookie(&start))], None).await;
        assert_eq!(location(&response), "/");
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie(&response).parse().unwrap());
        let user = account::authenticate(&state, &headers).await.unwrap();
        assert_eq!(user.role, "user");
        let row = viewer::Entity::find_by_id(user.username)
            .one(&state.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.login_name(), "fixturefirst");
    }
    assert_eq!(viewer::Entity::find().count(&state.db).await.unwrap(), 1);
}

#[tokio::test]
async fn oidc_profile_claims_supplement_login_and_owner_name_conflicts_remain_separate() {
    let mut state = state(
        &json!({"OIDCProviders":[{"id":"work","issuer":ISSUER,"clientId":"lune",
        "clientSecret":"fixture-only","enabled":true,"enableRegistration":true}]}),
    )
    .await;
    state.owner = "czyt".into();
    let owner_secret = random();
    let hash = account::hash_secret(owner_secret.clone()).await.unwrap();
    account::create_fixture(&state.db, "czyt", hash)
        .await
        .unwrap();
    let auth = Arc::new(Mutex::new(HashMap::new()));
    let oidc =
        router(Some(SITE.into()), provider_transport(auth.clone())).with_state(state.clone());
    let app = crate::app(state.clone());
    for (code, alias, nickname, conflict) in [
        ("profile-match", Some("stellar"), "Stella", false),
        ("profile-conflict", None, "Separate viewer", true),
        ("profile-mismatch", None, "Signed profile", false),
        ("profile-offline", None, "Signed profile", false),
    ] {
        let response = complete_profile_login(&oidc, &auth, code, "openid profile").await;
        assert_eq!(
            location(&response),
            if conflict {
                "/play-stats?section=account&account=username"
            } else {
                "/"
            }
        );
        let user_cookie = cookie(&response);
        let session =
            json_body(call(&app, "/api/session", &[("cookie", user_cookie)], None).await).await;
        let id = identity::identifier(&json!(["oidc", ISSUER, code]));
        assert_eq!(session["username"], id);
        assert_eq!(session["role"], "user");
        let profile =
            json_body(call(&app, "/api/user/profile", &[("cookie", user_cookie)], None).await)
                .await;
        assert_eq!(profile["loginName"], alias.unwrap_or(&id));
        assert_eq!(profile["nickname"], nickname);
        assert_eq!(profile["providerNameConflict"], conflict);
        assert_eq!(profile["canRename"], true);
        let suggestions = profile["usernameSuggestions"].as_array().unwrap();
        assert_eq!(suggestions.len(), if conflict { 3 } else { 0 });
        for suggestion in suggestions {
            let suggestion = suggestion.as_str().unwrap();
            assert!(
                suggestion
                    .split('_')
                    .all(|part| part.bytes().all(|b| b.is_ascii_lowercase()))
            );
            assert!(
                account::login_name::lookup(&state.db, suggestion)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
    let owner = call(
        &app,
        "/api/login",
        &[],
        Some(json!({"username":"czyt","password":owner_secret})),
    )
    .await;
    let session =
        json_body(call(&app, "/api/session", &[("cookie", cookie(&owner))], None).await).await;
    assert_eq!(
        session,
        json!({"username":"czyt","admin":true,"role":"owner"})
    );
    let repeat = complete_profile_login(&oidc, &auth, "profile-conflict", "openid profile").await;
    assert_eq!(location(&repeat), "/");

    let minimal = router(
        Some(SITE.into()),
        provider_with_scopes(auth.clone(), &["openid"]),
    )
    .with_state(state.clone());
    let response = complete_profile_login(&minimal, &auth, "ok", "openid").await;
    let minimal_profile = json_body(
        call(
            &app,
            "/api/user/profile",
            &[("cookie", cookie(&response))],
            None,
        )
        .await,
    )
    .await;
    assert_eq!(minimal_profile["loginName"], "owner");
}

#[tokio::test]
async fn legacy_callback_rejects_mode_mixup_and_rechecks_registration_policy() {
    let mut cfg = json!({"OIDCAuthConfig":{"issuer":ISSUER,"clientId":"lune","clientSecret":"fixture-secret","enabled":true,"enableRegistration":true},"UserConfig":{"RequireInviteCode":true}});
    let state = state(&cfg).await;
    let auth = Arc::new(Mutex::new(HashMap::new()));
    let app = router(Some(SITE.into()), provider_transport(auth.clone())).with_state(state.clone());
    for attempt in ["wrong_path", "invited_only", "disabled", "allowed"] {
        cfg["OIDCAuthConfig"]["enabled"] = true.into();
        cfg["UserConfig"]["RequireInviteCode"] = (attempt == "invited_only").into();
        storage::save_config(&state.db, &cfg).await.unwrap();
        let start = call(&app, "/api/auth/oidc/login", &[], None).await;
        let params: HashMap<_, _> = Url::parse(location(&start))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(
            params["redirect_uri"],
            format!("{SITE}/api/auth/oidc/callback")
        );
        let suffix = if attempt == "wrong_path" { "/oidc" } else { "" };
        let path = format!(
            "/api/auth/oidc/callback{suffix}?code=ok&state={}",
            params["state"]
        );
        *auth.lock().unwrap() = params;
        if attempt == "disabled" {
            cfg["OIDCAuthConfig"]["enabled"] = false.into();
            storage::save_config(&state.db, &cfg).await.unwrap();
        }
        let r = call(&app, &path, &[("cookie", cookie(&start))], None).await;
        assert_eq!(
            r.headers().contains_key(header::SET_COOKIE),
            attempt == "allowed",
            "{attempt}"
        );
        assert_eq!(location(&r) == "/", attempt == "allowed", "{attempt}");
    }
    assert_eq!(viewer::Entity::find().count(&state.db).await.unwrap(), 1);
}

#[tokio::test]
async fn only_usable_discovered_providers_are_advertised() {
    let cfg = json!({"OIDCAuthConfig":{"issuer":ISSUER,"clientId":"lune","enabled":true}});
    let state = state(&cfg).await;
    let empty = json!({"oidc":[],"telegram":false});
    assert_eq!(
        json_body(
            call(
                &router(None, no_oidc()).with_state(state.clone()),
                "/api/auth/providers",
                &[],
                None
            )
            .await
        )
        .await,
        empty
    );
    for (key, value) in [
        ("code_challenge_methods_supported", json!(["plain"])),
        ("token_endpoint", json!("http://id.example/token")),
        ("id_token_signing_alg_values_supported", json!(["none"])),
        ("issuer", json!("https://other.example")),
        ("response_types_supported", json!(["id_token"])),
    ] {
        let mut metadata = json!({"issuer":ISSUER,"authorization_endpoint":"https://id.example/authorize","token_endpoint":"https://id.example/token","jwks_uri":"https://id.example/keys","response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["EdDSA"]});
        metadata[key] = value;
        let keys = json!({"keys":[signing_key().as_verification_key()]});
        let transport = oidc::Transport(Box::new(move |r| {
            let body = if r.uri().path() == "/keys" {
                &keys
            } else {
                &metadata
            };
            Box::pin(std::future::ready(Ok(axum::http::Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.to_string().into_bytes())
                .unwrap())))
        }));
        let app = router(Some(SITE.into()), transport).with_state(state.clone());
        assert_eq!(
            json_body(call(&app, "/api/auth/providers", &[], None).await).await,
            empty,
            "{key}"
        );
    }
}

#[tokio::test]
async fn telegram_requires_authenticated_private_sender_and_one_browser_redemption() {
    let secret = random();
    let tg = json!({"enabled":true,"botToken":format!("123456:{}",random()),"webhookSecret":secret,"botUsername":"LuneTestBot","autoRegister":true});
    let state=state(&json!({"TelegramAuthConfig":tg,"TrustedNetworkConfig":{"enabled":true,"trustedIPs":["127.0.0.1"]}})).await;
    let app = router(Some(SITE.into()), no_oidc()).with_state(state.clone());
    assert_eq!(
        json_body(call(&app, "/api/auth/providers", &[], None).await).await,
        json!({"oidc":[],"telegram":true})
    );
    let start = call(&app, "/api/telegram/login", &[], None).await;
    let challenge = location(&start)
        .strip_prefix("https://t.me/LuneTestBot?start=")
        .unwrap();
    let flow = cookie(&start);
    let update = json!({"message":{"text":format!("/start {challenge}"),"chat":{"id":42,"type":"private"},"from":{"id":42,"username":"owner","is_bot":false}}});
    let webhook = "/api/telegram/webhook";
    let authenticated = [("x-telegram-bot-api-secret-token", secret.as_str())];
    assert_eq!(
        call(
            &app,
            webhook,
            &[("x-forwarded-for", "127.0.0.1")],
            Some(update.clone())
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    for (field, val) in [
        ("/message/chat/type", "group".into()),
        ("/message/from/is_bot", true.into()),
        ("/message/chat/id", 43.into()),
    ] {
        let mut ignored = update.clone();
        *ignored.pointer_mut(field).unwrap() = val;
        assert_eq!(
            json_body(call(&app, webhook, &authenticated, Some(ignored)).await).await,
            json!({"ok":true})
        );
    }
    let msg = json_body(call(&app, webhook, &authenticated, Some(update.clone())).await).await;
    assert_eq!(msg["chat_id"], 42);
    assert_eq!(msg["method"], "sendMessage");
    let magic = msg["text"]
        .as_str()
        .unwrap()
        .split("https://lune.example/login#telegram=")
        .nth(1)
        .unwrap();
    assert_ne!(magic, challenge);
    assert_eq!(
        json_body(call(&app, webhook, &authenticated, Some(update)).await).await,
        json!({"ok":true})
    );
    let verify = "/api/telegram/verify";
    let body = || Some(json!({"token":magic}));
    assert_eq!(
        call(&app, verify, &[], body()).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &app,
            verify,
            &[("cookie", flow)],
            Some(json!({"token":challenge}))
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let headers = [("cookie", flow)];
    let (a, b) = tokio::join!(
        call(&app, verify, &headers, body()),
        call(&app, verify, &headers, body())
    );
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 401]);
    assert_eq!(session::Entity::find().count(&state.db).await.unwrap(), 1);
}

#[test]
fn expired_state_cannot_be_consumed() {
    let store = Pending::default();
    store
        .0
        .lock()
        .unwrap()
        .insert("old".into(), (Instant::now() - Duration::from_secs(1), ()));
    assert!(store.take("old").is_err());
}

#[tokio::test]
async fn provider_session_can_set_a_local_secret_once_and_keep_its_binding() {
    let state = state(&json!({})).await;
    let id = ["oidc", ISSUER, "profile-fixture"];
    let first = identity::sign_in(&state, &Default::default(), id, None, |_| Ok(true))
        .await
        .unwrap()
        .response;
    let app = crate::app(state.clone());
    let auth = [("cookie", cookie(&first))];
    let path = "/api/user/profile";
    let change = "/api/change-password";
    let profile = json_body(call(&app, path, &auth, None).await).await;
    assert_eq!(profile["canSetPassword"], true);
    let name = profile["username"].as_str().unwrap();
    // Previously issued cookies still work, but do not carry proof of provider authentication.
    let old = format!(
        "user_auth={}",
        account::issue(&state.db, name).await.unwrap()
    );
    let legacy = [("cookie", old.as_str())];
    assert_eq!(
        json_body(call(&app, path, &legacy, None).await).await["reconnectProvider"],
        true
    );
    let local_secret = random();
    let first_change = json!({"newPassword":local_secret});
    assert_eq!(
        call(&app, change, &legacy, Some(first_change.clone()))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    // Two concurrent first-set requests cannot both receive a successful acknowledgement.
    let (left, right) = tokio::join!(
        call(&app, change, &auth, Some(first_change.clone())),
        call(&app, change, &auth, Some(first_change.clone()))
    );
    assert_eq!(
        usize::from(left.status().is_success()) + usize::from(right.status().is_success()),
        1
    );
    assert_eq!(
        call(&app, path, &auth, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let login = call(
        &app,
        "/api/login",
        &[],
        Some(json!({"username":name,"password":local_secret})),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let again = identity::sign_in(&state, &Default::default(), id, None, |_| Ok(false))
        .await
        .unwrap()
        .response;
    let fresh = [("cookie", cookie(&again))];
    let profile = json_body(call(&app, path, &fresh, None).await).await;
    assert_eq!(profile["canSetPassword"], false);
    assert_eq!(profile["username"], name);
    assert_eq!(
        call(&app, change, &fresh, Some(first_change))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &app,
            change,
            &fresh,
            Some(json!({"currentPassword":local_secret,"newPassword":random()}))
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(&app, path, &[("cookie", cookie(&login))], None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn local_bootstrap_never_delegates_owner_or_administrator_on_oidc_login() {
    let cfg = json!({"OIDCAuthConfig":{"issuer":ISSUER,"enabled":true,"clientId":"lune","enableRegistration":true}});
    let mut fresh = state(&cfg).await;
    fresh.owner = "admin".into();
    let recovery = random();
    account::initialize(&fresh, &recovery).await.unwrap();
    account::initialize(&fresh, &recovery).await.unwrap();
    let local = Default::default();
    let (a, b) = tokio::join!(
        identity::sign_in(&fresh, &local, ["oidc", ISSUER, "alpha"], None, |_| Ok(
            true
        )),
        identity::sign_in(&fresh, &local, ["oidc", ISSUER, "beta"], None, |_| Ok(true))
    );
    let mut roles = Vec::new();
    for response in [a.unwrap(), b.unwrap()] {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, cookie(&response.response).parse().unwrap());
        let u = account::authenticate(&fresh, &h).await.unwrap();
        assert_ne!(u.username, "admin");
        roles.push(u.role);
    }
    roles.sort();
    assert_eq!(roles, ["user", "user"]);
    let mut upgraded = state(&cfg).await;
    upgraded.owner = "admin".into();
    account::create_fixture(
        &upgraded.db,
        "admin",
        account::hash_secret(recovery.clone()).await.unwrap(),
    )
    .await
    .unwrap();
    account::initialize(&upgraded, &recovery).await.unwrap();
    let r = identity::sign_in(
        &upgraded,
        &Default::default(),
        ["oidc", ISSUER, "admin"],
        None,
        |_| Ok(true),
    )
    .await
    .unwrap()
    .response;
    let mut h = HeaderMap::new();
    h.insert(header::COOKIE, cookie(&r).parse().unwrap());
    assert_eq!(
        account::authenticate(&upgraded, &h).await.unwrap().role,
        "user"
    );
}

#[tokio::test]
async fn trusted_oidc_setup_can_save_a_local_secret_when_creating_the_owner() {
    let cfg = json!({"OIDCProviders":[{"id":"work","issuer":ISSUER,"clientId":"lune","clientSecret":"fixture","enabled":true,"enableRegistration":true} ]});
    let state = state(&cfg).await;
    storage::save_setting(
        &state.db,
        "owner_deployment",
        &json!({"username":"owner","pendingOidc":true}),
    )
    .await
    .unwrap();
    let auth = Arc::new(Mutex::new(HashMap::new()));
    let oauth = router_with_policy(
        Some(SITE.into()),
        provider_with_scopes(auth.clone(), &["openid", "profile", "groups"]),
        Some(bootstrap::Authority::test_group("work", "ADMIN")),
        true,
    )
    .with_state(state.clone());
    let member = complete_profile_login(&oauth, &auth, "setup-member", "openid groups").await;
    assert_eq!(location(&member), "/login?federation=denied");
    assert!(!member.headers().contains_key(header::SET_COOKIE));
    let proof = complete_profile_login(&oauth, &auth, "setup-owner", "openid groups").await;
    assert_eq!(location(&proof), "/login?setup=oidc");
    assert_eq!(viewer::Entity::find().count(&state.db).await.unwrap(), 0);
    assert_eq!(session::Entity::find().count(&state.db).await.unwrap(), 0);
    let cookies = proof
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap())
        .collect::<Vec<_>>()
        .join("; ");
    let status =
        json_body(call(&oauth, "/api/auth/providers", &[("cookie", &cookies)], None).await).await;
    assert_eq!(status["setupUsername"], "owner");

    let secret = random();
    let credentials = json!({"password":secret,"confirmPassword":secret});
    let setup_path = "/api/auth/oidc/setup";
    let headers = [("cookie", cookies.as_str()), ("origin", SITE)];
    let wrong = call(
        &oauth,
        setup_path,
        &headers,
        Some(json!({"password":"short","confirmPassword":"short"})),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);
    let first = call(&oauth, setup_path, &headers, Some(credentials.clone())).await;
    assert_eq!(first.status(), StatusCode::OK);
    let duplicate = call(&oauth, setup_path, &headers, Some(credentials)).await;
    assert_eq!(duplicate.status(), StatusCode::UNAUTHORIZED);
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, cookie(&first).parse().unwrap());
    assert_eq!(
        account::authenticate(&state, &headers).await.unwrap().role,
        "owner"
    );
    let owner = viewer::Entity::find_by_id("owner")
        .one(&state.db)
        .await
        .unwrap()
        .unwrap();
    assert!(account::verify(secret, owner.hash).await.unwrap());
    let return_login = complete_profile_login(&oauth, &auth, "ok", "openid profile").await;
    assert_eq!(location(&return_login), "/");
    headers.insert(header::COOKIE, cookie(&return_login).parse().unwrap());
    assert_eq!(
        account::authenticate(&state, &headers).await.unwrap().role,
        "owner"
    );
    let disabled = router_with_policy(
        Some(SITE.into()),
        provider_transport(auth.clone()),
        None,
        false,
    )
    .with_state(state.clone());
    let denied = complete_profile_login(&disabled, &auth, "ok", "openid profile").await;
    assert_eq!(location(&denied), "/login?federation=denied");
}

#[test]
fn backup_rejects_ambiguous_or_owner_bindings_and_keeps_local_recovery() {
    use storage::entities::entry;
    let value = json!(["oidc", ISSUER, "1234"]);
    let id = identity::identifier(&value);
    let legacy = entry::Model {
        username: id.clone(),
        kind: identity::KIND.into(),
        key: "subject".into(),
        value: value.clone(),
    };
    let explicit = entry::Model {
        username: "local".into(),
        key: id.clone(),
        ..legacy.clone()
    };
    let local = entry::Model {
        key: account::credentials::LOCAL.into(),
        value: true.into(),
        ..legacy.clone()
    };
    assert!(validate_backup(&[legacy.clone(), local], "old_owner", "new_owner").is_ok());
    assert!(validate_backup(std::slice::from_ref(&explicit), "old_owner", "new_owner").is_ok());
    assert!(validate_backup(&[legacy, explicit.clone()], "old_owner", "new_owner").is_err());
    for name in ["new_owner", "old_owner"] {
        assert!(
            validate_backup(
                &[entry::Model {
                    username: name.into(),
                    ..explicit.clone()
                }],
                "old_owner",
                "new_owner"
            )
            .is_err()
        );
    }
    assert!(
        validate_backup(
            &[entry::Model {
                key: "subject".into(),
                ..explicit
            }],
            "old_owner",
            "new_owner"
        )
        .is_err()
    );
}

#[tokio::test]
async fn binding_requires_original_local_session_and_survives_a_closed_registration_policy() {
    let cfg = json!({"OIDCAuthConfig":{"enabled":true,"issuer":ISSUER,"clientId":"lune","clientSecret":"fixture"}});
    let state = state(&cfg).await;
    let auth = Arc::new(Mutex::new(HashMap::new()));
    let app = router(Some(SITE.into()), provider_transport(auth.clone())).with_state(state.clone());
    let mut sessions = Vec::new();
    for name in ["alice", "bob", "owner"] {
        account::create_fixture(&state.db, name, "local fixture".into())
            .await
            .unwrap();
        sessions.push(format!(
            "user_auth={}",
            account::issue(&state.db, name).await.unwrap()
        ));
    }
    let disconnected = router(Some(SITE.into()), no_oidc()).with_state(state.clone());
    let listed = call(
        &disconnected,
        "/api/auth/oidc/bindings",
        &[
            ("cookie", &sessions[0]),
            ("x-lune-account", &account::digest("alice")),
        ],
        None,
    )
    .await;
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(
        json_body(listed).await,
        json!({"bindings":[], "providers":[{"id":"oidc","name":"oidc"}], "siteReady":true, "localSession":true, "allowed":true})
    );
    let begin = "/api/auth/oidc/bind";
    let body = || Some(json!({"provider":"oidc"}));
    for (i, name, origin) in [
        (0, "alice", "https://other.example"),
        (0, "bob", SITE),
        (2, "owner", SITE),
    ] {
        let resp = call(
            &app,
            begin,
            &[
                ("cookie", &sessions[i]),
                ("origin", origin),
                ("x-lune-account", &account::digest(name)),
            ],
            body(),
        )
        .await;
        assert!(!resp.status().is_success());
    }
    for (who, callback_as, expected) in [(0, 1, false), (0, 0, true), (1, 1, false), (0, 0, true)] {
        let name = ["alice", "bob"][who];
        let headers = [
            ("cookie", sessions[who].as_str()),
            ("origin", SITE),
            ("x-lune-account", &account::digest(name)),
        ];
        let start = call(&app, begin, &headers, body()).await;
        assert_eq!(start.status(), 200);
        let browser = cookie(&start).to_owned();
        let url = Url::parse(json_body(start).await["url"].as_str().unwrap()).unwrap();
        let params: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["prompt"], "select_account");
        let path = format!("/api/auth/oidc/callback?code=ok&state={}", params["state"]);
        *auth.lock().unwrap() = params;
        let cookies = format!("{browser}; {}", sessions[callback_as]);
        let resp = call(&app, &path, &[("cookie", &cookies)], None).await;
        assert!(location(&resp).ends_with(if expected {
            "oidc=linked"
        } else {
            "oidc=failed"
        }));
        assert!(!resp.headers().contains_key(header::SET_COOKIE));
        let replay = call(&app, &path, &[("cookie", &cookies)], None).await;
        assert!(location(&replay).contains("failed"));
    }
    let resp = identity::sign_in(
        &state,
        &Default::default(),
        ["oidc", ISSUER, "owner"],
        None,
        |_| Ok(false),
    )
    .await
    .unwrap()
    .response;
    let mut h = HeaderMap::new();
    h.insert(header::COOKIE, cookie(&resp).parse().unwrap());
    let user = account::authenticate(&state, &h).await.unwrap();
    assert_eq!(user.username, "alice");
    assert!(
        !account::credentials::can_initialize(&state.db, &user, &h)
            .await
            .unwrap()
    );
    let id = identity::identifier(&json!(["oidc", ISSUER, "owner"]));
    let headers = [
        ("cookie", sessions[0].as_str()),
        ("origin", SITE),
        ("x-lune-account", &account::digest("alice")),
    ];
    assert_eq!(
        call(
            &app,
            "/api/auth/oidc/unbind",
            &headers,
            Some(json!({"id":id}))
        )
        .await
        .status(),
        200
    );
    assert!(account::authenticate(&state, &h).await.is_err());
    assert!(
        identity::sign_in(
            &state,
            &Default::default(),
            ["oidc", ISSUER, "owner"],
            None,
            |_| Ok(false)
        )
        .await
        .is_err()
    );
}
