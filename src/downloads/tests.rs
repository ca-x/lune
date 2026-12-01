use super::*;
use crate::qbittorrent::QBittorrent;
use rutis::host::CtxHost;

#[tokio::test]
async fn registered_qbittorrent_tracks_its_rutis_lifetime() {
    let root = Ctx::root_with(tokio::runtime::Handle::current());
    let registry = Downloads::default();
    root.provide(registry.clone()).expect("provide registry");
    assert!(registry.plugins().is_empty());

    let mounted = root.plugin(QBittorrent);
    (&mounted).await.expect("mount qBittorrent");
    let original = registry
        .0
        .lock()
        .unwrap()
        .get("qbittorrent")
        .unwrap()
        .clone();
    assert!(registry.current(&original));
    let entries = serde_json::to_value(registry.plugins()).expect("plugin entries");
    assert_eq!(entries.as_array().unwrap().len(), 1);
    assert_eq!(entries[0]["id"], "qbittorrent");
    assert_eq!(entries[0]["kind"], "tool");
    assert!(install(&root, Arc::new(QBittorrent)).is_err());
    assert_eq!(
        serde_json::to_value(registry.plugins()).expect("plugin entries"),
        entries
    );

    mounted.dispose().await.expect("dispose qBittorrent");
    assert!(registry.plugins().is_empty());
    assert!(!registry.current(&original));
    root.plugin(QBittorrent).await.expect("remount qBittorrent");
    assert!(!registry.current(&original));
    assert_eq!(
        serde_json::to_value(registry.plugins()).expect("plugin entries"),
        entries
    );
    root.shutdown().await.expect("shutdown runtime");
    assert!(registry.plugins().is_empty());
}

#[tokio::test]
async fn qbittorrent_restarts_when_the_download_registry_is_replaced() {
    let root = Ctx::root_with(tokio::runtime::Handle::current());
    let first = Downloads::default();
    let handle = root.provide(first.clone()).expect("initial registry");
    let plugin = root.plugin(QBittorrent);
    (&plugin).await.expect("initial registration");
    assert_eq!(first.plugins().len(), 1);

    handle.dispose().await.expect("withdraw registry service");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !first.plugins().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("dependent plugin cleanup removed the old entry");
    let next = Downloads::default();
    root.provide(next.clone()).expect("replacement registry");
    tokio::time::timeout(std::time::Duration::from_secs(5), async { (&plugin).await })
        .await
        .expect("dependent plugin restarted")
        .expect("registration succeeded");
    assert_eq!(next.plugins().len(), 1);
    assert!(first.plugins().is_empty());
    root.shutdown().await.expect("shutdown runtime");
    assert!(next.plugins().is_empty());
}
