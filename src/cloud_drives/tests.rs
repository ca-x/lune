//! Local upstreams for the actual LUNE HTTP routes. The browser entry point is test-only.
use super::*;
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::{Request as HttpRequest, header},
    middleware::{self, Next},
    response::IntoResponse,
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle};
use tower::ServiceExt;
use url::Url;

const OWNER: &str = "cloudowner";
const MEMBER: &str = "cloudmember";
const LOGIN_SECRET: &str = "fixture-login-2026";
const INVALID: &str = "00000000000000000000000000000001";
const SLOW: &str = "00000000000000000000000000000002";
const REMOVED: &str = "00000000000000000000000000000003";

#[derive(Default)]
struct ProbeGate {
    started: Notify,
    release: Notify,
}

#[derive(Clone)]
struct Fixture {
    origin: Url,
    bytes: Bytes,
    root_calls: Arc<AtomicUsize>,
    removed_probe: Arc<ProbeGate>,
}

async fn upstream_fixture(State(fixture): State<Fixture>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let input = to_bytes(body, 16_384).await.unwrap();
    let method = parts.method;
    let headers = parts.headers;
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(!headers.contains_key(header::COOKIE));
    assert!(!headers.contains_key("x-fixture-browser-only"));
    let query: HashMap<_, _> =
        url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes()).collect();
    let before = |data: Value| Json(data).into_response();
    let pan = |data: Value| before(json!({"code":0,"data":data}));
    match (method, parts.uri.path()) {
        (Method::POST, "/dropbox/oauth2/token") => {
            assert!(auth.is_empty());
            let values: HashMap<_, _> = url::form_urlencoded::parse(&input).collect();
            assert_eq!(values["client_id"], "fixture_app");
            let code = if values["grant_type"] == "authorization_code" {
                assert_eq!(values["code_verifier"].len(), 43);
                assert!(!values.contains_key("client_secret"));
                values["code"].as_ref()
            } else {
                assert_eq!(values["grant_type"], "refresh_token");
                values["refresh_token"].strip_prefix("refresh-").unwrap()
            };
            if !matches!(code, "dropbox-first" | "dropbox-second") {
                return StatusCode::BAD_REQUEST.into_response();
            }
            before(
                json!({"access_token": format!("access-{code}"),"refresh_token":format!("refresh-{code}"),"expires_in": 14400}),
            )
        }
        (Method::POST, "/dropbox/2/files/list_folder") => {
            let suffix = auth.strip_prefix("Bearer access-dropbox-").unwrap();
            let data: Value = serde_json::from_slice(&input).unwrap();
            assert_eq!(data["limit"], 100);
            assert_eq!(data["recursive"], false);
            match data["path"].as_str().unwrap() {
                "" => {
                    fixture.root_calls.fetch_add(1, Ordering::SeqCst);
                    before(
                        json!({"entries":[{".tag":"folder","name":format!("Dropbox {suffix} folder"),"id":"id:folder"},
                        {".tag":"file","name":"Notes.txt","id":"id:notes","size":8}],"cursor":format!("root-{suffix}-next"),"has_more":true}),
                    )
                }
                "id:folder" => before(
                    json!({"entries":[{".tag":"file","name":format!("Dropbox {suffix}.webm"),"id":"id:video","size":fixture.bytes.len()}],"cursor":"folder-finished","has_more":false}),
                ),
                _ => StatusCode::CONFLICT.into_response(),
            }
        }
        (Method::POST, "/dropbox/2/files/list_folder/continue") => {
            let suffix = auth.strip_prefix("Bearer access-dropbox-").unwrap();
            let data: Value = serde_json::from_slice(&input).unwrap();
            assert_eq!(data["cursor"], format!("root-{suffix}-next"));
            before(
                json!({"entries":[{".tag":"folder","name":"More videos","id":"id:folder_more"}],"cursor":"end","has_more":false}),
            )
        }
        (Method::GET, "/dropbox-content/2/files/download") => {
            assert!(auth.starts_with("Bearer access-dropbox-"));
            let args: Value =
                serde_json::from_slice(headers["Dropbox-API-Arg"].as_bytes()).unwrap();
            assert_eq!(args["path"], "id:video");
            media(&headers, &fixture.bytes)
        }
        (Method::POST, "/pan123/api/v1/access_token") => {
            assert!(auth.is_empty());
            assert_eq!(headers["Platform"], "open_platform");
            let data: Value = serde_json::from_slice(&input).unwrap();
            if data["clientID"] != "fixture-client" || data["clientSecret"] == "bad-secret" {
                return before(json!({"code": 401, "message":"rejected"}));
            }
            pan(json!({"accessToken":format!("pan-{}",data["clientSecret"].as_str().unwrap())}))
        }
        (Method::GET, "/pan123/api/v2/file/list") => {
            assert_eq!(headers["Platform"], "open_platform");
            assert_eq!(query["trashed"], "0");
            assert_eq!(query["limit"], "100");
            let suffix = auth.strip_prefix("Bearer pan-").unwrap();
            match query["parentFileId"].as_ref() {
                "0" => {
                    fixture.root_calls.fetch_add(1, Ordering::SeqCst);
                    match suffix {
                        "slow-root" => tokio::time::sleep(Duration::from_secs(8)).await,
                        "removed-root" => {
                            fixture.removed_probe.started.notify_one();
                            fixture.removed_probe.release.notified().await;
                        }
                        "bad-root" => return StatusCode::FORBIDDEN.into_response(),
                        _ => (),
                    }
                    pan(
                        json!({"fileList":[{"fileId":101,"filename":"123 videos folder","type":1,"trashed":0}],"lastFileId":-1}),
                    )
                }
                "101" => pan(
                    json!({"fileList":[{"fileId":201,"filename":"123 fixture.webm","type":0,"size":fixture.bytes.len(),"trashed":0}],"lastFileId":-1}),
                ),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
        (Method::GET, "/pan123/api/v1/file/download_info") => {
            assert_eq!(headers["Platform"], "open_platform");
            assert_eq!(query["fileId"], "201");
            if auth == "Bearer pan-denied-media" {
                // An address on the fixture listener that the media policy must still reject.
                return pan(json!({"downloadUrl":fixture.origin.join("/untrusted").unwrap()}));
            }
            assert!(auth.starts_with("Bearer pan-"));
            let signature = if auth == "Bearer pan-expired-link" {
                "expired"
            } else {
                "fixture"
            };
            let url = fixture
                .origin
                .join(&format!("/pan-media?signature={signature}"))
                .unwrap();
            pan(json!({"downloadUrl":url}))
        }
        (Method::GET, "/pan-media") => {
            assert!(auth.is_empty());
            assert!(!headers.contains_key("Platform"));
            if query["signature"] == "expired" {
                return StatusCode::FORBIDDEN.into_response();
            }
            assert_eq!(query["signature"], "fixture");
            media(&headers, &fixture.bytes)
        }
        (_, "/untrusted") => panic!("untrusted destination was requested"),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn media(headers: &HeaderMap, bytes: &Bytes) -> Response {
    assert_eq!(headers[header::ACCEPT_ENCODING], "identity");
    let marker = "\"local-fixture-v1\"";
    let mut out = Response::builder()
        .header(header::CONTENT_TYPE, "video/webm")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, marker);
    if let Some(range) = headers.get(header::RANGE)
        && headers
            .get(header::IF_RANGE)
            .is_none_or(|value| value == marker)
    {
        let value = range.to_str().unwrap().strip_prefix("bytes=").unwrap();
        let (first, last) = value.split_once('-').unwrap();
        let (start, end) = if first.is_empty() {
            (
                bytes.len().saturating_sub(last.parse().unwrap()),
                bytes.len() - 1,
            )
        } else {
            let start: usize = first.parse().unwrap();
            let end = last
                .parse::<usize>()
                .unwrap_or(bytes.len() - 1)
                .min(bytes.len() - 1);
            (start, end)
        };
        if start > end {
            return out
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{}", bytes.len()))
                .header(header::CONTENT_LENGTH, 0)
                .body(Body::empty())
                .unwrap();
        }
        return out
            .status(StatusCode::PARTIAL_CONTENT)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{}", bytes.len()),
            )
            .header(header::CONTENT_LENGTH, end - start + 1)
            .body(Body::from(bytes.slice(start..=end)))
            .unwrap();
    }
    out = out.header(header::CONTENT_LENGTH, bytes.len());
    out.body(Body::from(bytes.clone())).unwrap()
}

struct Server {
    router: Router,
    state: AppState,
    fixture: Fixture,
    upstream: JoinHandle<()>,
    _database_dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.upstream.abort();
    }
}

