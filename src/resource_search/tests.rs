use super::{feeds::Provider, *};

const CILISOUSUO: &[Provider] = &[Provider::Cilisousuo];
use axum::{extract::Path, http::header, response::Redirect};
use serde_json::json;
use std::collections::HashMap;
use tokio::net::TcpListener;

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

async fn provider(routes: Router) -> ResourceSearch {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url: Url = format!("http://{}/mirror/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    ResourceSearch {
        movies: Some(url.clone()),
        magnets: Some(url.clone()),
        music: Some(url),
        feeds: std::array::from_fn(|_| None),
        ..Default::default()
    }
}

fn query(kind: Kind) -> Search {
    Search {
        expected_user: "viewer".into(),
        kind,
        q: " 春 & Moon ".into(),
        lang: Lang::Zh,
        quality: None,
        provider: None,
        settings_revision: None,
        limit: Some(3),
    }
}

fn public_request(headers: &HeaderMap) {
    for name in [
        "cookie",
        "authorization",
        "forwarded",
        "x-forwarded-for",
        "x-real-ip",
    ] {
        assert!(headers.get(name).is_none(), "unexpected {name}");
    }
}

async fn movie_fixture(
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    public_request(&headers);
    assert_eq!(query["query_term"], "春 & Moon");
    assert_eq!(query["limit"], "3");
    assert!(matches!(query["quality"].as_str(), "1080p.x265" | "720p"));
    let torrent = |quality: &str, codec: &str, hash: &str| {
        json!({
            "hash": hash, "quality": quality, "video_codec": codec, "size": "1.5 GB", "seeds": 9, "peers": 2
        })
    };
    let row = json!({
        "id": 1, "title": "春 & 月", "title_english": "Spring & Moon", "year": 1999,
        "language": "ja", "imdb_code": "tt1234567", "rating": 8.6,
        "torrents": [
            torrent("720p", "x264", HASH), torrent("1080p", "x264", HASH),
            torrent("1080p", "x265", "bad hash"), torrent("1080p", "x265", HASH),
            torrent("1080p", "x265", &HASH.to_uppercase())
        ]
    });
    Json(json!({"status": "ok", "data": {"movies": [row, row]}}))
}

