use super::*;
use axum::{
    body::to_bytes,
    http::{HeaderMap, Method, header},
};
use librqbit::{
    CreateTorrentOptions, ListenerOptions, create_torrent, spawn_utils::BlockingSpawner,
};
use std::net::Ipv4Addr;
use tempfile::tempdir;
use tokio::time::timeout;

// Original synthetic VP8 color bars, generated once. Neither the tests nor the server
// invoke an encoder, tracker, torrent client or other executable.
const PATTERN: &[u8] = include_bytes!("testdata/pattern.webm");

async fn loopback_job(
    player: &MagnetPlayer,
    owner: &str,
    magnet: &str,
    peer: SocketAddr,
) -> Arc<Job> {
    let job = player
        .registry
        .lock()
        .await
        .admit(owner.to_owned(), String::new())
        .unwrap();
    tokio::spawn(run(
        Arc::downgrade(&player.registry),
        job.clone(),
        player.cache.clone(),
        Source::parse(magnet).unwrap(),
        Some(peer),
    ));
    job
}

async fn seed_pattern() -> (tempfile::TempDir, Arc<Session>, String) {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("pattern.webm"), PATTERN).unwrap();
    std::fs::write(
        dir.path().join("notes.txt"),
        b"original test-pattern fixture",
    )
    .unwrap();
    let torrent = create_torrent(
        dir.path(),
        CreateTorrentOptions {
            piece_length: Some(16384),
            ..Default::default()
        },
        &BlockingSpawner::new(2),
    )
    .await
    .unwrap();
    let seeder = Session::new_with_opts(
        dir.path().into(),
        SessionOptions {
            dht: None,
            disable_trackers: true,
            disable_local_service_discovery: true,
            listen: Some(ListenerOptions {
                listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                ipv4_only: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(
            AddTorrent::from_bytes(torrent.as_bytes().unwrap()),
            Some(AddTorrentOptions {
                overwrite: true,
                output_folder: Some(dir.path().to_str().unwrap().to_owned()),
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .into_handle()
        .unwrap();
    seed.wait_until_completed().await.unwrap();
    (dir, seeder, torrent.as_magnet().to_string())
}

async fn ready(job: &Job) -> Snapshot {
    timeout(Duration::from_secs(25), async {
        let view = loop {
            let s = job.snapshot();
            if s.status != "resolving" {
                break s;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(view.status, "ready", "{:?}", view.error);
        view
    })
    .await
    .expect("local metadata timed out")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn loopback_video_seek_and_account_cancellation() {
    timeout(Duration::from_secs(55), async {
        let (_dir, seeder, magnet) = seed_pattern().await;
        let player = MagnetPlayer::default();
        let peer = seeder.listen_addr().unwrap();
        let job = loopback_job(&player, "alice", &magnet, peer).await;
        let view = ready(&job).await;
        assert_eq!(view.files.len(), 1);
        let video = &view.files[0];
        assert_eq!(video.mime, "video/webm");
        assert_eq!(video.size, PATTERN.len() as u64);
        assert_eq!(view.downloaded_bytes, 0, "no background payload download");
        assert!(player.registry.lock().await.owned(&job.id, "bob").is_err());
        let head = http::media(job.clone(), video.index, Method::HEAD, &HeaderMap::new())
            .await
            .unwrap();
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            PATTERN.len().to_string()
        );
        assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
        for (range, start, end) in [
            ("bytes=-17", PATTERN.len() - 17, PATTERN.len() - 1),
            ("bytes=16200-16900", 16200, 16900),
            ("bytes=113-", 113, PATTERN.len() - 1),
            ("bytes=0-0", 0, 0),
        ] {
            let mut h = HeaderMap::new();
            h.insert(header::RANGE, range.parse().unwrap());
            let r = http::media(job.clone(), video.index, Method::GET, &h)
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                r.headers()[header::CONTENT_RANGE],
                format!("bytes {start}-{end}/{}", PATTERN.len())
            );
            assert_eq!(
                r.headers()[header::CONTENT_LENGTH],
                (end - start + 1).to_string()
            );
            assert_eq!(
                &to_bytes(r.into_body(), PATTERN.len()).await.unwrap()[..],
                &PATTERN[start..=end]
            );
        }
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, "bytes=99999999-".parse().unwrap());
        let range_error = http::media(job.clone(), video.index, Method::GET, &h)
            .await
            .unwrap();
        assert_eq!(range_error.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            range_error.headers()[header::CONTENT_RANGE],
            format!("bytes */{}", PATTERN.len())
        );
        // Hold a response across disable. Even verified bytes already queued must stop.
        let open = http::media(job.clone(), video.index, Method::GET, &HeaderMap::new())
            .await
            .unwrap();
        let resolving = "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let pending = loopback_job(&player, "alice", resolving, peer).await;
        let other = loopback_job(&player, "bob", resolving, peer).await;
        assert!(
            player
                .registry
                .lock()
                .await
                .admit("alice".into(), String::new())
                .is_err()
        );
        player.stop_account("alice").await;
        assert!(pending.done.is_cancelled() && job.done.is_cancelled());
        assert!(
            player
                .registry
                .lock()
                .await
                .owned(&job.id, "alice")
                .is_err()
        );
        assert!(to_bytes(open.into_body(), PATTERN.len()).await.is_err());
        assert!(!other.stop.is_cancelled());
        player.shutdown().await;
        assert!(other.done.is_cancelled());
        assert!(player.registry.lock().await.jobs.is_empty());
        assert!(player.cache.is_empty());
        seeder.stop().await;
    })
    .await
    .expect("loopback playback completed before deadline");
}

#[test]
fn bounds_admission_before_spawning_metadata_tasks() {
    let mut registry = Registry::default();
    for i in 0..MAX_JOBS {
        registry
            .admit(format!("viewer-{i}"), String::new())
            .unwrap();
    }
    assert!(matches!(
        registry.admit("extra".into(), String::new()),
        Err(Error(StatusCode::TOO_MANY_REQUESTS, _))
    ));
}

mod access;
