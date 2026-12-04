use super::*;
use axum::http::HeaderMap;
use protocol::{Command, Connection};
use sea_orm::{ActiveModelTrait, Set, TransactionTrait};

fn room() -> Room {
    Room::new("Movie night".into(), "host", "host")
}
fn join(room: &mut Room, user: &str) -> Connection {
    room.join(user, user, &json!([])).unwrap()
}
fn apply(room: &mut Room, peer: &Connection, cmd: Value) -> Result<(), &'static str> {
    room.handle(&peer.id, serde_json::from_value::<Command>(cmd).unwrap())
}
fn next(peer: &mut Connection, kind: &str) -> Value {
    while let Ok(event) = peer.inbox.try_recv() {
        let value: Value = serde_json::from_str(&event).unwrap();
        if value["type"] == kind {
            return value;
        }
    }
    panic!("missing {kind} frame");
}
fn playback() -> Value {
    json!({"type":"playback","playback":{"url":"https://example.test/video.mp4","title":"Film","position":42.0,"playing":true}})
}

#[test]
fn origin_includes_scheme_host_and_port() {
    use crate::request_origin::SiteOrigin;
    fn check(origin: &str, host: &str, proxy: Option<&str>, configured: Option<&str>) -> bool {
        let mut headers = HeaderMap::new();
        headers.insert("origin", origin.parse().unwrap());
        headers.insert("host", host.parse().unwrap());
        if let Some(proto) = proxy {
            headers.insert("x-forwarded-proto", proto.parse().unwrap());
        }
        same_origin(&headers, SiteOrigin::Configured(configured))
    }
    assert!(check("http://localhost:3000", "localhost:3000", None, None));
    assert!(check(
        "https://home.test",
        "home.test:443",
        Some("https"),
        None
    ));
    assert!(check(
        "https://home.test",
        "internal:80",
        None,
        Some("https://home.test")
    ));
    assert!(!check("http://home.test", "home.test", Some("https"), None));
    assert!(!check(
        "https://home.test:444",
        "home.test",
        Some("https"),
        None
    ));
    assert!(!check(
        "https://other.test",
        "home.test",
        Some("https"),
        None
    ));
    assert!(!check("null", "home.test", None, None));
    assert!(!same_origin(
        &HeaderMap::new(),
        SiteOrigin::Configured(None)
    ));
}
#[test]
fn session_identity_owns_playback_and_screen() {
    let mut r = room();
    let host = join(&mut r, "host");
    let member = join(&mut r, "member");
    assert_eq!(apply(&mut r, &member, playback()), Err("host_only"));
    assert_eq!(
        apply(
            &mut r,
            &member,
            json!({"type":"media","screen":true,"mic":false})
        ),
        Err("host_only")
    );
    let offer = json!({"type":"signal","from":host.id,"to":host.id,"channel":"screen","call":"a","data":{"type":"offer","sdp":"test"}});
    assert_eq!(apply(&mut r, &member, offer), Err("host_only"));
    apply(&mut r, &host, playback()).unwrap();
    r.leave(&host.id);
    let mut rejoined = join(&mut r, "host");
    let snap = next(&mut rejoined, "snapshot");
    assert_eq!(snap["playback"]["playing"], false);
    assert!(snap["playback"]["position"].as_f64().unwrap() >= 42.0);
    assert_eq!(snap["host"], "host");
}
#[test]
fn reconnect_invalidates_previous_connection_and_restores_chat() {
    let mut r = room();
    let first = join(&mut r, "host");
    apply(
        &mut r,
        &first,
        json!({"type":"chat","text":"  hello  ","name":"fake"}),
    )
    .unwrap();
    let mut second = join(&mut r, "host");
    let snapshot = next(&mut second, "snapshot");
    assert_eq!(*first.cancel.borrow(), "replaced");
    assert_eq!(apply(&mut r, &first, playback()), Err("replaced"));
    r.leave(&first.id);
    assert_eq!(r.peers.len(), 1);
    assert_eq!(snapshot["chat"][0]["name"], "host");
    assert_eq!(snapshot["chat"][0]["text"], "hello");
}

