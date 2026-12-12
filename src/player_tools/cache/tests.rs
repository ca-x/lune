use super::*;

fn job(ready: bool, bytes: u64, accessed: u64) -> Job {
    Job {
        selection: Selection {
            source: "s".into(),
            video_id: "v".into(),
            episode: 1,
        },
        title: "t".into(),
        year: None,
        douban_id: None,
        episode_identity: None,
        source_name: None,
        automatic: false,
        superseded: false,
        extension: "hls".into(),
        source_revision: "r".into(),
        media_revision: "m".into(),
        quality: "medium".into(),
        filter_ads: false,
        ad_rules: Default::default(),
        ad_skipped: false,
        adult: false,
        assets: vec![],
        bytes,
        part: 0,
        parts: 0,
        size: ready.then_some(bytes),
        ready,
        paused: false,
        error: None,
        created: accessed,
        accessed,
        pinned: false,
        attempts: 0,
        etag: None,
        plan: None,
    }
}

#[test]
fn only_finished_matching_sizes_count_as_ready() {
    assert_eq!(status(false, &job(true, 10, 0)), "ready");
    assert_eq!(status(false, &job(false, 10, 0)), "paused");
    let mut partial = job(true, 10, 0);
    partial.size = Some(20);
    assert_eq!(status(false, &partial), "paused");
}

#[tokio::test]
async fn legacy_hls_cache_only_matches_without_filtering() {
    let mut record = serde_json::to_value(job(true, 10, 0)).unwrap();
    let fields = record.as_object_mut().unwrap();
    fields.remove("filterAds");
    fields.remove("adSkipped");
    let mut old = decode(record).unwrap();
    let db = storage::connect("sqlite::memory:").await.unwrap();
    let off = ad_filter::Filter::default();
    assert!(old.matches_filter(&off, &db, "test").await);
    assert!(!old.ad_skipped);
    old.filter_ads = true;
    assert!(!old.matches_filter(&off, &db, "test").await);
    old.extension = "mp4".into();
    assert!(old.matches_filter(&off, &db, "test").await);
}

#[test]
fn ids_are_fixed_length_hex() {
    assert!(valid_id(&format!("{:032x}", rand::random::<u128>())));
    assert!(!valid_id("../../etc/passwd"));
    assert!(!valid_id("abcd"));
}

#[test]
fn parallel_limit_reads_config_and_clamps_to_active_slots() {
    assert_eq!(
        limits(&json!({}), Some(2)),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, DEFAULT_PER_USER_JOBS)
    );
    assert_eq!(
        limits(
            &json!({"VideoCacheConfig": {"maxParallelPerUser": 2}}),
            Some(2)
        ),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, 2)
    );
    assert_eq!(
        limits(
            &json!({"VideoCacheConfig": {"maxParallelPerUser": 99}}),
            Some(8)
        ),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, 8)
    );
    assert_eq!(
        limits(
            &json!({"VideoCacheConfig": {"maxParallelPerUser": 0}}),
            None
        ),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, DEFAULT_PER_USER_JOBS)
    );
    assert_eq!(
        limits(
            &json!({"VideoCacheConfig": {"maxParallelPerUser": 12}}),
            None
        )
        .2,
        12
    );
}

