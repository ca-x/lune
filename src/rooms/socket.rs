use super::{
    AppState, Duration, Error, Instant, StatusCode, User, enabled, missing,
    protocol::{Command, Connection, FRAME},
    same_origin,
};
use crate::{account::licensing::RequestSite, request_origin::SiteOrigin};
use axum::{
    Extension,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
};
use serde_json::{Value, json};
use tokio::time::{MissedTickBehavior, interval, timeout};

pub(super) async fn upgrade(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    request_site: RequestSite,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Error> {
    let cfg = enabled(&state, &user.username).await?;
    let site = std::env::var("SITE_BASE").ok();
    let policy = cfg["publicOrigin"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map_or_else(
            || state.licenses.origin_policy(site.as_deref()),
            |origin| SiteOrigin::Configured(Some(origin)),
        );
    if !same_origin(&headers, policy) {
        return Err(Error::forbidden());
    }
    let session_id = crate::account::session_digest(&headers)?;
    {
        let rooms = state.rooms.prune();
        super::require_admission(
            rooms.get(&id).ok_or_else(missing)?,
            &user.username,
            &session_id,
        )?;
    }
    // Only RTCIceServer fields are disclosed. Other admin configuration stays server-side.
    let mut ice = Vec::new();
    for entry in cfg["iceServers"].as_array().into_iter().flatten().take(8) {
        let valid = |s: &str| {
            s.len() <= 1024
                && ["stun:", "stuns:", "turn:", "turns:"]
                    .iter()
                    .any(|p| s.starts_with(p))
        };
        let urls: Vec<_> = match &entry["urls"] {
            Value::String(url) if valid(url) => vec![url.as_str()],
            Value::Array(urls) => urls
                .iter()
                .filter_map(Value::as_str)
                .filter(|u| valid(u))
                .take(8)
                .collect(),
            _ => continue,
        };
        if !urls.is_empty() {
            let mut server = json!({"urls":urls});
            for key in ["username", "credential"] {
                if let Some(value) = entry[key].as_str().filter(|v| v.len() <= 1024) {
                    server[key] = value.into();
                }
            }
            ice.push(server);
        }
    }
    Ok(ws
        .max_message_size(FRAME)
        .max_frame_size(FRAME)
        .write_buffer_size(0)
        .max_write_buffer_size(512 * 1024)
        .on_upgrade(move |socket| {
            session(
                socket,
                state,
                id,
                user.username,
                session_id,
                Value::Array(ice),
                request_site,
            )
        }))
}

async fn finish(socket: &mut WebSocket, reason: &'static str) {
    let code = if reason == "slow_connection" {
        1013
    } else {
        4000
    };
    let _ = timeout(
        Duration::from_secs(2),
        socket.send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        }))),
    )
    .await;
}

struct Rate {
    start: Instant,
    count: usize,
    limit: usize,
}
impl Rate {
    fn new(limit: usize) -> Self {
        Self {
            start: Instant::now(),
            count: 0,
            limit,
        }
    }
    fn accept(&mut self) -> bool {
        if self.start.elapsed() >= Duration::from_secs(5) {
            self.start = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        self.count <= self.limit
    }
}
async fn session(
    mut socket: WebSocket,
    state: AppState,
    id: String,
    account: String,
    session_id: String,
    ice: Value,
    request_site: RequestSite,
) {
    if !state.licenses.allows_site(&request_site) {
        finish(&mut socket, "denied").await;
        return;
    }
    let join = state
        .rooms
        .with_login_name(&state.db, &account, |name| {
            let mut rooms = state.rooms.prune();
            let room = rooms.get_mut(&id).ok_or("room_missing")?;
            if !room.allows(&account, &session_id) {
                return Err("admission_required");
            }
            room.join(&account, name, &ice)
        })
        .await
        .unwrap_or_else(|error| {
            Err(if error.0 == StatusCode::UNAUTHORIZED {
                "denied"
            } else {
                "slow_connection"
            })
        });
    let Connection {
        id: peer,
        mut inbox,
        mut cancel,
    } = match join {
        Ok(connection) => connection,
        Err(reason) => {
            finish(&mut socket, reason).await;
            return;
        }
    };
    if enabled(&state, &account).await.is_err() {
        if let Some(room) = state.rooms.lock().get_mut(&id) {
            room.leave(&peer);
        }
        finish(&mut socket, "rooms_disabled").await;
        return;
    }
    let mut heartbeat = interval(Duration::from_secs(20));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let mut last_seen = Instant::now();
    let mut chat_rate = Rate::new(8);
    let mut action_rate = Rate::new(60);
    let mut signal_rate = Rate::new(384);
    let reason = loop {
        let outgoing = tokio::select! {
            biased;
            _ = cancel.changed() => break Some(*cancel.borrow()),
            _ = heartbeat.tick() => {
                if last_seen.elapsed() > Duration::from_secs(65) {break None;}
                if !state.licenses.allows_site(&request_site)
                    || crate::account::session_user(&state, &session_id).await.is_err()
                {
                    break Some("denied");
                }
                if let Some(gate) = state.rooms.lock().get_mut(&id).and_then(|r| r.gate.as_mut()) {
                    gate.refresh(&session_id);
                }
                match enabled(&state, &account).await {
                    Ok(_) => Some(Message::Text(r#"{"type":"heartbeat"}"#.into())),
                    Err(error) if error.1 == "rooms_disabled" => break Some("rooms_disabled"),
                    Err(_) => break Some("slow_connection"),
                }
            }
            event = inbox.recv() => match event {Some(text)=>Some(Message::Text(text)),None=>break None},
            incoming = socket.recv() => {
                if !state.licenses.allows_site(&request_site) {break Some("denied");}
                last_seen = Instant::now();
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let message = serde_json::from_str::<Command>(&text);
                        let rate = match message {Ok(Command::Chat{..})=>&mut chat_rate, Ok(Command::Signal{..})=>&mut signal_rate, _=>&mut action_rate};
                        if !rate.accept() { break Some("rate_limit"); }
                        let mut rooms = state.rooms.lock();
                        let Some(room) = rooms.get_mut(&id) else {break Some("room_closed")};
                        if let Err(code) = message.map_err(|_|"invalid_message").and_then(|cmd|room.handle(&peer,cmd)) {room.error(&peer,code);}
                    }
                    Some(Ok(Message::Pong(_) | Message::Ping(_))) if action_rate.accept() => {},
                    Some(Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => break Some("invalid_message"),
                    _ => break None,
                }
                None
            }
        };
        if let Some(message) = outgoing {
            if !state.licenses.allows_site(&request_site) {
                break Some("denied");
            }
            if !matches!(
                timeout(Duration::from_secs(5), socket.send(message)).await,
                Ok(Ok(()))
            ) {
                break None;
            }
        }
    };
    if let Some(room) = state.rooms.lock().get_mut(&id) {
        room.leave(&peer);
    }
    if let Some(reason) = reason {
        finish(&mut socket, reason).await;
    }
}
