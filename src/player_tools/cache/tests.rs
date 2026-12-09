use super::*;

fn job(ready: bool, bytes: u64, accessed: u64) -> Job {
    Job {
        selection: Selection {
            source: "s".into(),
            video_id: "v".into(),
            episode: 1,
        },
        title: "t".into(),
        extension: "hls".into(),
        source_revision: "r".into(),
        media_revision: "m".into(),
        quality: "medium".into(),
        adult: false,
        assets: vec![],
        bytes,
        part: 0,
        parts: 0,
        size: ready.then_some(bytes),
        ready,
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

#[test]
fn ids_are_fixed_length_hex() {
    assert!(valid_id(&format!("{:032x}", rand::random::<u128>())));
    assert!(!valid_id("../../etc/passwd"));
    assert!(!valid_id("abcd"));
}

#[test]
fn parallel_limit_reads_config_and_clamps_to_active_slots() {
    assert_eq!(
        limits(&json!({})),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, DEFAULT_PER_USER_JOBS)
    );
    assert_eq!(
        limits(&json!({"VideoCacheConfig": {"maxParallelPerUser": 2}})),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, 2)
    );
    assert_eq!(
        limits(&json!({"VideoCacheConfig": {"maxParallelPerUser": 99}})),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, DEFAULT_PER_USER_JOBS)
    );
    assert_eq!(
        limits(&json!({"VideoCacheConfig": {"maxParallelPerUser": 0}})),
        (DEFAULT_LIMIT, DEFAULT_RETENTION_DAYS, DEFAULT_PER_USER_JOBS)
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