async fn server(bytes: Bytes) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fixture = Fixture {
        origin: Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap(),
        bytes,
        root_calls: Default::default(),
        removed_probe: Default::default(),
    };
    let upstream = Router::new()
        .fallback(upstream_fixture)
        .with_state(fixture.clone());
    let upstream = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let database_dir = tempfile::tempdir().unwrap();
    let database_url = format!(
        "sqlite://{}/lune.sqlite3?mode=rwc",
        database_dir.path().display()
    );
    let state = AppState {
        db: storage::connect(&database_url).await.unwrap(),
        owner: OWNER.into(),
        http: Default::default(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: plugins::Runtime::start().await.unwrap(),
    };
    storage::seed_config(&state.db, json!({"UserConfig":{"AllowRegister":true}}))
        .await
        .unwrap();
    account::initialize(&state, LOGIN_SECRET).await.unwrap();
    let origin = fixture.origin.clone();
    let router = crate::app(state.clone()).layer(middleware::from_fn(move |req, next: Next| {
        providers::FIXTURE.scope(origin.clone(), next.run(req))
    }));
    Server {
        router,
        state,
        fixture,
        upstream,
        _database_dir: database_dir,
    }
}

impl Server {
    async fn call(&self, req: HttpRequest<Body>) -> Response {
        self.router.clone().oneshot(req).await.unwrap()
    }
}

