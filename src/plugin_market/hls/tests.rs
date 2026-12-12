use super::*;

#[tokio::test]
async fn ignored_range_stops_at_prefix_and_matches_partial_content() {
    let blocks = stream::iter([
        Ok::<_, std::io::Error>(vec![0x47; PREFIX_BYTES - 10]),
        Ok(vec![0x47; 128]),
    ])
    .chain(stream::pending());
    let full = axum::http::Response::builder()
        .header(header::CONTENT_LENGTH, "123456")
        .body(reqwest::Body::wrap_stream(blocks))
        .unwrap();
    let probe = tokio::time::timeout(Duration::from_secs(1), read_probe(full.into()))
        .await
        .unwrap()
        .unwrap();
    let partial = |length| {
        axum::http::Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, "bytes 0-65535/123456")
            .body(vec![0x47u8; length])
            .unwrap()
            .into()
    };
    let expected = read_probe(partial(PREFIX_BYTES)).await.unwrap();
    assert_eq!(probe.size, expected.size);
    assert_eq!(probe.prefix, expected.prefix);
    assert!(read_probe(partial(PREFIX_BYTES - 1)).await.is_none());
    assert!(read_probe(partial(PREFIX_BYTES + 1)).await.is_none());
}

#[test]
fn range_ignored_and_partial_responses_use_the_same_fingerprint_size() {
    let mut headers = HeaderMap::new();
    assert_eq!(probe_size(StatusCode::OK, &headers), None);
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("123456"));
    assert_eq!(probe_size(StatusCode::OK, &headers), Some(123456));
    headers.insert(
        header::CONTENT_RANGE,
        HeaderValue::from_static("Bytes 0-65535/123456"),
    );
    assert_eq!(probe_size(StatusCode::OK, &headers), None);
    assert_eq!(probe_size(StatusCode::PARTIAL_CONTENT, &headers), None);
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("65536"));
    assert_eq!(
        probe_size(StatusCode::PARTIAL_CONTENT, &headers),
        Some(123456)
    );
    headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    assert_eq!(probe_size(StatusCode::PARTIAL_CONTENT, &headers), None);
    headers.clear();
    headers.insert(
        header::CONTENT_RANGE,
        HeaderValue::from_static("bytes 1-65536/123456"),
    );
    assert_eq!(probe_size(StatusCode::PARTIAL_CONTENT, &headers), None);
}

#[derive(Deserialize)]
struct Fixture {
    site: String,
    work: String,
    episode: usize,
    segments: Vec<Segment>,
    observations: Vec<Observation>,
    expected: Expected,
}

#[derive(Deserialize)]
struct Segment {
    index: usize,
    duration: f64,
    discontinuity: bool,
    pts90k: u64,
    total_size: u64,
    sps: String,
}

impl Segment {
    fn synthetic_probe(&self, tagged: bool, offset: u64) -> Probe {
        let pts = self.pts90k + offset;
        let mut packet = vec![
            0x47,
            0x41,
            0,
            0x10,
            0,
            0,
            1,
            0xe0,
            0,
            0,
            0x80,
            0x80,
            5,
            0x21 | ((pts >> 29) as u8 & 14),
            (pts >> 22) as u8,
            1 | ((pts >> 14) as u8 & 254),
            (pts >> 7) as u8,
            1 | (pts << 1) as u8,
            0,
            0,
            1,
        ];
        packet.extend(
            (0..self.sps.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&self.sps[index..index + 2], 16).unwrap()),
        );
        packet.extend([0, 0, 1, 0x68]);
        packet.resize(188, 0xff);
        let mut bytes = Vec::with_capacity(PREFIX_BYTES);
        if tagged {
            bytes.extend_from_slice(b"ID3\x04\0\0\0\0\0\x05hello");
        }
        bytes.extend(packet.into_iter().cycle().take(PREFIX_BYTES - bytes.len()));
        Probe {
            size: self.total_size,
            prefix: STANDARD.encode(bytes),
        }
    }
}

