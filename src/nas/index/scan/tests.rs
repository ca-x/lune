use super::*;
fn sample() -> Source {
    Source {
        id: "test".into(),
        name: "Library".into(),
        kind: "mount".into(),
        address: ".".into(),
        username: String::new(),
        password: String::new(),
    }
}
fn entry(path: &str, dir: bool) -> Entry {
    Entry {
        path: path.into(),
        is_dir: dir,
        size: if dir { 0 } else { 12 },
        modified: "stable".into(),
    }
}
async fn fixture(s: &Source, ns: &str) -> Vec<file::Model> {
    collect(s, ns, &|parent| async move {
        Ok(match parent.as_str() {
            "" => vec![
                entry("电影", true),
                entry("sound.flac", false),
                entry("note.txt", false),
            ],
            "电影" => vec![entry("电影/100%_[douban-123].mkv", false)],
            _ => panic!(),
        })
    })
    .await
    .unwrap()
}
async fn contracts(db: DatabaseConnection) -> Result<(), Error> {
    let s = sample();
    create_source(&db, &s).await?;
    let (ns, first) = begin(&db, &s).await?;
    assert!(begin(&db, &s).await.is_err());
    let files = fixture(&s, &ns).await;
    assert_eq!(publish(&db, &s.id, &first, files.clone()).await?.added, 3);
    let listing = page(&db, &s.id, None, "", 0, 1, BrowseMode::All).await?;
    let directories = page(&db, &s.id, None, "", 0, 5, BrowseMode::Folders).await?;
    assert_eq!(directories.total, 1);
    assert_eq!(directories.items[0].kind, "folder");
    assert_eq!((listing.items.len(), listing.total), (1, 2));
    let folder = opaque(&ns, "电影");
    let id = opaque(&ns, "电影/100%_[douban-123].mkv");
    let trail = folder_path(&db, &s.id, &folder).await?;
    assert_eq!(trail.len(), 1);
    assert_eq!((&trail[0].id, trail[0].name.as_str()), (&folder, "电影"));
    assert!(folder_path(&db, &s.id, &id).await.is_err());
    assert_eq!(
        page(&db, &s.id, Some(&folder), "", 0, 5, BrowseMode::All)
            .await?
            .items[0]
            .id,
        id
    );
    assert_eq!(
        page(&db, &s.id, None, "%_", 0, 5, BrowseMode::All)
            .await?
            .total,
        1
    );
    assert_eq!(
        item(&db, &s.id, &id).await?.douban_id.as_deref(),
        Some("123")
    );
    let (_, second) = begin(&db, &s).await?;
    let tx = begin_write(&db).await?;
    write_match(&tx, &s.id, &id, Some("2468")).await?;
    tx.commit().await?;
    let counts = publish(&db, &s.id, &second, files.clone()).await?;
    assert_eq!(
        (
            counts.added,
            counts.updated,
            counts.removed,
            counts.unchanged
        ),
        (0, 0, 0, 3)
    );
    assert_eq!(
        item(&db, &s.id, &id).await?.douban_id.as_deref(),
        Some("2468")
    );
    let tx = begin_write(&db).await?;
    write_match(&tx, &s.id, &id, None).await?;
    tx.commit().await?;
    let (ns, old) = begin(&db, &s).await?;
    let fail = collect(&s, &ns, &|parent| async move {
        if parent.is_empty() {
            Ok(vec![entry("电影", true)])
        } else {
            Err(invalid())
        }
    })
    .await;
    assert!(fail.is_err());
    assert_eq!(
        page(&db, &s.id, None, "", 0, 10, BrowseMode::All)
            .await?
            .total,
        2
    );
    let tx = db.begin().await?;
    let backup = export(&tx).await?;
    restore(&tx, backup).await?;
    tx.commit().await?;
    assert!(publish(&db, &s.id, &old, Vec::new()).await.is_err());
    assert!(item_by_id(&db, &id).await?.match_overridden);
    assert!(item_by_id(&db, &id).await?.douban_id.is_none());
    let (_, trim) = begin(&db, &s).await?;
    let mut smaller = files.clone();
    smaller.retain(|f| f.kind != "audio");
    assert_eq!(publish(&db, &s.id, &trim, smaller).await?.removed, 1);
    let mut moved = s.clone();
    moved.address = "other".into();
    let (_, before_move) = begin(&db, &s).await?;
    put_source_if(&db, &s, &moved).await?;
    assert!(
        publish(&db, &s.id, &before_move, files.clone())
            .await
            .is_err()
    );
    assert!(item_by_id(&db, &id).await.is_err());
    let (changed, obsolete) = begin(&db, &moved).await?;
    assert_ne!(ns, changed);
    delete_source(&db, &moved.id).await?;
    assert!(put_source_if(&db, &s, &moved).await.is_err());
    create_source(&db, &moved).await?;
    assert!(publish(&db, &s.id, &obsolete, files).await.is_err());
    assert_eq!(
        page(&db, &s.id, None, "", 0, 5, BrowseMode::All)
            .await?
            .total,
        0
    );
    delete_source(&db, &s.id).await?;

    let smb = Source {
        id: "smb-source".into(),
        name: "SMB library".into(),
        kind: "smb".into(),
        address: "smb://nas.example:1445/Media/电影+Archive".into(),
        username: r"WORKGROUP\reader".into(),
        password: nonce(),
    };
    create_source(&db, &smb).await?;
    let tx = db.begin().await?;
    let bytes = serde_json::to_vec(&export(&tx).await?).unwrap();
    tx.commit().await?;
    delete_source(&db, &smb.id).await?;
    let tx = db.begin().await?;
    restore(&tx, serde_json::from_slice(&bytes).unwrap()).await?;
    tx.commit().await?;
    assert!(source(&db, &smb.id).await? == smb);
    let public = serde_json::to_value(public_sources(&db).await?).unwrap();
    assert_eq!(public, serde_json::json!([{"id":smb.id,"name":smb.name}]));
    delete_source(&db, &smb.id).await?;
    Ok(())
}
#[tokio::test]
async fn sqlite_nas_catalog_contract() {
    contracts(crate::storage::connect("sqlite::memory:").await.unwrap())
        .await
        .unwrap();
}
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn postgres_nas_catalog_contract() {
    let url = std::env::var("LUNE_TEST_POSTGRES_URL").unwrap();
    contracts(crate::storage::connect(&url).await.unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn traversal_polls_sibling_directories_concurrently() {
    let barrier = tokio::sync::Barrier::new(4);
    let s = sample();
    let barrier = &barrier;
    let list = |p: String| async move {
        if p.is_empty() {
            return Ok((0..4).map(|i| entry(&format!("dir{i}"), true)).collect());
        }
        barrier.wait().await;
        Ok(vec![entry(&format!("{p}/track.flac"), false)])
    };
    let files = tokio::time::timeout(Duration::from_secs(5), collect(&s, "namespace", &list))
        .await
        .expect("all four directories are in flight")
        .unwrap();
    assert_eq!(files.len(), 8);
}

#[tokio::test]
async fn concurrent_sqlite_writers_return_a_scan_conflict() -> Result<(), Error> {
    let path = std::env::temp_dir().join(format!("lune-nas-{}.db", nonce()));
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let db = crate::storage::connect(&url).await.unwrap();
    let peer = crate::storage::connect(&url).await.unwrap();
    let s = sample();
    create_source(&db, &s).await?;
    for _ in 0..8 {
        let (a, b) = tokio::join!(begin(&db, &s), begin(&peer, &s));
        let (ticket, conflict) = match (a, b) {
            (Ok((_, ticket)), Err(err)) | (Err(err), Ok((_, ticket))) => (ticket, err),
            _ => panic!("only one connection may claim the source"),
        };
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        publish(&db, &s.id, &ticket, Vec::new()).await?;
    }
    db.close().await?;
    peer.close().await?;
    std::fs::remove_file(path).unwrap();
    Ok(())
}

#[tokio::test]
async fn interrupted_lease_is_reclaimable_and_invalid_restore_preserves_rows() -> Result<(), Error>
{
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    let s = sample();
    create_source(&db, &s).await?;
    let (ns, first) = begin(&db, &s).await?;
    publish(&db, &s.id, &first, fixture(&s, &ns).await).await?;
    let (_, lost) = begin(&db, &s).await?;
    origin::Entity::update_many()
        .col_expr(origin::Column::Started, Expr::value(now() - LEASE_MS - 1))
        .filter(origin::Column::Id.eq(&s.id))
        .exec(&db)
        .await?;
    let interrupted = scan_status(&db, &s.id).await?;
    assert_eq!(interrupted.state, "failed");
    assert_eq!(interrupted.last_error.as_deref(), Some("interrupted"));
    assert_eq!(interrupted.counts.added, 3);
    let (_, replacement) = begin(&db, &s).await?;
    assert!(publish(&db, &s.id, &lost, Vec::new()).await.is_err());
    publish(&db, &s.id, &replacement, fixture(&s, &ns).await).await?;
    let tx = db.begin().await?;
    let mut bad = serde_json::to_value(export(&tx).await?).unwrap();
    bad["items"][0]["id"] = serde_json::json!("mismatched");
    assert!(
        restore(&tx, serde_json::from_value(bad).unwrap())
            .await
            .is_err()
    );
    tx.rollback().await?;
    assert_eq!(
        page(&db, &s.id, None, "", 0, 10, BrowseMode::All)
            .await?
            .total,
        2
    );
    assert_eq!(scan_status(&db, &s.id).await?.counts.unchanged, 3);
    Ok(())
}