#[tokio::test]
async fn movie_preserves_original_data_and_filters_each_returned_torrent() {
    let service =
        provider(Router::new().route("/mirror/list_movies.json", get(movie_fixture))).await;
    let mut q = query(Kind::Movie);
    for (lang, quality, title, codec) in [
        (Lang::En, "1080p.x265", "Spring & Moon", "x265"),
        (Lang::Zh, "720p", "春 & 月", "x264"),
    ] {
        q.lang = lang;
        q.quality = Some(quality.into());
        let reply = serde_json::to_value(service.search(&q, &[]).await.unwrap()).unwrap();
        assert_eq!(reply["kind"], "movie");
        assert_eq!(reply["partial"], false);
        let rows = reply["results"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["title"], title);
        assert_eq!(row["language"], "ja");
        assert_eq!(row["year"], 1999);
        assert_eq!(row["imdbId"], "tt1234567");
        assert_eq!(row["rating"], 8.6);
        let variants = row["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 1);
        let v = &variants[0];
        assert_eq!(v["seeds"], 9);
        assert_eq!(v["peers"], 2);
        assert_eq!(v["codec"], codec);
        assert_eq!(v["size"], "1.5 GB");
        let magnet = Url::parse(v["magnet"].as_str().unwrap()).unwrap();
        let params: HashMap<_, _> = magnet.query_pairs().collect();
        assert_eq!(params["xt"], format!("urn:btih:{HASH}"));
        assert_eq!(params["dn"], title);
    }
}

async fn album_fixture(
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    public_request(&headers);
    assert_eq!(query["country"], "hk");
    assert_eq!(query["key"], "春 & Moon");
    assert_eq!(query["type"], "1");
    let language = match query["lang"].as_str() {
        "en" => "en",
        "zh_TW" => "zh-TW,zh;q=0.9",
        other => panic!("unexpected language {other}"),
    };
    assert_eq!(headers[header::ACCEPT_LANGUAGE], language);
    let album = json!({
        "name": "晴天", "id": "MfY4Iml_8UkuKj++gVscHg==",
        "artist_list": [{"name": "5ZGo5p2w5YCr"}, {"name": "Guest Artist"}],
        "publish_date": "2020-05-02", "track_count": 9, "url": "https://other.invalid/album"
    });
    Json(json!({"error_code": 0, "albums": [{"id": "../", "name": "invalid"}, album, album]}))
}

#[tokio::test]
async fn music_uses_public_joox_album_search_and_official_album_links() {
    let service = provider(Router::new().route("/mirror/search_type", get(album_fixture))).await;
    let mut q = query(Kind::Music);
    for lang in [Lang::Zh, Lang::En] {
        q.lang = lang;
        let actual = serde_json::to_value(service.search(&q, &[]).await.unwrap()).unwrap();
        assert_eq!(
            actual["results"],
            json!([{
                "id": "MfY4Iml_8UkuKj++gVscHg==", "title": "晴天", "provider": "JOOX",
                "artist": "周杰倫, Guest Artist", "releaseDate": "2020-05-02", "trackCount": 9,
                "officialUrl": "https://www.joox.com/hk/album/MfY4Iml_8UkuKj++gVscHg==", "variants": []
            }])
        );
    }
}

fn detail_page(id: &str) -> String {
    let hash = if id == "b" {
        "1234567890abcdef1234567890abcdef12345678"
    } else {
        HASH
    };
    format!(
        r#"<h1 class="title">{id} &amp; 月</h1><dt>文件大小 :</dt> <dd>1.79GB</dd><input value='magnet:?dn=first&amp;amp;xt=urn:btih:{hash}&amp;amp;xs=https://other.invalid/meta&amp;amp;tr=http://other.invalid' id='input-magnet'>"#
    )
}

#[tokio::test]
async fn feeds_deduplicate_and_keep_successes_when_one_is_unavailable() {
    let routes = Router::new()
        .route("/mirror/", get(|| async { format!("<rss xmlns:n='https://nyaa.si'><channel><item><title>From Nyaa</title><n:infoHash>{HASH}</n:infoHash><n:seeders>5</n:seeders></item></channel></rss>") }))
        .route("/mirror/RSS/Search", get(|| async { format!("<rss><channel><item><title>From Mikan</title><enclosure url='magnet:?xt=urn:btih:{}'/></item></channel></rss>", HASH.to_uppercase()) }))
        .route("/mirror/page/1.xml", get(|| async { "<rss><channel><item><title>Torrent metadata</title><enclosure type='application/x-bittorrent' url='/mirror/release.torrent'/></item></channel></rss>" }))
        .route("/mirror/release.torrent", get(|| async { "d4:infod6:lengthi1e4:name4:Clip12:piece lengthi16384e6:pieces20:AAAAAAAAAAAAAAAAAAAAee" }));
    let mut service = provider(routes).await;
    service.feeds = std::array::from_fn(|_| service.magnets.clone());
    service.magnets = None;
    let value = serde_json::to_value(
        service
            .search(
                &query(Kind::Magnet),
                &[
                    Provider::Mikan,
                    Provider::Nyaa,
                    Provider::Acgrip,
                    Provider::Dmhy,
                ],
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value["partial"], true);
    assert_eq!(value["results"].as_array().unwrap().len(), 2);
    assert_eq!(value["results"][0]["provider"], "Mikan");
    assert_eq!(value["results"][0]["sources"], json!(["Nyaa"]));
    assert_eq!(value["results"][0]["variants"][0]["seeds"], 5);
    let mut selected = query(Kind::Magnet);
    selected.provider = Some(feeds::Provider::Acgrip);
    let result = service
        .search(&selected, &[Provider::Acgrip])
        .await
        .unwrap();
    assert!(!result.partial);
    assert_eq!(result.results[0].provider, "ACG.RIP");
}

#[tokio::test]
async fn magnet_fanout_returns_completed_rows_in_order_at_the_shared_deadline() {
    let list = r#"
        <a href="//other.invalid/magnet/foreign"></a>
        <a href='/magnet/a'></a><a href='/magnet/a'></a>
        <a href='/magnet/b'></a><a href='/magnet/c'></a>
        <a href='/magnet/../../secret'></a>"#;
    let routes = Router::new()
        .route("/mirror/search", get(move || async move { list }))
        .route(
            "/mirror/magnet/{id}",
            get(|Path(id): Path<String>| async move {
                let delay = match id.as_str() {
                    "a" => Duration::from_millis(40),
                    "b" => Duration::ZERO,
                    _ => Duration::from_secs(5),
                };
                tokio::time::sleep(delay).await;
                detail_page(&id)
            }),
        );
    let mut service = provider(routes).await;
    service.search_timeout = Duration::from_millis(350);
    let reply = tokio::time::timeout(
        Duration::from_secs(2),
        service.search(&query(Kind::Magnet), CILISOUSUO),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(reply.partial);
    assert_eq!(
        reply
            .results
            .iter()
            .map(|r| r.title.as_str())
            .collect::<Vec<_>>(),
        ["a & 月", "b & 月"]
    );
    let v = &reply.results[0].variants[0];
    assert_eq!(v.size.as_deref(), Some("1.79GB"));
    assert!(v.magnet.contains(HASH));
    assert!(!v.magnet.contains("other.invalid"));
}

#[tokio::test]
async fn invalid_upstream_and_empty_search_have_distinct_outcomes() {
    let service = provider(
        Router::new()
            .route(
                "/mirror/search",
                get(|| async { "我们未能找到关于 'abc' 的资源" }),
            )
            .route(
                "/mirror/list_movies.json",
                get(|| async { Json(json!({"status":"ok","data":{"movie_count":0}})) }),
            )
            .route(
                "/mirror/search_type",
                get(|| async { Json(json!({"error_code":0,"albums":[]})) }),
            ),
    )
    .await;
    for kind in [Kind::Movie, Kind::Magnet, Kind::Music] {
        let reply = service.search(&query(kind), CILISOUSUO).await.unwrap();
        assert!(reply.results.is_empty());
        assert!(!reply.partial);
    }
    let service = provider(
        Router::new()
            .route(
                "/mirror/search",
                get(|| async { "<title>Challenge</title>" }),
            )
            .route(
                "/mirror/list_movies.json",
                get(|| async { Json(json!({"status":"ok","data":{}})) }),
            )
            .route(
                "/mirror/search_type",
                get(|| async { Json(json!({"error_code":31,"albums":[]})) }),
            ),
    )
    .await;
    for kind in [Kind::Movie, Kind::Magnet, Kind::Music] {
        assert_eq!(
            service
                .search(&query(kind), CILISOUSUO)
                .await
                .unwrap_err()
                .0,
            StatusCode::BAD_GATEWAY
        );
    }
}

#[tokio::test]
async fn per_request_timeout_redirect_and_body_limits_apply_to_operator_endpoints() {
    let slow = || async {
        axum::body::Body::from_stream(async_stream::stream! {
            yield Ok::<_, std::convert::Infallible>("first bytes");
            tokio::time::sleep(Duration::from_secs(5)).await;
            yield Ok("late bytes");
        })
    };
    let mut service = provider(
        Router::new()
            .route("/mirror/search", get(slow))
            .route(
                "/mirror/list_movies.json",
                get(|| async { Redirect::temporary("/should-not-be-followed") }),
            )
            .route(
                "/should-not-be-followed",
                get(|| async { Json(json!({"status":"ok","data":{"movie_count":0}})) }),
            )
            .route(
                "/mirror/search_type",
                get(|| async { " ".repeat(MAX_BODY + 1) }),
            ),
    )
    .await;
    service.request_timeout = Duration::from_millis(150);
    assert_eq!(
        tokio::time::timeout(
            Duration::from_secs(2),
            service.search(&query(Kind::Magnet), CILISOUSUO)
        )
        .await
        .unwrap()
        .unwrap_err()
        .0,
        StatusCode::GATEWAY_TIMEOUT
    );
    for kind in [Kind::Movie, Kind::Music] {
        assert_eq!(
            service
                .search(&query(kind), CILISOUSUO)
                .await
                .unwrap_err()
                .0,
            StatusCode::BAD_GATEWAY
        );
    }
    let _all_slots = service.slots.try_acquire_many(6).unwrap();
    assert_eq!(
        service
            .search(&query(Kind::Music), &[])
            .await
            .unwrap_err()
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[test]
fn validates_search_fields_quality_and_hashes() {
    for values in [
        json!({"expectedUser":"a","q":"movie","kind":"movie","url":"https://untrusted.invalid"}),
        json!({"q":"q","kind":"movie"}),
        json!({"expectedUser":"a","q":"q","kind":"all"}),
    ] {
        assert!(serde_json::from_value::<Search>(values).is_err());
    }
    let mut q = query(Kind::Movie);
    q.limit = Some(21);
    assert!(q.validate().is_err());
    q.limit = None;
    q.q = "  ".into();
    assert!(q.validate().is_err());
    q.q = "界".repeat(121);
    assert!(q.validate().is_err());
    q.q = "x".into();
    q.quality = Some("8k".into());
    assert!(q.validate().is_err());
    q.quality = Some("3D".into());
    assert!(q.validate().is_ok());
    q.kind = Kind::Music;
    assert!(q.validate().is_err());
    assert!(magnet::info_hash(&"z".repeat(40)).is_none());
    assert!(magnet::info_hash(&"8".repeat(32)).is_none());
    assert!(magnet::info_hash(&"a7".repeat(16)).is_some());
}

#[tokio::test]
#[ignore = "manual live public provider probe"]
async fn live_public_search_contracts() {
    let service = ResourceSearch::default();
    for (kind, term, lang) in [
        (Kind::Movie, "Nosferatu", Lang::En),
        (Kind::Magnet, "Ubuntu", Lang::En),
        (Kind::Music, "周杰倫", Lang::Zh),
    ] {
        let mut q = query(kind);
        q.q = term.into();
        q.lang = lang;
        q.limit = Some(2);
        if kind == Kind::Movie {
            q.quality = Some("1080p".into());
        }
        let reply = service.search(&q, CILISOUSUO).await.unwrap();
        assert!(!reply.results.is_empty());
        for item in &reply.results {
            assert!(!item.title.is_empty());
            if let Metadata::Music { official_url, .. } = &item.metadata {
                assert!(official_url.starts_with("https://www.joox.com/hk/album/"));
            } else {
                assert!(
                    item.variants
                        .iter()
                        .all(|v| v.magnet.starts_with("magnet:?xt=urn:btih:"))
                );
                if kind == Kind::Movie {
                    assert!(
                        item.variants
                            .iter()
                            .all(|v| v.quality.as_deref() == Some("1080p"))
                    );
                }
            }
        }
        println!(
            "{kind:?}: {} results, first = {}, partial = {}",
            reply.results.len(),
            reply.results[0].title,
            reply.partial
        );
    }
}

#[test]
fn operator_base_keeps_its_directory_and_rejects_ambiguous_destinations() {
    for value in [
        "https://test.invalid/api/v2",
        "https://test.invalid/api/v2/",
    ] {
        assert_eq!(
            provider_url(&base_url(value), "search_type")
                .unwrap()
                .as_str(),
            "https://test.invalid/api/v2/search_type"
        );
    }
    for value in [
        "",
        "./mirror",
        "file:///tmp/data",
        "http://user@host/",
        "http://host/path?q=base",
        "http://host/#fragment",
    ] {
        assert!(base_url(value).is_none());
    }
}
