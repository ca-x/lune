use super::*;

#[derive(Deserialize)]
struct Fixture {
    site: String,
    work: String,
    episode: usize,
    observations: Vec<Observation>,
    expected: Expected,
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