#[tokio::test]
async fn cache_pool_enforces_site_and_account_limits() {
    let cache = Cache::default();
    for i in 0..8 {
        let owner = if i < 4 { "first" } else { "second" };
        assert!(
            cache
                .claim(owner, &i.to_string(), 4, Some(8))
                .await
                .unwrap()
                .is_some()
        );
    }
    assert!(
        cache
            .claim("first", "ninth", 4, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        cache
            .claim("third", "ninth", 4, Some(8))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        cache
            .claim("third", "ninth", 4, None)
            .await
            .unwrap()
            .is_some()
    );
}

#[test]
fn cache_quality_reads_config_and_defaults_to_medium() {
    assert_eq!(cache_quality(&json!({})), hls::Quality::Medium);
    assert_eq!(
        cache_quality(&json!({"VideoCacheConfig": {"quality": "lowest"}})),
        hls::Quality::Lowest
    );
    assert_eq!(
        cache_quality(&json!({"VideoCacheConfig": {"quality": "Highest"}})),
        hls::Quality::Highest
    );
    assert_eq!(
        cache_quality(&json!({"VideoCacheConfig": {"quality": "ultra"}})),
        hls::Quality::Medium
    );
    assert_eq!(
        cache_quality(&json!({"VideoCacheConfig": {"quality": 3}})),
        hls::Quality::Medium
    );
}

#[test]
fn segment_backoff_grows_and_stays_bounded() {
    assert_eq!(segment_backoff(1), Duration::from_secs(1));
    assert_eq!(segment_backoff(2), Duration::from_secs(2));
    assert_eq!(segment_backoff(10), Duration::from_secs(8));
}

#[test]
fn quality_is_part_of_the_serialized_cache_identity() {
    let mut current = job(true, 10, 0);
    current.quality = "highest".into();
    let value = serde_json::to_value(&current).expect("serialize cache job");
    assert_eq!(value["quality"], "highest");
    assert_eq!(
        serde_json::from_value::<Job>(value)
            .expect("deserialize cache job")
            .quality,
        "highest"
    );
    let legacy = serde_json::to_value(job(true, 10, 0))
        .expect("serialize legacy job")
        .as_object()
        .expect("job object")
        .clone();
    let mut legacy = serde_json::Value::Object(legacy);
    legacy
        .as_object_mut()
        .expect("mutable job")
        .remove("quality");
    assert_eq!(
        serde_json::from_value::<Job>(legacy)
            .expect("deserialize legacy job")
            .quality,
        "medium"
    );
}

#[test]
fn playback_start_waits_only_for_its_own_episode_address() {
    let cache = Cache::default();
    cache.mark_starting("ann", "s", None, true);
    assert!(
        cache.starting("ann", "s", "any"),
        "unknown episode: every address waits"
    );
    assert!(!cache.starting("bob", "s", "any"));
    cache.mark_starting("ann", "s", Some("episode"), true);
    assert!(cache.starting("ann", "s", "episode"));
    assert!(
        !cache.starting("ann", "s", "segment"),
        "segments pass straight through"
    );
    cache.mark_starting("ann", "s", None, false);
    assert!(!cache.starting("ann", "s", "episode"));
}

#[test]
fn byte_range_playlists_are_not_served_progressively() {
    let plan = |manifest: &str| live::Plan {
        filter_ads: false,
        ad_rules: Default::default(),
        source_revision: String::new(),
        ad_skipped: false,
        media_revision: "m".into(),
        manifest: manifest.into(),
        ua: String::new(),
        assets: vec![],
    };
    assert!(progressive(&plan("#EXTM3U\n#EXTINF:4,\n1.ts\n")));
    assert!(!progressive(&plan(
        "#EXTM3U\n#EXT-X-BYTERANGE:100@0\n1.ts\n"
    )));
}

#[test]
fn playback_caching_defaults_on_and_follows_the_switch() {
    assert!(playback_cache(&json!({})));
    assert!(!playback_cache(
        &json!({"VideoCacheConfig": {"playbackCache": false}})
    ));
}

#[tokio::test]
async fn segment_accepts_a_complete_response_with_content_length() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/part.ts", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let router = Router::new().route("/part.ts", get(|| async { "complete segment" }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("1.ts");

    let (bytes, _) = download_asset(&reqwest::Client::new(), "test", &url, &path)
        .await
        .unwrap();

    assert_eq!(bytes, 16);
    assert_eq!(fs::read(path).await.unwrap(), b"complete segment");
    server.abort();
}

#[test]
fn switched_sources_share_only_confirmed_episode_identity() {
    let mut other = job(false, 700, 0);
    other.year = Some("2026".into());
    other.episode_identity = Some("label:e2".into());
    assert!(other.same_episode(" Ｔ ", Some("2026"), Some("label:e2"), None));
    assert!(!other.same_episode("t", Some("2025"), Some("label:e2"), None));
    assert!(!other.same_episode("t", None, Some("label:e2"), None));
    assert!(!other.same_episode("t", Some("2026"), Some("label:s2e2"), None));
    assert!(!other.same_episode("t", Some("2026"), None, None));
    other.douban_id = Some(123);
    assert!(other.same_episode("t", Some("2026"), Some("label:e2"), Some(123)));
    assert!(!other.same_episode("t", Some("2026"), Some("label:e2"), Some(456)));
}

#[test]
fn playback_prefers_only_the_selected_usable_job() {
    let selected = job(true, 10, 1);
    let mut larger = job(true, 100, 2);
    larger.selection.source = "alternative".into();
    let selection = &selected.selection;
    let mut scope = Scope {
        playback: true,
        preferred_cache_id: Some("chosen".into()),
        ..Default::default()
    };
    assert!(
        selected.preference("chosen", selection, &scope)
            > larger.preference("other", selection, &scope)
    );
    assert!(!larger.preference("chosen", selection, &scope).0);
    assert!(!job(false, 10, 0).preference("chosen", selection, &scope).0);
    scope.failed_cache_id = scope.preferred_cache_id.clone();
    assert!(!selected.preference("chosen", selection, &scope).0);
    scope.failed_cache_id = None;
    scope.playback = false;
    assert!(!selected.preference("chosen", selection, &scope).0);
}

#[test]
fn failed_source_handoff_requires_exact_automatic_unpinned_owner() {
    let mut old = job(false, 700, 1);
    old.automatic = true;
    assert!(old.can_handoff("cache-a", Some("cache-a")));
    assert!(!old.can_handoff("cache-a", Some("unrelated")));
    old.pinned = true;
    assert!(!old.can_handoff("cache-a", Some("cache-a")));
    old.pinned = false;
    old.automatic = false;
    assert!(!old.can_handoff("cache-a", Some("cache-a")));
}
