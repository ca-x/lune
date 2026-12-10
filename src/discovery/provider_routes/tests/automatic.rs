use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
};

use axum::http::Uri;
use sea_orm::{ActiveModelTrait, Set};

use super::*;
use crate::storage::entities::{session, viewer};

const OFFICIAL_MOVIE: &str = "movie.douban.com";
const OFFICIAL_MOBILE: &str = "m.douban.com";
const TENCENT_MOVIE: &str = "movie.douban.cmliussss.net";
const TENCENT_MOBILE: &str = "m.douban.cmliussss.net";
const ZWEI: &str = "ciao-cors.is-an.org";
const OFFICIAL_DOUBAN_IMAGE: &str = "img9.doubanio.com";
const OFFICIAL_BANGUMI_DATA: &str = "api.bgm.tv";
const OFFICIAL_BANGUMI_IMAGE: &str = "lain.bgm.tv";
const FIXTURE_COOKIE: &str = "fixture_douban=site";

tokio::task_local! { static UPSTREAM: Url; }

// Retain the production destination for cache keys and credential checks. Route
// only the actual fixture connection to loopback, inside the calling test task.
pub(in crate::discovery::provider_routes) fn fixture_destination(original: Url) -> Url {
    let Ok(mut local) = UPSTREAM.try_with(Clone::clone) else {
        return original;
    };
    if let Some(host) = original.host_str().filter(|host| *host != "127.0.0.1") {
        local.set_path(&format!("/{host}{}", original.path()));
        local.set_query(original.query());
        local
    } else {
        original
    }
}

#[derive(Default)]
struct Upstream {
    replies: VecDeque<Response>,
    observed: Vec<(Uri, HeaderMap)>,
}

struct Fixture {
    state: AppState,
    app: Router,
    upstream: Arc<Mutex<Upstream>>,
    base: Url,
    server: tokio::task::JoinHandle<()>,
    cookie: String,
}

impl Fixture {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let upstream = Arc::new(Mutex::new(Upstream::default()));
        let observed = Arc::clone(&upstream);
        let handler = move |OriginalUri(uri): OriginalUri, headers: HeaderMap| {
            let mut upstream = observed.lock().unwrap();
            upstream.observed.push((uri, headers));
            let reply = upstream.replies.pop_front();
            async { reply.unwrap_or_else(|| StatusCode::IM_A_TEAPOT.into_response()) }
        };
        let server = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(get(handler)))
                .await
                .unwrap();
        });
        let db = crate::storage::connect("sqlite::memory:").await.unwrap();
        crate::storage::save_config(
            &db,
            &json!({"DoubanConfig":{"cookies": FIXTURE_COOKIE},"SiteConfig":{
                "DoubanProxyType":"custom","DoubanProxy":format!("{base}site?url=")
            }}),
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
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        session::ActiveModel {
            username: Set("owner".into()),
            digest: Set(crate::account::session_digest(&headers).unwrap()),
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
        let app = crate::app(state.clone());
        Self {
            state,
            app,
            upstream,
            base,
            server,
            cookie,
        }
    }

    fn script(&self, replies: impl IntoIterator<Item = Response>) {
        let mut upstream = self.upstream.lock().unwrap();
        assert!(
            upstream.replies.is_empty(),
            "previous responses were not used"
        );
        upstream.replies.extend(replies);
    }

    fn observed(&self) -> Vec<(Uri, HeaderMap)> {
        std::mem::take(&mut self.upstream.lock().unwrap().observed)
    }

    async fn send(&self, request: Request<Body>) -> Response {
        UPSTREAM
            .scope(self.base.clone(), self.app.clone().oneshot(request))
            .await
            .unwrap()
    }

    async fn get(&self, path: &str, etag: Option<&HeaderValue>) -> Response {
        let mut request = Request::get(path).header(header::COOKIE, &self.cookie);
        if let Some(etag) = etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        self.send(request.body(Body::empty()).unwrap()).await
    }

    async fn set_plugin(&self, id: &str, enabled: bool) {
        let request = Request::put("/api/plugins")
            .header(header::COOKIE, &self.cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"id":id,"enabled":enabled}).to_string()))
            .unwrap();
        assert_eq!(self.send(request).await.status(), StatusCode::OK, "{id}");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn json_response(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

fn host(uri: &Uri) -> &str {
    uri.path().split('/').nth(1).unwrap()
}

fn actual_url(uri: &Uri) -> Url {
    let destination = uri
        .path_and_query()
        .unwrap()
        .as_str()
        .trim_start_matches('/');
    Url::parse(&format!("https://{destination}")).unwrap()
}

fn listing(title: &str, tag: &'static str) -> Response {
    (
        [(header::ETAG, tag)],
        Json(json!({"items":[{"id":17,"type":"movie","title":title}]})),
    )
        .into_response()
}

fn broken_connection() -> Response {
    Response::new(Body::from_stream(futures_util::stream::once(async {
        Err::<Bytes, _>(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "fixture closed the body",
        ))
    })))
}

