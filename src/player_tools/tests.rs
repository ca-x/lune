use super::*;
use axum::{
    body::{Body, to_bytes},
    extract::Query,
    http::{Request, StatusCode},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

async fn state() -> AppState {
    AppState {
        db: crate::storage::connect("sqlite::memory:")
            .await
            .expect("in-memory db"),
        http: reqwest::Client::new(),
        owner: "owner".into(),
        catalog: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
    }
}
async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    (
        status,
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap(),
    )
}
#[tokio::test]
async fn disabled_and_incomplete_configs_make_no_requests() {
    let s = state().await;
    let app = routes().with_state(s.clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let upstream = Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { "unexpected" }
    });
    let task = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    for config in [
        json!({}),
        json!({"DanmuApiConfig":{"enabled":false,"useCustomApi":true,"customApiUrl":address}}),
        json!({"DanmuApiConfig":{"enabled":true,"useCustomApi":true}}),
    ] {
        crate::storage::save_config(&s.db, &config).await.unwrap();
        assert_eq!(
            get(&app, "/api/player-tools/capabilities").await.1,
            json!({"download":true,"danmu":false})
        );
        assert_eq!(
            get(&app, "/api/danmu-external?title=test").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    task.abort();
}
#[tokio::test]
async fn matching_uses_configured_v2_paths_and_numbered_episodes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/base/", listener.local_addr().unwrap());
    let mock = Router::new().route("/base/secret/api/v2/search/anime",axum::routing::get(|Query(q):Query<HashMap<String,String>>| async move {
        let matches = match q["keyword"].as_str() {"A & B"=>json!([{"animeId":"51","animeTitle":"A & B"}]),"ambiguous"=>json!([{"animeId":1,"animeTitle":"ambiguous"},{"animeId":2,"animeTitle":"ambiguous"}]),_=>json!([])};
        Json(json!({"animes":matches}))
    })).route("/base/secret/api/v2/bangumi/51",axum::routing::get(|| async {Json(json!({"bangumi":{"episodes":[{"episodeId":910,"episodeTitle":"第 2 集"},{"episodeId":909,"episodeTitle":"EP1"}]}}))}))
    .route("/base/secret/api/v2/comment/910",axum::routing::get(|| async {Json(json!({"comments":[{"p":"12,5,0","m":"later"},{"p":"2,4,255","m":"first"},{"p":"2,4,255","m":"first"},{"p":"nan","m":"ignored"}]}))}));
    let upstream = tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    let s = state().await;
    crate::storage::save_config(&s.db,&json!({"DownloadConfig":{"enabled":false},"DanmuApiConfig":{"enabled":true,"useCustomApi":true,"customApiUrl":address,"customToken":"secret"}})).await.unwrap();
    let app = routes().with_state(s);
    assert_eq!(
        get(&app, "/api/player-tools/capabilities").await.1,
        json!({"download":false,"danmu":true})
    );
    let results = get(&app, "/api/danmu-external/search?keyword=A%20%26%20B")
        .await
        .1;
    assert_eq!(results["animes"][0]["animeId"], 51);
    assert_eq!(
        get(&app, "/api/danmu-external/episodes?anime_id=51")
            .await
            .1["episodes"][0]["number"],
        2
    );
    let (status, result) = get(&app, "/api/danmu-external?title=A%20%26%20B&episode=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["episode_id"], 910);
    assert_eq!(result["total"], 2);
    assert_eq!(result["danmu"][0]["text"], "first");
    assert_eq!(result["danmu"][1]["color"], "#000000");
    assert_eq!(
        get(&app, "/api/danmu-external?episode_id=910").await.1,
        result
    );
    assert_eq!(
        get(&app, "/api/danmu-external?title=ambiguous").await.1["episode_id"],
        Value::Null
    );
    let (status, error) = get(&app, "/api/danmu-external?episode_id=33").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(error["error"], "danmu_unavailable");
    upstream.abort();
}
