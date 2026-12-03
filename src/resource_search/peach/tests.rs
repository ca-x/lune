use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{Json, Router, extract::Query, http::HeaderMap, routing::get};
use serde_json::json;
use tokio::net::TcpListener;

use super::{Endpoints, Instant, Provider, ResourceSearch, Search, StatusCode, Url, magnet};

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
const SECOND_HASH: &str = "1234567890abcdef1234567890abcdef12345678";

async fn local_sources(router: Router) -> ResourceSearch {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind adapter fixture");
    let base = Url::parse(&format!(
        "http://{}/mirror/",
        listener.local_addr().expect("adapter fixture address")
    ))
    .expect("adapter fixture URL");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve fixtures");
    });
    ResourceSearch {
        magnets: Some(base.clone()),
        feeds: std::array::from_fn(|_| None),
        peach: Endpoints {
            javdb: Some(base.clone()),
            manko: Some(base.clone()),
            sukebei: Some(base),
        },
        ..ResourceSearch::default()
    }
}

fn query() -> Search {
    serde_json::from_value(json!({
        "expectedUser": "viewer", "kind": "magnet", "q": " 春 & Moon ", "limit": 3
    }))
    .expect("fixture search")
}

#[test]
fn adapter_futures_can_run_in_axum_handlers() {
    fn require_send<T: Send>(_: T) {}
    let (service, search, deadline) = (ResourceSearch::default(), query(), Instant::now());
    require_send(super::manko(&service, &search, deadline));
    require_send(super::javdb(&service, &search, deadline));
    require_send(service.magnets(&search, deadline, Provider::ALL));
}

#[test]
fn provider_ids_and_adult_flags_are_stable() {
    let expected = [
        ("cilisousuo", true),
        ("mikan", false),
        ("nyaa", false),
        ("acgrip", false),
        ("dmhy", false),
        ("manko", true),
        ("javdb", true),
        ("sukebei", true),
    ];
    assert_eq!(Provider::ALL.len(), expected.len());
    for (id, adult) in expected {
        let provider: Provider = serde_json::from_value(json!(id)).expect(id);
        assert!(Provider::ALL.contains(&provider), "missing {id}");
        assert_eq!(serde_json::to_value(provider).expect(id), json!(id));
        assert_eq!(provider.adult(), adult, "{id}");
    }
}

#[test]
fn nyaa_rejects_the_adult_site_as_its_configured_endpoint() {
    let mut service = ResourceSearch::default();
    service.feeds[1] = Some(Url::parse("https://nyaa.si/").expect("Nyaa URL"));
    assert!(Provider::Nyaa.available(&service));
    service.feeds[1] = Some(Url::parse("https://sukebei.nyaa.si./").expect("Sukebei URL"));
    assert!(!Provider::Nyaa.available(&service));
}

#[tokio::test]
async fn manko_and_sukebei_share_normalization_and_query_only_selected_sources() {
    let searches = Arc::new(AtomicUsize::new(0));
    let manko_searches = searches.clone();
    let service = local_sources(
        Router::new()
            .route(
                "/mirror/swx/searchBy",
                get(move |headers: HeaderMap, Query(query): Query<HashMap<String, String>>| {
                    manko_searches.fetch_add(1, Ordering::Relaxed);
                    async move {
                        assert!(!headers.contains_key("cookie"));
                        assert!(!headers.contains_key("authorization"));
                        assert_eq!(headers["accept-language"], "zh-TW,zh;q=0.9");
                        assert_eq!(query["keyword"], "春 & Moon");
                        assert_eq!(query["by"], "title");
                        assert_eq!(query["page"], "1");
                        // basE91 for two entries, one with an invalid identifier.
                        Json(json!({"success": true, "data": "|<x+J:pNUKxgkb,lPG[w9[:YH$iwFZVd6l@Je,|L<R60Dm9j|[m,WY&07R+[B*VQ}1n<o@&YFGGwgQ`oXPDwGYi@;%m!6xjLEEVKSY[;F"}))
                    }
                }),
            )
            .route(
                "/mirror/swx/movie/detail/Work1",
                get(|| async {
                    Json(json!({"data": {
                        "_id": "Work1", "file_size_2": "1.5 GiB",
                        "torrent_url_2": {"url": format!("magnet:?xt=urn:btih:{}&tr=https://other.invalid/announce", HASH.to_uppercase()), "quality": "1080p", "seeds": 4, "peers": 3},
                        "torrent_url_1": ""
                    }}))
                }),
            )
            .route(
                "/mirror/",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    assert_eq!(query["q"], "春 & Moon");
                    assert_eq!(query["page"], "rss");
                    format!("<rss xmlns:n='https://sukebei.nyaa.si/xmlns/nyaa'><channel><item><title>Duplicate</title><n:infoHash>{HASH}</n:infoHash></item><item><title>Other</title><link>magnet:?xt=urn:btih:{SECOND_HASH}</link><n:seeders>8</n:seeders><n:leechers>2</n:leechers></item></channel></rss>")
                }),
            ),
    )
    .await;
    let (rows, partial) = service
        .magnets(
            &query(),
            Instant::now() + Duration::from_secs(2),
            &[
                Provider::Manko,
                Provider::Sukebei,
                Provider::Manko,
                Provider::Nyaa,
            ],
        )
        .await
        .expect("selected available sources");
    assert_eq!(searches.load(Ordering::Relaxed), 1);
    assert!(
        !partial,
        "an unavailable source in the selection is skipped"
    );
    let rows = serde_json::to_value(rows).expect("serialize normalized results");
    assert_eq!(rows.as_array().expect("result list").len(), 2);
    assert_eq!(rows[0]["id"], HASH);
    assert_eq!(rows[0]["title"], "Sample release");
    assert_eq!(rows[0]["provider"], "manko.fun");
    assert_eq!(rows[0]["sources"], json!(["Sukebei"]));
    let magnet = rows[0]["variants"][0]["magnet"].as_str().expect("magnet");
    assert_eq!(magnet::hash_from_uri(magnet).as_deref(), Some(HASH));
    assert!(!magnet.contains("other.invalid"));
    assert_eq!(rows[0]["variants"][0]["quality"], "1080p");
    assert_eq!(rows[0]["variants"][0]["size"], "1.5 GiB");
    assert_eq!(rows[0]["variants"][0]["seeds"], 4);
    assert_eq!(rows[0]["variants"][0]["peers"], 3);
    assert_eq!(rows[1]["provider"], "Sukebei");
    assert_eq!(rows[1]["variants"][0]["seeds"], 8);
    assert_eq!(rows[1]["variants"][0]["peers"], 2);
    for selected in [&[][..], &[Provider::Nyaa][..]] {
        let error = service
            .magnets(&query(), Instant::now() + Duration::from_secs(2), selected)
            .await
            .expect_err("no selected, available source");
        assert_eq!(error.0, StatusCode::SERVICE_UNAVAILABLE);
    }
}