const PNG: &[u8] = include_bytes!("../../../../web/public/icon-64.png");

fn image_path(provider: &str, original: &str, route: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("url", original)
        .append_pair("route", route)
        .finish();
    format!("/api/provider-image/{provider}?{query}")
}

#[tokio::test]
async fn auto_details_try_the_same_subject_on_each_route_until_valid() {
    let fixture = Fixture::start().await;
    fixture.script([
        StatusCode::TOO_MANY_REQUESTS.into_response(),
        Json(json!({"title":"Another subject","id":99})).into_response(),
        Json(json!({"title":"Backup","id":17})).into_response(),
    ]);
    let response = fixture
        .get("/api/douban/details?id=17&route=auto", None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await["title"], "Backup");
    let observed = fixture.observed();
    assert_eq!(observed.len(), 3);
    assert_eq!(observed[0].0.path(), "/m.douban.com/rexxar/api/v2/movie/17");
    assert_eq!(
        observed[1].0.path(),
        "/m.douban.cmliussss.net/rexxar/api/v2/movie/17"
    );
    let encoded = observed[2]
        .0
        .path()
        .strip_prefix("/ciao-cors.is-an.org/")
        .unwrap();
    assert_eq!(
        url::form_urlencoded::parse(encoded.as_bytes())
            .next()
            .unwrap()
            .0,
        "https://m.douban.com/rexxar/api/v2/movie/17"
    );
    assert_eq!(observed[0].1[header::COOKIE], FIXTURE_COOKIE);
    assert!(
        !observed[1..]
            .iter()
            .any(|(_, headers)| headers.contains_key(header::COOKIE))
    );
    assert!(
        !observed
            .iter()
            .any(|(_, headers)| headers.contains_key(header::AUTHORIZATION))
    );
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_transport_does_not_follow_redirects_and_continues_after_a_broken_body() {
    let fixture = Fixture::start().await;
    fixture.script([
        (
            StatusCode::FOUND,
            [(header::LOCATION, format!("{}must-not-follow", fixture.base))],
        )
            .into_response(),
        broken_connection(),
        Json(json!({"title":"From Zwei","id":"17"})).into_response(),
    ]);
    let response = fixture
        .get("/api/douban/details?id=17&route=auto", None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await["title"], "From Zwei");
    assert_eq!(
        fixture
            .observed()
            .iter()
            .map(|(uri, _)| host(uri))
            .collect::<Vec<_>>(),
        [OFFICIAL_MOBILE, TENCENT_MOBILE, ZWEI]
    );
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_continues_after_a_relay_401_or_404_when_official_transport_fails() {
    let fixture = Fixture::start().await;
    for relay_status in [StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND] {
        fixture.script([
            broken_connection(),
            relay_status.into_response(),
            Json(json!({"title":"From last route"})).into_response(),
        ]);
        let response = fixture
            .get("/api/douban/details?id=17&route=auto", None)
            .await;
        assert_eq!(response.status(), StatusCode::OK, "relay {relay_status}");
        assert_eq!(json_response(response).await["title"], "From last route");
        assert_eq!(
            fixture
                .observed()
                .iter()
                .map(|(uri, _)| host(uri))
                .collect::<Vec<_>>(),
            [OFFICIAL_MOBILE, TENCENT_MOBILE, ZWEI]
        );
    }
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_falls_back_when_the_primary_body_times_out() {
    let fixture = Fixture::start().await;
    let stalled = Body::from_stream(futures_util::stream::once(async {
        std::future::pending::<std::result::Result<Bytes, io::Error>>().await
    }));
    fixture.script([
        Response::new(stalled),
        Json(json!({"title":"After timeout"})).into_response(),
    ]);
    let response = tokio::time::timeout(
        Duration::from_secs(10),
        fixture.get("/api/douban/details?id=17&route=auto", None),
    )
    .await
    .expect("Auto should leave time for another route after a body stalls");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await["title"], "After timeout");
    assert_eq!(
        fixture
            .observed()
            .iter()
            .map(|(uri, _)| host(uri))
            .collect::<Vec<_>>(),
        [OFFICIAL_MOBILE, TENCENT_MOBILE]
    );
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn fixed_site_and_application_errors_do_not_try_another_route() {
    let fixture = Fixture::start().await;
    const DETAIL: &str = "/api/douban/details?id=17";
    let auto = format!("{DETAIL}&route=auto");
    for status in [
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
        StatusCode::NOT_FOUND,
        StatusCode::PROXY_AUTHENTICATION_REQUIRED,
        StatusCode::UNPROCESSABLE_ENTITY,
    ] {
        fixture.script([status.into_response()]);
        assert_eq!(fixture.get(&auto, None).await.status(), status);
        assert_eq!(fixture.observed().len(), 1, "upstream {status}");
    }

    for (route, expected) in [
        ("site", "site"),
        ("direct", OFFICIAL_MOBILE),
        ("cmliussss-cdn-tencent", TENCENT_MOBILE),
    ] {
        fixture.script([StatusCode::TOO_MANY_REQUESTS.into_response()]);
        assert_eq!(
            fixture
                .get(&format!("{DETAIL}&route={route}"), None)
                .await
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        let events = fixture.observed();
        assert_eq!(events.len(), 1, "{route}");
        assert_eq!(host(&events[0].0), expected);
    }

    for (path, expected) in [
        (
            "/api/douban/details?id=movie&route=auto",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/douban/details?id=0&route=auto",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/douban?tag=action&page=0&route=auto",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/douban/details?id=17&route=invalid",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/bangumi/calendar?weekday=8&route=auto",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/provider-image/douban?url=https%3A%2F%2Fmovie.douban.com%2Fp.jpg&route=auto",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(fixture.get(path, None).await.status(), expected, "{path}");
    }
    assert_eq!(
        fixture
            .send(Request::get(auto.as_str()).body(Body::empty()).unwrap())
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    fixture.set_plugin("douban-data", false).await;
    assert_eq!(
        fixture.get(&auto, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(
        fixture.observed().is_empty(),
        "invalid parameters or authorization went upstream"
    );

    fixture.script([StatusCode::FORBIDDEN.into_response()]);
    assert_eq!(
        fixture.get(DETAIL, None).await.status(),
        StatusCode::FORBIDDEN
    );
    let events = fixture.observed();
    assert_eq!(events.len(), 1);
    assert_eq!(host(&events[0].0), OFFICIAL_MOBILE);
    fixture.set_plugin("douban-data", true).await;
    fixture.set_plugin("douban-catalog", false).await;
    assert_eq!(
        fixture.get(&auto, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(fixture.observed().is_empty());
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn bangumi_data_auto_retries_calendar_and_details_until_valid() {
    let fixture = Fixture::start().await;
    for (path, upstream_path, replies, title_pointer) in [
        (
            "/api/bangumi/calendar?weekday=1&route=auto",
            "/calendar",
            [
                StatusCode::SERVICE_UNAVAILABLE.into_response(),
                Json(json!([{"error":"Unexpected calendar entry"}])).into_response(),
                Json(json!([{"weekday":{"id":1},"items":[{"id":17,"name":"Backup"}]}]))
                    .into_response(),
            ],
            "/items/0/title",
        ),
        (
            "/api/bangumi/details?id=17&route=auto",
            "/v0/subjects/17",
            [
                broken_connection(),
                Json(json!({"id":19,"name":"Other subject"})).into_response(),
                Json(json!({"id":17,"name":"Backup"})).into_response(),
            ],
            "/title",
        ),
    ] {
        fixture.script(replies);
        let response = fixture.get(path, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            json_response(response).await.pointer(title_pointer),
            Some(&json!("Backup"))
        );

        let observed = fixture.observed();
        assert_eq!(
            observed
                .iter()
                .map(|(uri, _)| host(uri))
                .collect::<Vec<_>>(),
            [OFFICIAL_BANGUMI_DATA, UNIFIED, "api.bangumi.lol"],
            "{path}"
        );
        for (uri, headers) in observed {
            assert_eq!(actual_url(&uri).path(), upstream_path);
            assert!(!headers.contains_key(header::COOKIE));
            assert!(!headers.contains_key(header::AUTHORIZATION));
        }
    }
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn douban_image_auto_validates_rasters_and_caches_each_route_independently() {
    let fixture = Fixture::start().await;
    fixture.script([
        StatusCode::TOO_MANY_REQUESTS.into_response(),
        (
            [(header::CONTENT_TYPE, "text/html")],
            "temporarily unavailable",
        )
            .into_response(),
        PNG.into_response(),
    ]);
    let auto = image_path("douban", COVER, "auto");
    let response = fixture.get(&auto, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    let etag = response.headers()[header::ETAG].clone();
    assert_eq!(
        to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
        PNG
    );

    let observed = fixture.observed();
    assert_eq!(
        observed
            .iter()
            .map(|(uri, _)| host(uri))
            .collect::<Vec<_>>(),
        [OFFICIAL_DOUBAN_IMAGE, "img3.doubanio.com", UNIFIED]
    );
    let original = Url::parse(COVER).unwrap();
    for (uri, headers) in &observed {
        let target = actual_url(uri);
        assert_eq!(target.path(), original.path());
        assert_eq!(target.query(), original.query());
        assert!(!headers.contains_key(header::COOKIE));
        assert!(!headers.contains_key(header::AUTHORIZATION));
    }
    assert_eq!(observed[0].1[header::REFERER], "https://movie.douban.com/");
    assert!(!observed[2].1.contains_key(header::REFERER));

    let mirror = image_path("douban", COVER, "cmliussss-cdn-tencent");
    assert_eq!(
        fixture.get(&mirror, Some(&etag)).await.status(),
        StatusCode::NOT_MODIFIED
    );
    assert!(
        fixture.observed().is_empty(),
        "mirror can reuse its own cached poster"
    );

    fixture.script([StatusCode::NOT_FOUND.into_response()]);
    assert_eq!(
        fixture.get(&auto, Some(&etag)).await.status(),
        StatusCode::NOT_FOUND
    );
    let observed = fixture.observed();
    assert_eq!(
        observed.len(),
        1,
        "cached mirror cannot override an official 404"
    );
    assert_eq!(host(&observed[0].0), OFFICIAL_DOUBAN_IMAGE);

    let mut img3_original = original;
    img3_original.set_host(Some(IMG3_HOST)).unwrap();
    img3_original.set_query(Some("rev=2"));
    fixture.script([
        StatusCode::SERVICE_UNAVAILABLE.into_response(),
        StatusCode::SERVICE_UNAVAILABLE.into_response(),
        PNG.into_response(),
    ]);
    let path = image_path("douban", img3_original.as_str(), "auto");
    assert_eq!(fixture.get(&path, None).await.status(), StatusCode::OK);
    assert_eq!(
        fixture
            .observed()
            .iter()
            .map(|(uri, _)| host(uri))
            .collect::<Vec<_>>(),
        [IMG3_HOST, UNIFIED, "img.doubanio.cmliussss.com"],
        "the original img3 URL should be attempted once"
    );
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn bangumi_image_auto_continues_after_a_failed_relay() {
    let fixture = Fixture::start().await;
    fixture.script([
        StatusCode::FORBIDDEN.into_response(),
        StatusCode::NOT_FOUND.into_response(),
        PNG.into_response(),
    ]);
    let response = fixture
        .get(&image_path("bangumi", BGM_COVER, "auto"), None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(
        to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
        PNG
    );
    let observed = fixture.observed();
    assert_eq!(
        observed
            .iter()
            .map(|(uri, _)| host(uri))
            .collect::<Vec<_>>(),
        [OFFICIAL_BANGUMI_IMAGE, UNIFIED, "lain.bangumi.lol"]
    );
    let original = Url::parse(BGM_COVER).unwrap();
    for (uri, headers) in observed {
        assert_eq!(actual_url(&uri).path(), original.path());
        assert!(!headers.contains_key(header::COOKIE));
        assert!(!headers.contains_key(header::AUTHORIZATION));
        assert!(!headers.contains_key(header::REFERER));
    }
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_respects_authoritative_not_found_and_acceleration_permissions() {
    let fixture = Fixture::start().await;
    for (plugin, path, official_host) in [
        (
            "bangumi-data",
            "/api/bangumi/details?id=17&route=auto".into(),
            OFFICIAL_BANGUMI_DATA,
        ),
        (
            "douban-image",
            image_path("douban", COVER, "auto"),
            OFFICIAL_DOUBAN_IMAGE,
        ),
        (
            "bangumi-image",
            image_path("bangumi", BGM_COVER, "auto"),
            OFFICIAL_BANGUMI_IMAGE,
        ),
    ] {
        fixture.script([StatusCode::NOT_FOUND.into_response()]);
        assert_eq!(
            fixture.get(&path, None).await.status(),
            StatusCode::NOT_FOUND,
            "{plugin}"
        );
        let requests = fixture.observed();
        assert_eq!(requests.len(), 1, "{plugin}");
        assert_eq!(host(&requests[0].0), official_host);
        fixture.set_plugin(plugin, false).await;
        assert_eq!(
            fixture.get(&path, None).await.status(),
            StatusCode::FORBIDDEN,
            "{plugin}"
        );
        assert!(
            fixture.observed().is_empty(),
            "disabled {plugin} went upstream"
        );
    }
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_lists_keep_stale_for_last_and_revalidate_only_the_original_route() {
    const AUTO_LIST: &str = "/api/douban/recommends?route=auto";
    const DIRECT_LIST: &str = "/api/douban/recommends?route=direct";
    const OFFICIAL_ETAG: &str = "\"official\"";
    const TENCENT_ETAG: &str = "\"tencent\"";
    let fixture = Fixture::start().await;
    let catalogue = fixture
        .state
        .plugins
        .service::<crate::discovery::DoubanCatalog>()
        .unwrap();
    let cache = &catalogue.cache;
    fixture.script([listing("Identical results", OFFICIAL_ETAG)]);
    let initial = fixture.get(AUTO_LIST, None).await;
    assert_eq!(initial.status(), StatusCode::OK);
    let official_tag = initial.headers()[header::ETAG].clone();
    let seen = fixture.observed();
    assert_eq!(seen.len(), 1);
    let direct_key = ListKey::new(
        &(Direct, actual_url(&seen[0].0)),
        FIXTURE_COOKIE,
        DoubanList::Recommendations,
    );
    assert_eq!(
        fixture.get(AUTO_LIST, Some(&official_tag)).await.status(),
        StatusCode::NOT_MODIFIED
    );
    assert!(
        fixture.observed().is_empty(),
        "fresh listing was fetched again"
    );

    // The fixed user receives stale content and starts a cooldown on the shared cache key.
    cache.expire_listing(&direct_key).await;
    fixture.script([StatusCode::SERVICE_UNAVAILABLE.into_response()]);
    assert_eq!(
        fixture.get(DIRECT_LIST, Some(&official_tag)).await.status(),
        StatusCode::NOT_MODIFIED
    );
    let seen = fixture.observed();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1[header::IF_NONE_MATCH], OFFICIAL_ETAG);

    // The same cooldown must still be visible as a failed attempt to the Auto user.
    fixture.script([listing("Identical results", TENCENT_ETAG)]);
    let mirror = fixture.get(AUTO_LIST, Some(&official_tag)).await;
    assert_eq!(mirror.status(), StatusCode::OK);
    let mirror_tag = mirror.headers()[header::ETAG].clone();
    assert_ne!(
        mirror_tag, official_tag,
        "identical bodies came from separate routes"
    );
    assert_eq!(
        json_response(mirror).await["items"][0]["title"],
        "Identical results"
    );
    let seen = fixture.observed();
    assert_eq!(seen.len(), 1);
    assert_eq!(host(&seen[0].0), TENCENT_MOBILE);
    assert!(!seen[0].1.contains_key(header::IF_NONE_MATCH));
    assert!(!seen[0].1.contains_key(header::COOKIE));
    let tencent_key = ListKey::new(
        &(CmliussssCdnTencent, actual_url(&seen[0].0)),
        "",
        DoubanList::Recommendations,
    );

    cache.expire_listing(&tencent_key).await;
    fixture.script([
        StatusCode::FORBIDDEN.into_response(),
        "<html>Invalid JSON</html>".into_response(),
    ]);
    let stale = fixture.get(AUTO_LIST, Some(&mirror_tag)).await;
    assert_eq!(stale.status(), StatusCode::OK);
    assert_eq!(stale.headers()[header::ETAG], official_tag);
    let seen = fixture.observed();
    assert_eq!(
        seen.iter().map(|(uri, _)| host(uri)).collect::<Vec<_>>(),
        [TENCENT_MOBILE, ZWEI]
    );
    assert_eq!(seen[0].1[header::IF_NONE_MATCH], TENCENT_ETAG);
    assert!(!seen[1].1.contains_key(header::IF_NONE_MATCH));

    cache.expire_listing(&direct_key).await;
    fixture.script([StatusCode::NOT_MODIFIED.into_response()]);
    let recovered = fixture.get(AUTO_LIST, Some(&mirror_tag)).await;
    assert_eq!(recovered.status(), StatusCode::OK);
    assert_eq!(recovered.headers()[header::ETAG], official_tag);
    let seen = fixture.observed();
    assert_eq!(seen.len(), 1);
    assert_eq!(host(&seen[0].0), OFFICIAL_MOBILE);
    assert_eq!(seen[0].1[header::IF_NONE_MATCH], OFFICIAL_ETAG);

    cache.expire_listing(&direct_key).await;
    fixture.script([StatusCode::UNAUTHORIZED.into_response()]);
    let denied = fixture.get(AUTO_LIST, Some(&official_tag)).await;
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    assert!(!denied.headers().contains_key(header::ETAG));
    assert_eq!(fixture.observed().len(), 1);
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_tags_and_charts_distinguish_bad_shapes_from_empty_pages() {
    let fixture = Fixture::start().await;
    for (path, key, first, second) in [
        (
            "/api/douban?tag=a%26b&route=auto",
            "subjects",
            OFFICIAL_MOVIE,
            TENCENT_MOVIE,
        ),
        (
            "/api/douban/categories?kind=tv&route=auto",
            "data",
            OFFICIAL_MOVIE,
            TENCENT_MOVIE,
        ),
    ] {
        fixture.script([
            Json(json!({(key): [{}]})).into_response(),
            Json(json!({(key): []})).into_response(),
        ]);
        let response = fixture.get(path, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(json_response(response).await["items"], json!([]));
        let seen = fixture.observed();
        assert_eq!(
            seen.iter().map(|(uri, _)| host(uri)).collect::<Vec<_>>(),
            [first, second]
        );
        assert_eq!(seen[0].0.query(), seen[1].0.query());
    }
    fixture.state.plugins.shutdown().await.unwrap();
}

#[tokio::test]
async fn nas_candidates_share_auto_routes_but_keep_each_route_cache_separate() {
    use crate::{
        nas::index::{self, Source},
        storage::nas::item,
    };

    let fixture = Fixture::start().await;
    fixture.set_plugin("nas-library", true).await;
    index::create_source(
        &fixture.state.db,
        &Source {
            id: "fixture".into(),
            name: "Fixture".into(),
            kind: "webdav".into(),
            address: "https://nas.example/".into(),
            username: String::new(),
            password: String::new(),
        },
    )
    .await
    .unwrap();
    item::ActiveModel {
        id: Set("video".into()),
        source_id: Set("fixture".into()),
        parent_id: Set(None),
        path: Set("Fixture.Film.2009.mp4".into()),
        name: Set("Fixture.Film.2009.mp4".into()),
        search_name: Set("fixture film".into()),
        local_year: Set(Some(2009)),
        local_category: Set(Some("movie".into())),
        series_id: Set(None),
        kind: Set("video".into()),
        size: Set(1),
        modified: Set(String::new()),
        manual_match: Set(None),
    }
    .insert(&fixture.state.db)
    .await
    .unwrap();
    const NAS: &str =
        "/api/nas/items/video/metadata?source=fixture&expectedUser=owner&candidates=true";
    let auto = format!("{NAS}&route=auto");
    fixture.script([
        StatusCode::IM_A_TEAPOT.into_response(),
        Json(json!([{}])).into_response(),
        Json(json!([{"id":"17","type":"movie","title":"Fixture Film","year":"2009"}]))
            .into_response(),
    ]);
    let response = fixture.get(&auto, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await["matchId"], "17");
    let seen = fixture.observed();
    assert_eq!(
        seen.iter().map(|(uri, _)| host(uri)).collect::<Vec<_>>(),
        [OFFICIAL_MOVIE, TENCENT_MOVIE, ZWEI]
    );
    assert_eq!(seen[0].0.query(), Some("q=Fixture+Film"));
    assert_eq!(seen[1].0.query(), seen[0].0.query());
    assert_eq!(seen[0].1[header::COOKIE], FIXTURE_COOKIE);
    assert!(
        !seen[1..]
            .iter()
            .any(|(_, headers)| headers.contains_key(header::COOKIE))
    );

    fixture.script([StatusCode::BAD_GATEWAY.into_response()]);
    assert_eq!(
        fixture
            .get(&format!("{NAS}&route=cmliussss-cdn-tencent"), None)
            .await
            .status(),
        StatusCode::BAD_GATEWAY
    );
    let seen = fixture.observed();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].0.path().ends_with("/rexxar/api/v2/search"));
    assert_eq!(
        json_response(fixture.get(&auto, None).await).await["matchId"],
        "17"
    );
    assert!(
        fixture.observed().is_empty(),
        "the per-route candidate cache was missed"
    );

    fixture.script([
        Json(json!([])).into_response(),
        Json(json!({"subjects":{"items":[]}})).into_response(),
    ]);
    let site = fixture.get(NAS, None).await;
    assert_eq!(site.status(), StatusCode::OK);
    assert_eq!(json_response(site).await["candidates"], json!([]));
    let seen = fixture.observed();
    assert_eq!(
        seen.iter().map(|(uri, _)| host(uri)).collect::<Vec<_>>(),
        ["site", "site"]
    );
    fixture.set_plugin("nas-library", false).await;
    assert_eq!(
        fixture.get(&auto, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(fixture.observed().is_empty());
    fixture.state.plugins.shutdown().await.unwrap();
}