#[tokio::test]
async fn rename_updates_presence_and_new_chat_for_connected_accounts() {
    let rooms = Rooms::default();
    let mut room = Room::new("Movie night".into(), "host", "old_host");
    room.gate = admission::Gate::new("room", "test").unwrap();
    let mut host = room.join("host", "old_host", &json!([])).unwrap();
    let mut guest = join(&mut room, "guest");
    apply(&mut room, &host, json!({"type":"chat","text":"before"})).unwrap();
    for connection in [&mut host, &mut guest] {
        assert_eq!(next(connection, "chat")["message"]["name"], "old_host");
    }
    rooms.lock().insert("room".into(), room);

    rooms
        .prepare_name_update()
        .await
        .publish("host", "new_host");
    let host_peer = json!({
        "id":host.id, "name":"new_host", "isHost":true, "mic":false, "screen":false
    });
    let guest_peer = json!({
        "id":guest.id, "name":"guest", "isHost":false, "mic":false, "screen":false
    });
    for connection in [&mut host, &mut guest] {
        let update = next(connection, "peers");
        assert_eq!(update["host"], "new_host");
        let peers = update["peers"].as_array().unwrap();
        assert!(peers.contains(&host_peer));
        assert!(peers.contains(&guest_peer));
    }

    let mut registry = rooms.lock();
    let room = registry.get_mut("room").unwrap();
    assert!(room.allows("host", "unadmitted"));
    assert!(!room.allows("new_host", "unadmitted"));
    apply(room, &host, playback()).unwrap();
    assert_eq!(apply(room, &guest, playback()), Err("host_only"));
    apply(room, &host, json!({"type":"chat","text":"after"})).unwrap();
    assert_eq!(next(&mut guest, "chat")["message"]["name"], "new_host");

    let mut rejoined = room.join("host", "new_host", &json!([])).unwrap();
    assert_eq!(*host.cancel.borrow(), "replaced");
    let snapshot = next(&mut rejoined, "snapshot");
    assert_eq!(snapshot["chat"][0]["name"], "old_host");
    assert_eq!(snapshot["chat"][1]["name"], "new_host");
}