#[test]
#[ignore = "requires a local HLS plugin via LUNE_TEST_HLS_LEARNING_LIBRARY"]
fn replay_captured_splices_through_plugin_with_and_without_id3() {
    use std::fmt::Write;
    let path = std::env::var_os("LUNE_TEST_HLS_LEARNING_LIBRARY").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::plugin_market::Runtime::load_dir(directory.path().to_owned());
    runtime.local_hls_fixture(&std::fs::read(path).unwrap());
    let plugin = runtime.module(crate::plugin_market::HLS, true).unwrap();
    let isolated = serde_json::from_str(include_str!("fixtures/58588.json")).unwrap();
    for fixture in replay().into_iter().chain([isolated]) {
        let mut playlist = String::from("#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n");
        let segments: BTreeMap<_, _> = fixture
            .segments
            .iter()
            .map(|segment| (segment.index, segment))
            .collect();
        for index in 0..600 {
            let segment = segments.get(&index);
            if segment.is_some_and(|segment| segment.discontinuity) {
                playlist.push_str("#EXT-X-DISCONTINUITY\n");
            }
            let duration = segment.map_or(4.0, |segment| segment.duration);
            writeln!(playlist, "#EXTINF:{duration},\npart{index}.ts").unwrap();
        }
        playlist.push_str("#EXT-X-ENDLIST\n");
        let plan = plugin.probe_plan(&playlist).unwrap();
        assert!(plan.targets.keys().eq(segments.keys()));
        for tagged in [false, true] {
            let mut probes: BTreeMap<_, _> = fixture
                .segments
                .iter()
                .map(|segment| (segment.index, segment.synthetic_probe(tagged, 0)))
                .collect();
            let observe = |data: &BTreeMap<usize, Probe>| {
                plugin
                    .observe(&playlist, &serde_json::to_string(data).unwrap())
                    .unwrap()
            };
            let events = observe(&probes);
            let library = Library::default();
            let ranges = library.decision(&events);
            let expected = &fixture.expected.confirmed;
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.passed)
                    .map(|event| (event.start, event.end))
                    .collect::<Vec<_>>(),
                *expected
            );
            assert_eq!(
                ranges,
                if expected.len() == 1 {
                    vec![]
                } else {
                    expected.clone()
                }
            );
            let filtered = plugin.clean_observed(&playlist, "https://cdn.test/index.m3u8", &ranges);
            let kept = filtered
                .as_deref()
                .unwrap_or(&playlist)
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect::<Vec<_>>();
            let original = (0..600)
                .filter(|index| {
                    !ranges
                        .iter()
                        .any(|&(start, end)| (start..end).contains(index))
                })
                .map(|index| format!("part{index}.ts"))
                .collect::<Vec<_>>();
            assert_eq!(kept, original);
            let (start, end) = expected[0];
            let withheld = probes.remove(&start).unwrap();
            assert!(library.decision(&observe(&probes)).is_empty());
            probes.insert(start, withheld);
            for index in [end, end + 1] {
                probes.insert(index, segments[&index].synthetic_probe(tagged, 45000));
            }
            let negative = observe(&probes);
            assert!(
                negative
                    .iter()
                    .any(|event| event.start == start && !event.passed)
            );
            assert!(library.decision(&negative).is_empty());
        }
    }
}
#[derive(Deserialize)]
struct Expected {
    empty: Vec<(usize, usize)>,
    confirmed: Vec<(usize, usize)>,
}

fn replay() -> [Fixture; 4] {
    [
        include_str!("fixtures/97846.json"),
        include_str!("fixtures/99805.json"),
        include_str!("fixtures/7466.json"),
        include_str!("fixtures/7474.json"),
    ]
    .map(|input| serde_json::from_str(input).unwrap())
}
impl Fixture {
    fn identity(&self) -> Episode {
        Episode {
            work: self.work.clone(),
            number: self.episode,
        }
    }
}

#[test]
fn cross_work_replay_is_order_independent_and_third_commit_takes_effect() {
    let samples = replay();
    let mut permutations = 0;
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    let order = [a, b, c, d];
                    if order.iter().collect::<BTreeSet<_>>().len() != 4 {
                        continue;
                    }
                    permutations += 1;
                    let mut library = Library::default();
                    for (i, index) in order.into_iter().enumerate() {
                        let sample = &samples[index];
                        assert_eq!(sample.site, "site-A");
                        library.record(&sample.identity(), &sample.observations);
                        assert_eq!(
                            library.decision(&sample.observations),
                            if i < 2 {
                                sample.expected.empty.clone()
                            } else {
                                sample.expected.confirmed.clone()
                            }
                        );
                    }
                    assert_eq!(
                        library.0.values().filter(|rule| rule.confirmed()).count(),
                        2
                    );
                }
            }
        }
    }
    assert_eq!(permutations, 24);
}