fn req(method: Method, uri: &str, cookie: &str, value: Option<Value>) -> HttpRequest<Body> {
    let mut builder = HttpRequest::builder().method(method).uri(uri);
    if !cookie.is_empty() {
        builder = builder.header(header::COOKIE, cookie);
    }
    if value.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder
        .body(value.map_or_else(Body::empty, |data| Body::from(data.to_string())))
        .unwrap()
}

fn library(user: &str, kind: &str, action: &str, params: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("expectedUser", user)
        .extend_pairs(params.iter().copied());
    format!("/api/file-library/{kind}/{action}?{}", query.finish())
}

async fn json_body(response: Response, status: StatusCode) -> Value {
    let actual = response.status();
    let body = to_bytes(response.into_body(), 32_768).await.unwrap();
    assert_eq!(actual, status, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

async fn login(server: &Server, user: &str, register: bool) -> String {
    let uri = if register {
        "/api/register"
    } else {
        "/api/login"
    };
    let auth =
        json!({ "username": user, "password": LOGIN_SECRET, "confirmPassword": LOGIN_SECRET });
    let response = server.call(req(Method::POST, uri, "", Some(auth))).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}

async fn set_enabled(server: &Server, user: &str, cookie: &str, kind: &str, enabled: bool) {
    let mut request = req(
        Method::PUT,
        &format!("/api/plugins?expectedUser={user}"),
        cookie,
        Some(json!({"id":kind,"enabled":enabled})),
    );
    request
        .headers_mut()
        .insert("x-fixture-browser-only", "viewer header".parse().unwrap());
    assert_eq!(server.call(request).await.status(), StatusCode::OK);
}

async fn begin(server: &Server, cookie: &str, name: &str, id: Option<&str>) -> String {
    let mut data = json!({"name":name,"appKey":"fixture_app"});
    if let Some(id) = id {
        data["instance"] = json!(id);
    }
    let value = json_body(
        server
            .call(req(
                Method::POST,
                &library(OWNER, DROPBOX, "authorize", &[]),
                cookie,
                Some(data),
            ))
            .await,
        StatusCode::OK,
    )
    .await;
    let url = Url::parse(value["url"].as_str().unwrap()).unwrap();
    let args: HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://www.dropbox.com"
    );
    assert_eq!(args["token_access_type"], "offline");
    assert_eq!(args["code_challenge_method"], "S256");
    assert!(!args.contains_key("redirect_uri"));
    assert!(!args.contains_key("client_secret"));
    value["attempt"].as_str().unwrap().into()
}

async fn connect_dropbox(server: &Server, cookie: &str, name: &str, code: &str) -> String {
    let attempt = begin(server, cookie, name, None).await;
    let input = json!({"attempt":attempt,"code":code});
    let value = json_body(
        server
            .call(req(
                Method::POST,
                &library(OWNER, DROPBOX, "instances", &[]),
                cookie,
                Some(input),
            ))
            .await,
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(value.as_object().unwrap().len(), 2);
    value["id"].as_str().unwrap().into()
}

fn pan_settings(name: &str, secret: &str) -> Value {
    json!({"name":name,"clientId":"fixture-client","clientSecret":secret})
}

async fn connect_pan(
    server: &Server,
    cookie: &str,
    name: &str,
    secret: &str,
    expected: StatusCode,
) -> Value {
    json_body(
        server
            .call(req(
                Method::POST,
                &library(OWNER, PAN123, "instances", &[]),
                cookie,
                Some(pan_settings(name, secret)),
            ))
            .await,
        expected,
    )
    .await
}

async fn listed(server: &Server, cookie: &str, kind: &str, instance: &str, path: &str) -> Value {
    let uri = library(
        OWNER,
        kind,
        "list",
        &[("instance", instance), ("path", path)],
    );
    json_body(
        server.call(req(Method::GET, &uri, cookie, None)).await,
        StatusCode::OK,
    )
    .await
}

async fn connected(server: &Server, cookie: &str, kind: &str, available: bool) -> Value {
    let uri = library(
        OWNER,
        kind,
        "instances",
        &[("availableOnly", if available { "true" } else { "false" })],
    );
    json_body(
        server.call(req(Method::GET, &uri, cookie, None)).await,
        StatusCode::OK,
    )
    .await
}

async fn restore_pan_fixture(server: &Server, id: &str, name: &str, secret: &str) {
    let row = json!({"name":name,"revision":random_id(),"credentials":{"provider":"pan123","clientId":"fixture-client","clientSecret":secret}});
    assert!(valid_backup_entry(id, &row));
    storage::put(&server.state.db, OWNER, ENTRY_KIND, id, row)
        .await
        .unwrap();
}

#[tokio::test]
async fn real_routes_browse_and_seek_both_providers() {
    let bytes = Bytes::from_static(b"0123456789abcdefghijklmnopqrstuvwxyz");
    let server = server(bytes.clone()).await;
    let cookie = login(&server, OWNER, false).await;
    let member = login(&server, MEMBER, true).await;
    for kind in [DROPBOX, PAN123] {
        let uri = library(OWNER, kind, "instances", &[]);
        assert_eq!(
            server.call(req(Method::GET, &uri, "", None)).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            server
                .call(req(Method::GET, &uri, &cookie, None))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        set_enabled(&server, OWNER, &cookie, kind, true).await;
        set_enabled(&server, MEMBER, &member, kind, true).await;
    }
    let first = connect_dropbox(&server, &cookie, "Dropbox One", "dropbox-first").await;
    let second = connect_dropbox(&server, &cookie, "Dropbox Two", "dropbox-second").await;
    assert_ne!(first, second);
    assert_eq!(
        connected(&server, &cookie, DROPBOX, true).await,
        json!({"instances":[{"id":first,"name":"Dropbox One"},{"id":second,"name":"Dropbox Two"}]})
    );
    let attempt = begin(&server, &cookie, "Replacement", Some(&second)).await;
    let stale_attempt = begin(&server, &cookie, "Outdated draft", Some(&second)).await;
    let uri = library(MEMBER, DROPBOX, "instances", &[]);
    assert_eq!(
        server
            .call(req(
                Method::POST,
                &uri,
                &member,
                Some(json!({"attempt":attempt,"code":"dropbox-first"}))
            ))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let uri = library(OWNER, DROPBOX, &format!("instances/{second}"), &[]);
    assert_eq!(
        json_body(
            server
                .call(req(
                    Method::PUT,
                    &uri,
                    &cookie,
                    Some(json!({"attempt":attempt,"code":"dropbox-second"}))
                ))
                .await,
            StatusCode::OK
        )
        .await,
        json!({"id":second,"name":"Replacement"})
    );
    assert_eq!(
        server
            .call(req(
                Method::PUT,
                &uri,
                &cookie,
                Some(json!({"attempt":stale_attempt,"code":"dropbox-first"}))
            ))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let row = connect_pan(
        &server,
        &cookie,
        "My 123",
        "fixture-secret",
        StatusCode::CREATED,
    )
    .await;
    let pan_id = row["id"].as_str().unwrap();
    let rejected = connect_pan(
        &server,
        &cookie,
        "Bad 123",
        "bad-root",
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert!(!rejected.to_string().contains("bad-root"));
    assert_eq!(
        connected(&server, &cookie, PAN123, false).await,
        json!({"instances":[row]})
    );

    for (kind, instance) in [(DROPBOX, first.as_str()), (PAN123, pan_id)] {
        let root = listed(&server, &cookie, kind, instance, "").await;
        assert_eq!(root["items"].as_array().unwrap().len(), 1);
        let folder = root["items"][0]["id"].as_str().unwrap();
        let nested = listed(&server, &cookie, kind, instance, folder).await;
        let file = nested["items"][0]["id"].as_str().unwrap();
        let uri = library(
            OWNER,
            kind,
            "play",
            &[("instance", instance), ("path", file)],
        );
        assert_eq!(
            server
                .call(req(Method::GET, &uri, &member, None))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        let alien = library(
            MEMBER,
            kind,
            "play",
            &[("instance", instance), ("path", file)],
        );
        assert_eq!(
            server
                .call(req(Method::GET, &alien, &member, None))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let arbitrary = library(
            OWNER,
            kind,
            "play",
            &[
                ("instance", instance),
                ("path", "https://external.example/film.webm"),
            ],
        );
        assert_eq!(
            server
                .call(req(Method::GET, &arbitrary, &cookie, None))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let mut ranged = req(Method::GET, &uri, &cookie, None);
        ranged
            .headers_mut()
            .insert(header::RANGE, "bytes=4-8".parse().unwrap());
        ranged.headers_mut().insert(
            header::AUTHORIZATION,
            "Bearer browser-only".parse().unwrap(),
        );
        ranged
            .headers_mut()
            .insert("x-fixture-browser-only", "viewer header".parse().unwrap());
        let response = server.call(ranged).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CONTENT_RANGE],
            format!("bytes 4-8/{}", bytes.len())
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store, no-transform"
        );
        assert_eq!(response.headers()[header::CONTENT_TYPE], "video/webm");
        assert_eq!(
            to_bytes(response.into_body(), 512).await.unwrap(),
            bytes.slice(4..9)
        );
        let head = server.call(req(Method::HEAD, &uri, &cookie, None)).await;
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            bytes.len().to_string()
        );
        assert!(to_bytes(head.into_body(), 512).await.unwrap().is_empty());
        let mut impossible = req(Method::GET, &uri, &cookie, None);
        impossible
            .headers_mut()
            .insert(header::RANGE, "bytes=100-".parse().unwrap());
        assert_eq!(
            server.call(impossible).await.status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
        if kind == DROPBOX {
            let cross = library(
                OWNER,
                kind,
                "play",
                &[("instance", &second), ("path", file)],
            );
            assert_eq!(
                server
                    .call(req(Method::GET, &cross, &cookie, None))
                    .await
                    .status(),
                StatusCode::NOT_FOUND
            );
            let cursor = root["nextCursor"].as_str().unwrap();
            let next = library(
                OWNER,
                kind,
                "list",
                &[("instance", instance), ("cursor", cursor)],
            );
            assert_eq!(
                json_body(
                    server.call(req(Method::GET, &next, &cookie, None)).await,
                    StatusCode::OK
                )
                .await["items"][0]["name"],
                "More videos"
            );
            let invalid = library(
                OWNER,
                kind,
                "list",
                &[("instance", instance), ("path", folder), ("cursor", cursor)],
            );
            assert_eq!(
                server
                    .call(req(Method::GET, &invalid, &cookie, None))
                    .await
                    .status(),
                StatusCode::NOT_FOUND
            );
        }
    }
    let folder = listed(&server, &cookie, PAN123, pan_id, "").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let updated = library(OWNER, PAN123, &format!("instances/{pan_id}"), &[]);
    assert_eq!(
        json_body(
            server
                .call(req(
                    Method::PUT,
                    &updated,
                    &cookie,
                    Some(pan_settings("Changed", "denied-media"))
                ))
                .await,
            StatusCode::OK
        )
        .await,
        json!({"id":pan_id,"name":"Changed"})
    );
    let stale = library(
        OWNER,
        PAN123,
        "list",
        &[("instance", pan_id), ("path", &folder)],
    );
    assert_eq!(
        server
            .call(req(Method::GET, &stale, &cookie, None))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let folder = listed(&server, &cookie, PAN123, pan_id, "").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = listed(&server, &cookie, PAN123, pan_id, &folder).await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let denied = library(
        OWNER,
        PAN123,
        "play",
        &[("instance", pan_id), ("path", &file)],
    );
    assert_eq!(
        server
            .call(req(Method::GET, &denied, &cookie, None))
            .await
            .status(),
        StatusCode::BAD_GATEWAY
    );
    assert_eq!(
        server
            .call(req(Method::DELETE, &updated, &cookie, None))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        connected(&server, &cookie, PAN123, true).await,
        json!({"instances":[]})
    );
    set_enabled(&server, OWNER, &cookie, DROPBOX, false).await;
    let dir = library(OWNER, DROPBOX, "list", &[("instance", &first)]);
    assert_eq!(
        server
            .call(req(Method::GET, &dir, &cookie, None))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn discovery_uses_a_batch_deadline_and_skips_unavailable_connections() {
    let server = server(Bytes::from_static(b"fixture")).await;
    let cookie = login(&server, OWNER, false).await;
    set_enabled(&server, OWNER, &cookie, PAN123, true).await;
    let active = connect_pan(
        &server,
        &cookie,
        "Ready",
        "fixture-secret",
        StatusCode::CREATED,
    )
    .await;
    restore_pan_fixture(&server, INVALID, "Expired", "bad-root").await;
    restore_pan_fixture(&server, SLOW, "Slow", "slow-root").await;
    assert_eq!(
        connected(&server, &cookie, PAN123, false).await["instances"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let calls = server.fixture.root_calls.load(Ordering::SeqCst);
    let start = Instant::now();
    assert_eq!(
        connected(&server, &cookie, PAN123, true).await,
        json!({"instances":[active]})
    );
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(server.fixture.root_calls.load(Ordering::SeqCst), calls + 2);
}

#[tokio::test]
async fn discovery_discards_a_probe_that_finishes_after_disconnect() {
    let server = server(Bytes::from_static(b"fixture")).await;
    let cookie = login(&server, OWNER, false).await;
    set_enabled(&server, OWNER, &cookie, PAN123, true).await;
    restore_pan_fixture(&server, REMOVED, "Removed during probe", "removed-root").await;
    let probe_path = library(OWNER, PAN123, "instances", &[("availableOnly", "true")]);
    let instance_path = library(OWNER, PAN123, &format!("instances/{REMOVED}"), &[]);
    let gate = &server.fixture.removed_probe;
    let (listed, ()) = tokio::join!(
        server.call(req(Method::GET, &probe_path, &cookie, None)),
        async {
            tokio::time::timeout(AVAILABILITY_BUDGET, async {
                gate.started.notified().await;
                let response = server
                    .call(req(Method::DELETE, &instance_path, &cookie, None))
                    .await;
                assert_eq!(response.status(), StatusCode::NO_CONTENT);
                gate.release.notify_one();
            })
            .await
            .expect("disconnect must commit while the upstream probe is in flight");
        }
    );
    assert_eq!(
        json_body(listed, StatusCode::OK).await,
        json!({"instances":[]})
    );
}

#[tokio::test]
async fn discovery_keeps_a_connection_when_only_its_signed_media_url_is_rejected() {
    let server = server(Bytes::from_static(b"fixture")).await;
    let cookie = login(&server, OWNER, false).await;
    set_enabled(&server, OWNER, &cookie, PAN123, true).await;
    let connection = connect_pan(
        &server,
        &cookie,
        "Live directory",
        "expired-link",
        StatusCode::CREATED,
    )
    .await;
    let id = connection["id"].as_str().unwrap();
    let root = listed(&server, &cookie, PAN123, id, "").await;
    let folder = root["items"][0]["id"].as_str().unwrap();
    let contents = listed(&server, &cookie, PAN123, id, folder).await;
    let file = contents["items"][0]["id"].as_str().unwrap();
    let path = library(OWNER, PAN123, "play", &[("instance", id), ("path", file)]);
    let status = server
        .call(req(Method::GET, &path, &cookie, None))
        .await
        .status();
    assert_eq!(
        connected(&server, &cookie, PAN123, true).await,
        json!({"instances":[connection]})
    );
    assert_eq!(status, StatusCode::BAD_GATEWAY);
}

/// Keeps the actual LUNE application open for a local Chromium session.
#[tokio::test]
#[ignore = "starts an interactive local browser fixture"]
async fn serve_browser_fixture() {
    let media = std::env::var("LUNE_CLOUD_FIXTURE_VIDEO")
        .expect("set LUNE_CLOUD_FIXTURE_VIDEO to a WebM file");
    let server = server(Bytes::from(std::fs::read(media).unwrap())).await;
    if std::env::var_os("LUNE_CLOUD_FIXTURE_SEED").is_some() {
        let cookie = login(&server, OWNER, false).await;
        set_enabled(&server, OWNER, &cookie, DROPBOX, true).await;
        set_enabled(&server, OWNER, &cookie, PAN123, true).await;
        connect_dropbox(&server, &cookie, "Dropbox One", "dropbox-first").await;
        connect_dropbox(&server, &cookie, "Dropbox Two", "dropbox-second").await;
        restore_pan_fixture(&server, INVALID, "Expired 123", "bad-root").await;
    }
    let bind =
        std::env::var("LUNE_CLOUD_FIXTURE_BIND").unwrap_or_else(|_| "127.0.0.1:18732".into());
    let listener = TcpListener::bind(bind).await.unwrap();
    eprintln!(
        "LUNE browser fixture at http://{}",
        listener.local_addr().unwrap()
    );
    axum::serve(listener, server.router.clone()).await.unwrap();
}