#[tokio::test]
async fn queued_renames_publish_before_a_join_reads_the_login_name() {
    use std::{future::poll_fn, pin::pin, task::Poll};

    async fn commit(db: &DatabaseConnection, update: LoginNameUpdate<'_>, name: &str) {
        let tx = db.begin().await.unwrap();
        viewer::ActiveModel {
            username: Set("host".into()),
            login_name: Set(Some(name.into())),
            ..Default::default()
        }
        .update(&tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        update.publish("host", name);
    }

    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    viewer::ActiveModel {
        username: Set("host".into()),
        hash: Set("test-hash".into()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let rooms = Rooms::default();
    rooms.lock().insert("room".into(), room());

    let first = rooms.prepare_name_update().await;
    let mut second = pin!(rooms.prepare_name_update());
    let mut join = pin!(rooms.with_login_name(&db, "host", |name| {
        rooms
            .lock()
            .get_mut("room")
            .unwrap()
            .join("host", name, &json!([]))
            .unwrap()
    }));
    poll_fn(|cx| {
        assert!(second.as_mut().poll(cx).is_pending());
        assert!(join.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;

    commit(&db, first, "first_host").await;
    commit(&db, second.await, "latest_host").await;
    let snapshot = next(&mut join.await.unwrap(), "snapshot");
    assert_eq!(snapshot["host"], "latest_host");
    assert_eq!(snapshot["peers"][0]["name"], "latest_host");
}

#[test]
fn only_addressed_peers_receive_signals_and_host_slot_is_reserved() {
    let mut r = room();
    let mut peers: Vec<_> = (0..11).map(|n| join(&mut r, &format!("p{n}"))).collect();
    assert_eq!(
        r.join("overflow", "overflow", &json!([])).err(),
        Some("room_full")
    );
    let host = join(&mut r, "host");
    apply(
        &mut r,
        &host,
        json!({"type":"media","mic":false,"screen":true}),
    )
    .unwrap();
    apply(&mut r,&host,json!({"type":"signal","to":peers[0].id,"channel":"screen","call":"a","data":{"type":"offer","sdp":"test"}})).unwrap();
    assert_eq!(next(&mut peers[0], "signal")["from"], host.id);
    while let Ok(event) = peers[1].inbox.try_recv() {
        assert_ne!(
            serde_json::from_str::<Value>(&event).unwrap()["type"],
            "signal"
        );
    }
}
#[test]
fn bounds_and_expiry_preserve_recent_history_and_active_rooms() {
    let rooms = Rooms::default();
    let mut r = room();
    let mut host = join(&mut r, "host");
    let slow = join(&mut r, "guest");
    for n in 0..100 {
        apply(
            &mut r,
            &host,
            json!({"type":"chat","text":format!("message {n}")}),
        )
        .unwrap();
        next(&mut host, "chat");
    }
    assert_eq!(*slow.cancel.borrow(), "slow_connection");
    assert_eq!(
        apply(
            &mut r,
            &host,
            json!({"type":"chat","text":"長".repeat(1001)})
        ),
        Err("invalid_chat")
    );
    let mut late = join(&mut r, "late");
    let snap = next(&mut late, "snapshot");
    assert_eq!(snap["chat"].as_array().unwrap().len(), 64);
    assert_eq!(snap["chat"][0]["text"], "message 36");
    let mut empty = room();
    empty.last_empty = Instant::now() - EMPTY_TTL;
    rooms.lock().insert("empty".into(), empty);
    r.last_empty = Instant::now() - EMPTY_TTL;
    rooms.lock().insert("active".into(), r);
    let live = rooms.prune();
    assert!(!live.contains_key("empty"));
    assert!(live.contains_key("active"));
}

#[test]
fn default_private_invites_and_session_bound_protected_rooms() {
    let create = serde_json::from_value::<Create>(json!({"name":"Film"})).unwrap();
    assert!(!create.is_public);
    assert!(create.password.is_empty());
    let mut room = room();
    assert!(!room.listed);
    assert!(room.allows("guest", "session"));
    room.gate = admission::Gate::new("room", "test").unwrap();
    assert!(!room.allows("guest", "session"));
    assert!(room.allows("host", "host session"));
    room.listed = true;
    assert!(!room.allows("guest", "session"));
    room.gate
        .as_mut()
        .unwrap()
        .admit("room", "session".into(), "test")
        .unwrap();
    assert!(room.allows("guest", "session"));
    assert!(!room.allows("guest", "other session"));
}

#[tokio::test]
async fn directory_discloses_only_live_opt_in_rooms_and_public_fields() {
    let db = crate::storage::connect("sqlite::memory:").await.unwrap();
    crate::storage::seed_config(&db, json!({"WatchRoomConfig":{"enabled":true}}))
        .await
        .unwrap();
    let state = AppState {
        db,
        owner: "site-owner".into(),
        http: Default::default(),
        rooms: Default::default(),
        licenses: Default::default(),
        plugins: crate::plugins::Runtime::start().await.unwrap(),
        catalog: Default::default(),
    };
    let mut listed = room();
    listed.listed = true;
    listed.gate = admission::Gate::new("listed", "test").unwrap();
    let mut expired = room();
    expired.listed = true;
    expired.last_empty = Instant::now() - EMPTY_TTL;
    state.rooms.lock().extend([
        ("listed".into(), listed),
        ("private".into(), room()),
        ("expired".into(), expired),
    ]);
    let user = Extension(User {
        username: "viewer".into(),
        admin: false,
        role: "user",
    });
    let denied = public_rooms(State(state.clone()), Extension(user.0.clone()))
        .await
        .unwrap_err();
    assert_eq!(denied.1, "rooms_disabled");
    let plugin = crate::plugins::preferences::OPT_IN;
    crate::storage::entities::viewer::ActiveModel {
        username: Set(user.0.username.clone()),
        hash: Set("test-hash".into()),
        admin: Set(false),
        banned: Set(false),
        created: Set(0),
        ..Default::default()
    }
    .insert(&state.db)
    .await
    .unwrap();
    crate::storage::put(
        &state.db,
        &user.0.username,
        plugin,
        &crate::plugins::preferences::key(PLUGIN_ID),
        json!(PLUGIN_ID),
    )
    .await
    .unwrap();
    let Json(directory) = public_rooms(State(state), user).await.unwrap();
    assert_eq!(
        directory,
        json!([{"id":"listed","name":"Movie night","host":"host","members":0,"locked":true}])
    );
}