#[test]
fn same_work_retries_do_not_inflate_evidence_and_groups_confirm_independently() {
    let [one, two, three, four] = replay();
    let mut library = Library::default();
    library.record(&one.identity(), &one.observations);
    library.record(&two.identity(), &two.observations);
    assert!(!library.record(&one.identity(), &three.observations));
    assert!(!library.record(&two.identity(), &four.observations));
    assert!(library.decision(&two.observations).is_empty());
    // Its group A's prefix is unchanged, but a different total size produces a distinct key.
    let mut changed = three.observations.clone();
    changed[0].fingerprint = "1".repeat(64);
    library.record(&three.identity(), &changed);
    assert_eq!(library.decision(&three.observations), vec![(424, 428)]);
    library.record(&four.identity(), &four.observations[..1]);
    assert_eq!(
        library.decision(&one.observations),
        vec![(89, 94), (424, 428)]
    );
}

#[test]
fn first_play_uses_matching_splices_and_respects_counterexamples() {
    let [sample, ..] = replay();
    let episode = sample.identity();
    let mut events = sample.observations;
    let expected = vec![(89, 94), (424, 428)];
    let mut library = Library::default();
    let encoding = "1".repeat(64);
    events[0].encoding = Some(encoding.clone());
    events[1].encoding = Some("2".repeat(64));
    assert!(library.decision(&events).is_empty());
    events[1].encoding = Some(encoding);
    assert!(library.decision(&events[..1]).is_empty());
    assert_eq!(library.decision(&events), expected);
    assert!(library.record(&episode, &events));
    assert!(library.0.values().all(|rule| !rule.confirmed()));
    assert_eq!(library.decision(&events), expected);

    let mut counterexample = events[0].clone();
    counterexample.passed = false;
    counterexample.pts_error = 0.5;
    let shapes = [events[0].shape, events[1].shape];
    let previous = library.revision(&shapes);
    assert!(library.record(&episode, &[counterexample]));
    assert_ne!(library.revision(&shapes), previous);
    assert!(library.decision(&events).is_empty());
}

#[test]
fn unrelated_shapes_keep_cache_revision_and_splice_failure_revokes_only_its_group() {
    let samples = replay();
    let mut library = Library::default();
    let a = samples[0].observations[0].shape;
    let b = samples[0].observations[1].shape;
    let unknown = 99999;
    let original = [a, b, unknown].map(|shape| library.revision(&[shape]));
    for sample in &samples[..3] {
        library.record(&sample.identity(), &sample.observations);
    }
    let learned = [a, b, unknown].map(|shape| library.revision(&[shape]));
    assert_ne!(learned[0], original[0]);
    assert_ne!(learned[1], original[1]);
    assert_eq!(learned[2], original[2]);
    let mut fail = samples[3].observations[0].clone();
    fail.passed = false;
    fail.pts_error = 0.50;
    library.record(&samples[3].identity(), &[fail]);
    assert_ne!(library.revision(&[a]), learned[0]);
    assert_eq!(library.revision(&[b]), learned[1]);
    assert_eq!(library.decision(&samples[0].observations), vec![(424, 428)]);
}

#[test]
fn isolated_splice_remains_unlearned() {
    let source: Fixture = serde_json::from_str(include_str!("fixtures/58588.json")).unwrap();
    assert_eq!(source.observations.len(), 1);
    let mut library = Library::default();
    assert!(!library.record(&source.identity(), &source.observations));
    assert!(library.decision(&source.observations).is_empty());
}

#[tokio::test]
async fn concurrent_retries_commit_one_evidence_per_work_and_read_the_new_snapshot() {
    use sea_orm::{ActiveModelTrait, Set};
    let db = storage::connect("sqlite::memory:").await.unwrap();
    storage::entities::viewer::ActiveModel {
        username: Set("viewer".into()),
        hash: Set(String::new()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let [one, two, three, _] = replay();
    let key = library_key("site-A", "revision");
    for row in [one, two] {
        let snapshot = record(&db, "viewer", &key, &row.identity(), &row.observations)
            .await
            .unwrap();
        assert!(snapshot.decision(&row.observations).is_empty());
    }
    let third = three.identity();
    let retries = (0..10).map(|_| record(&db, "viewer", &key, &third, &three.observations));
    for result in futures_util::future::join_all(retries).await {
        assert_eq!(
            result.unwrap().decision(&three.observations),
            three.expected.confirmed
        );
    }
    let snapshot = load(&db, "viewer", &key).await.unwrap();
    assert_eq!(snapshot.0.len(), 2);
    assert!(snapshot.0.values().all(|rule| rule.works.len() == 3));
}
