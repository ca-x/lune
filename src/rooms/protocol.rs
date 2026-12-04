use super::{identifier, web_url};
use axum::extract::ws::Utf8Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};

const PARTICIPANTS: usize = 12;
pub(super) const FRAME: usize = 32 * 1024;

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Playback {
    url: String,
    title: String,
    position: f64,
    playing: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Command {
    Heartbeat,
    Playback {
        playback: Playback,
    },
    Chat {
        text: String,
    },
    Media {
        mic: bool,
        screen: bool,
    },
    Signal {
        to: String,
        channel: Channel,
        call: String,
        data: Signal,
    },
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Channel {
    Voice,
    Screen,
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Signal {
    Offer { sdp: String },
    Answer { sdp: String },
    Ice { candidate: Candidate },
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Candidate {
    candidate: String,
    sdp_mid: Option<String>,
    sdp_m_line_index: Option<u16>,
    username_fragment: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Peer {
    id: String,
    #[serde(skip)]
    account: String,
    name: String,
    #[serde(rename = "isHost")]
    is_host: bool,
    mic: bool,
    screen: bool,
    #[serde(skip)]
    tx: mpsc::Sender<Utf8Bytes>,
    #[serde(skip)]
    cancel: watch::Sender<&'static str>,
}
impl Peer {
    fn send(&self, message: Utf8Bytes) {
        if self.tx.try_send(message).is_err() {
            self.cancel.send_replace("slow_connection");
        }
    }
}

pub(super) struct Room {
    pub name: String,
    pub host_account: String,
    pub host_name: String,
    pub listed: bool,
    pub gate: Option<super::admission::Gate>,
    pub peers: BTreeMap<String, Peer>,
    pub last_empty: Instant,
    playback: Playback,
    anchor: Instant,
    chat: VecDeque<Value>,
    sequence: u64,
}

pub(super) struct Connection {
    pub id: String,
    pub inbox: mpsc::Receiver<Utf8Bytes>,
    pub cancel: watch::Receiver<&'static str>,
}
impl Room {
    pub(super) fn new(name: String, host_account: &str, host_name: &str) -> Self {
        Self {
            name,
            host_account: host_account.to_owned(),
            host_name: host_name.to_owned(),
            listed: false,
            gate: None,
            peers: BTreeMap::new(),
            last_empty: Instant::now(),
            playback: Playback::default(),
            anchor: Instant::now(),
            chat: VecDeque::new(),
            sequence: 0,
        }
    }
    pub(super) fn allows(&self, account: &str, session: &str) -> bool {
        self.host_account == account || self.gate.as_ref().is_none_or(|gate| gate.allows(session))
    }
    fn position(&self) -> f64 {
        self.playback.position
            + if self.playback.playing {
                self.anchor.elapsed().as_secs_f64()
            } else {
                0.0
            }
    }
    fn timeline(&self) -> Value {
        json!({"url":self.playback.url,"title":self.playback.title,"playing":self.playback.playing,"position":self.position()})
    }
    fn pause(&mut self) {
        if self.playback.playing {
            self.playback.position = self.position();
            self.playback.playing = false;
            self.broadcast(json!({"type":"playback","playback":self.timeline()}));
        }
    }
    fn members(&self) -> Vec<&Peer> {
        self.peers.values().collect()
    }
    fn broadcast(&self, event: Value) {
        let text = Utf8Bytes::from(event.to_string());
        for peer in self.peers.values() {
            peer.send(text.clone());
        }
    }
    fn presence(&self) {
        self.broadcast(json!({"type":"peers","host":self.host_name,"peers":self.members()}));
    }
    pub(super) fn rename(&mut self, account: &str, name: &str) {
        let mut changed = false;
        if self.host_account == account && self.host_name != name {
            self.host_name = name.to_owned();
            changed = true;
        }
        if let Some(peer) = self.peers.values_mut().find(|peer| peer.account == account)
            && peer.name != name
        {
            peer.name = name.to_owned();
            changed = true;
        }
        if changed {
            self.presence();
        }
    }
    pub(super) fn disconnect(&self, account: &str) {
        if let Some(peer) = self.peers.values().find(|peer| peer.account == account) {
            peer.cancel.send_replace("rooms_disabled");
        }
    }
    pub(super) fn end(&self, reason: &'static str) {
        for peer in self.peers.values() {
            peer.cancel.send_replace(reason);
        }
    }
    pub(super) fn join(
        &mut self,
        account: &str,
        name: &str,
        ice: &Value,
    ) -> Result<Connection, &'static str> {
        let is_host = account == self.host_account;
        let old_id = self
            .peers
            .values()
            .find(|p| p.account == account)
            .map(|p| p.id.clone());
        let reserved = usize::from(!is_host && !self.peers.values().any(|p| p.is_host));
        if old_id.is_none() && self.peers.len() + reserved >= PARTICIPANTS {
            return Err("room_full");
        }
        if let Some(old) = old_id.and_then(|id| self.peers.remove(&id)) {
            old.cancel.send_replace("replaced");
        }
        let (tx, inbox) = mpsc::channel(64);
        let (kill, cancel) = watch::channel("");
        let id = identifier();
        self.peers.insert(
            id.clone(),
            Peer {
                id: id.clone(),
                account: account.to_owned(),
                name: name.to_owned(),
                is_host,
                mic: false,
                screen: false,
                tx,
                cancel: kill,
            },
        );
        let snapshot = json!({"type":"snapshot","self":id,"name":self.name,"host":self.host_name,"peers":self.members(),"playback":self.timeline(),"chat":self.chat,"iceServers":ice});
        self.peers[&id].send(snapshot.to_string().into());
        self.presence();
        Ok(Connection { id, inbox, cancel })
    }
    pub(super) fn leave(&mut self, id: &str) {
        let Some(old) = self.peers.remove(id) else {
            return;
        };
        if old.is_host {
            self.pause();
        }
        self.presence();
        if self.peers.is_empty() {
            self.last_empty = Instant::now();
        }
    }
    pub(super) fn error(&self, id: &str, code: &str) {
        if let Some(peer) = self.peers.get(id) {
            peer.send(json!({"type":"error","code":code}).to_string().into());
        }
    }
    pub(super) fn handle(&mut self, id: &str, message: Command) -> Result<(), &'static str> {
        let peer = self.peers.get(id).ok_or("replaced")?;
        let host = peer.is_host;
        match message {
            Command::Heartbeat => {}
            Command::Chat { text } => {
                let text = text.trim();
                if text.is_empty() || text.chars().count() > 1000 {
                    return Err("invalid_chat");
                }
                self.sequence += 1;
                let time = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let message = json!({"id":self.sequence,"name":peer.name,"text":text,"time":time});
                if self.chat.len() == 64 {
                    self.chat.pop_front();
                }
                self.chat.push_back(message.clone());
                self.broadcast(json!({"type":"chat","message":message}));
            }
            Command::Playback { playback } => {
                if !host {
                    return Err("host_only");
                }
                if web_url(&playback.url).is_none()
                    || playback.title.chars().count() > 200
                    || !(0.0..=315360000.0).contains(&playback.position)
                {
                    return Err("invalid_playback");
                }
                self.playback = playback;
                self.anchor = Instant::now();
                self.broadcast(json!({"type":"playback","playback":self.timeline()}));
            }
            Command::Media { mic, screen } => {
                if screen && !host {
                    return Err("host_only");
                }
                if peer.mic != mic || peer.screen != screen {
                    let peer = self.peers.get_mut(id).ok_or("replaced")?;
                    peer.mic = mic;
                    let started_screen = screen && !peer.screen;
                    peer.screen = screen;
                    if started_screen {
                        self.pause();
                    }
                    self.presence();
                }
            }
            Command::Signal {
                to,
                channel,
                call,
                data,
            } => {
                let target = self.peers.get(&to).ok_or("peer_left")?;
                if to == id || call.is_empty() || call.len() > 64 {
                    return Err("invalid_signal");
                }
                if channel == Channel::Screen {
                    let permitted = match data {
                        Signal::Offer { .. } => host && peer.screen,
                        Signal::Answer { .. } => target.is_host && target.screen,
                        Signal::Ice { .. } => {
                            (host && peer.screen) || (target.is_host && target.screen)
                        }
                    };
                    if !permitted {
                        return Err("host_only");
                    }
                }
                target.send(
                    json!({"type":"signal","from":id,"channel":channel,"call":call,"data":data})
                        .to_string()
                        .into(),
                );
            }
        }
        Ok(())
    }
}