#[tokio::test]
async fn javdb_keeps_completed_magnets_when_a_detail_exceeds_the_shared_deadline() {
    let service = local_sources(
        Router::new()
            .route(
                "/mirror/search",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    assert_eq!(query["q"], "春 & Moon");
                    assert_eq!(query["f"], "all");
                    r#"<main><a class='box' href='https://other.invalid/v/One'><strong>EXT-001</strong></a>
                    <a href='/v/One' class='movie box'><div><strong>EXM-001</strong></div></a>
                    <a href='/v/Slow' class='box'><strong>EXM-002</strong></a></main>"#
                }),
            )
            .route(
                "/mirror/v/One",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    assert_eq!(query["locale"], "zh");
                    format!(
                        r#"<div class="panel-block"><strong>番號:</strong>&nbsp;<span class="value"><a href="/video_codes/EXM">EXM</a>-001</span></div>
                        <div class="tabs" id="magnets-content"><div class="item"><div><a class="link" href="magnet:?dn=ignored&amp;xt=urn:btih:{HASH}&amp;tr=https://other.invalid/announce">
                        <span class="name">EXM-001 &amp; 月</span></a><span class="meta">4 GB，2 個文件</span></div></div></div>
                        <a href="magnet:?xt=urn:btih:{SECOND_HASH}">outside the magnet section</a>"#
                    )
                }),
            )
            .route(
                "/mirror/v/Slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    "too late"
                }),
            ),
    )
    .await;
    let (rows, partial) = service
        .magnets(
            &query(),
            Instant::now() + Duration::from_millis(500),
            &[Provider::Javdb],
        )
        .await
        .expect("completed detail remains usable");
    assert!(partial);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, HASH);
    assert_eq!(row.title, "EXM-001 & 月");
    assert_eq!(row.provider, "JavDB");
    assert_eq!(row.variants[0].size.as_deref(), Some("4 GB"));
    assert!(!row.variants[0].magnet.contains("other.invalid"));
}

#[tokio::test]
async fn javdb_distinguishes_an_empty_search_from_a_login_wall_and_a_mismatched_detail() {
    let service = local_sources(
        Router::new()
            .route(
                "/mirror/search",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    match query["q"].as_str() {
                        "empty" => r#"<main><div class="movie-list"></div></main>"#,
                        "login" => "<title>登入 | JavDB</title>",
                        _ => r#"<a class="box" href="/v/Wrong"><strong>EXM-010</strong></a>"#,
                    }
                }),
            )
            .route(
                "/mirror/v/Wrong",
                get(|| async {
                    format!(
                        r#"<div class="panel-block"><strong>番號:</strong><span class="value">EXM-011</span></div>
                        <div id="magnets-content"><div class="item"><a href="magnet:?xt=urn:btih:{HASH}">Wrong</a></div></div>"#
                    )
                }),
            ),
    )
    .await;
    for term in ["empty", "login", "wrong"] {
        let mut search = query();
        search.q = term.into();
        let result = service
            .magnets(
                &search,
                Instant::now() + Duration::from_secs(2),
                &[Provider::Javdb],
            )
            .await;
        if term == "empty" {
            let (rows, partial) = result.expect("explicitly empty movie list");
            assert!(rows.is_empty());
            assert!(!partial);
        } else {
            assert_eq!(result.expect_err(term).0, StatusCode::BAD_GATEWAY);
        }
    }
}
