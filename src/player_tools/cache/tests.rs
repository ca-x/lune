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
