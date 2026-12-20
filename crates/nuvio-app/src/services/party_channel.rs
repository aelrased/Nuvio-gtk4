//! Raw Phoenix/Supabase Realtime transport for Watch Party, the wire equivalent of the
//! original's `PartyChannel` (supabase-kt `watch-party:<id>` private channel):
//!
//! - topic `watch-party:<partyId>`, private (the join carries the user's access token),
//! - presence keyed by member id (track + `presence_state`/`presence_diff`),
//! - broadcast events (`state`, `status`, `control`, `member_joined`, `member_left`,
//!   `ended`, `media`, `stream`, `chat`) with broker `self: false, ack: false`,
//! - `phx_heartbeat` every 15 s on topic `phoenix`, reconnect with backoff.
//!
//! The task owns the socket; callers talk to it through an unbounded command channel and
//! receive `ChannelEvent`s. Nothing here knows about payload shapes beyond presence maps.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub enum ChannelCmd {
    Send { event: String, payload: Value },
    Track(Value),
    Close,
}

pub enum ChannelEvent {
    Connected(bool),
    /// A broadcast arrived: (custom event name, payload).
    Message(String, Value),
    /// Full presence state: key -> that key's presence payload.
    PresenceState(HashMap<String, Value>),
    /// Delta: (joins, leaves), key -> presence payload.
    PresenceDiff(HashMap<String, Value>, HashMap<String, Value>),
}

pub struct PartyChannelHandle {
    tx: mpsc::UnboundedSender<ChannelCmd>,
}

impl PartyChannelHandle {
    pub fn send(&self, event: &str, payload: Value) {
        let _ = self.tx.send(ChannelCmd::Send {
            event: event.to_string(),
            payload,
        });
    }

    pub fn track(&self, payload: Value) {
        let _ = self.tx.send(ChannelCmd::Track(payload));
    }

    pub fn close(&self) {
        let _ = self.tx.send(ChannelCmd::Close);
    }
}

/// Spawn the connection task for one party. `base_url`/`anon_key` come from the account
/// server config; `access_token` is the signed-in user's token (private channel RLS).
pub fn spawn(
    party_id: String,
    member_id: String,
    base_url: String,
    anon_key: String,
    access_token: String,
    events: mpsc::UnboundedSender<ChannelEvent>,
) -> PartyChannelHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<ChannelCmd>();
    tokio::spawn(async move {
        run(party_id, member_id, base_url, anon_key, access_token, events, &mut rx).await;
    });
    PartyChannelHandle { tx }
}

fn text_frame(text: String) -> Message {
    Message::Text(text.into())
}

fn ws_url(base_url: &str, anon_key: &str) -> String {
    let ws = if let Some(rest) = base_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base_url.to_string()
    };
    format!("{ws}/realtime/v1/websocket?apikey={anon_key}&vsn=2.0.0")
}

/// key -> first presence entry of `{"key": {"presence": [state, …]}}` (state/diff shapes).
fn presence_entries(map: &Value) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    if let Some(obj) = map.as_object() {
        for (key, value) in obj {
            let state = value
                .get("presence")
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .cloned()
                .unwrap_or_else(|| value.clone());
            out.insert(key.clone(), state);
        }
    }
    out
}

async fn run(
    party_id: String,
    member_id: String,
    base_url: String,
    anon_key: String,
    access_token: String,
    events: mpsc::UnboundedSender<ChannelEvent>,
    cmds: &mut mpsc::UnboundedReceiver<ChannelCmd>,
) {
    let topic = format!("watch-party:{party_id}");
    let url = ws_url(&base_url, &anon_key);
    let mut backoff = Duration::from_secs(1);
    let mut joined_at: Option<tokio::time::Instant> = None;

    'reconnect: loop {
        if cmds.is_closed() {
            return;
        }
        let ws = match tokio_tungstenite::connect_async(&url).await {
            Ok((socket, _)) => socket,
            Err(_) => {
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    cmd = cmds.recv() => {
                        if matches!(cmd, Some(ChannelCmd::Close)) || cmd.is_none() { return; }
                    }
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue 'reconnect;
            }
        };
        let (mut write, mut read) = ws.split();
        let mut next_ref: u64 = 1;
        let mut make_ref = |next_ref: &mut u64| {
            let r = next_ref.to_string();
            *next_ref += 1;
            r
        };
        // phx_join for the private channel, with presence keying and the access token
        // (supabase-js sends it bothrea on the join payload and inside the config).
        let join_ref = make_ref(&mut next_ref);
        let join = json!({
            "event": "phx_join",
            "payload": {
                "config": {
                    "broadcast": {"ack": false, "self": false},
                    "presence": {"key": member_id},
                    "access_token": access_token,
                },
                "access_token": access_token,
            },
            "ref": join_ref,
            "topic": topic,
        });
        if write.send(text_frame(join.to_string())).await.is_err() {
            continue 'reconnect;
        }
        let mut subscribed = false;
        let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let _ = heartbeat.tick().await; // consume the immediate first tick

        'session: loop {
            tokio::select! {
                msg = read.next() => {
                    let Some(msg) = msg else { break 'session };
                    let Ok(msg) = msg else { break 'session };
                    let Message::Text(text) = msg else { continue 'session };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else { continue 'session };
                    let event = value.get("event").and_then(Value::as_str).unwrap_or("").to_string();
                    match event.as_str() {
                        "phx_reply" => {
                            let ok = value.pointer("/payload/response/response").and_then(Value::as_str) == Some("ok");
                            let is_join = value.get("ref").and_then(Value::as_str) == Some(join_ref.as_str());
                            if is_join && ok {
                                subscribed = true;
                                joined_at = Some(tokio::time::Instant::now());
                                backoff = Duration::from_secs(1);
                                let _ = events.send(ChannelEvent::Connected(true));
                            } else if is_join {
                                break 'session;
                            }
                        }
                        "presence_state" => {
                            let _ = events.send(ChannelEvent::PresenceState(presence_entries(
                                value.get("payload").unwrap_or(&Value::Null),
                            )));
                        }
                        "presence_diff" => {
                            let payload = value.get("payload").cloned().unwrap_or(Value::Null);
                            let joins = presence_entries(payload.get("joins").unwrap_or(&Value::Null));
                            let leaves = presence_entries(payload.get("leaves").unwrap_or(&Value::Null));
                            let _ = events.send(ChannelEvent::PresenceDiff(joins, leaves));
                        }
                        "broadcast" => {
                            if let Some(payload) = value.get("payload") {
                                let name = payload.get("event").and_then(Value::as_str).unwrap_or("").to_string();
                                let data = payload.get("payload").cloned().unwrap_or(Value::Null);
                                if !name.is_empty() {
                                    let _ = events.send(ChannelEvent::Message(name, data));
                                }
                            }
                        }
                        "phx_error" | "phx_close" => break 'session,
                        _ => {}
                    }
                }
                cmd = cmds.recv() => {
                    match cmd {
                        None => return,
                        Some(ChannelCmd::Close) => {
                            let _ = write.send(text_frame(
                                json!({"event": "phx_leave", "payload": {}, "ref": make_ref(&mut next_ref), "topic": topic}).to_string(),
                            )).await;
                            return;
                        }
                        Some(ChannelCmd::Send { event, payload }) => {
                            if subscribed {
                                let frame = json!({
                                    "event": "broadcast",
                                    "payload": {"event": event, "payload": payload},
                                    "ref": make_ref(&mut next_ref),
                                    "topic": topic,
                                });
                                let _ = write.send(text_frame(frame.to_string())).await;
                            }
                        }
                        Some(ChannelCmd::Track(payload)) => {
                            if subscribed {
                                let frame = json!({
                                    "event": "presence",
                                    "payload": payload,
                                    "ref": make_ref(&mut next_ref),
                                    "topic": topic,
                                });
                                let _ = write.send(text_frame(frame.to_string())).await;
                            }
                        }
                    }
                }
                _ = heartbeat.tick() => {
                    let frame = json!({
                        "event": "phx_heartbeat",
                        "payload": {},
                        "ref": make_ref(&mut next_ref),
                        "topic": "phoenix",
                    });
                    if write.send(text_frame(frame.to_string())).await.is_err() {
                        break 'session;
                    }
                }
            }
        }
        if subscribed {
            let _ = events.send(ChannelEvent::Connected(false));
            // A long-lived session that drops reconnects briskly; a flapping one backs off.
            let lived = joined_at.map(|at| at.elapsed()).unwrap_or_default();
            if lived < Duration::from_secs(30) {
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
            subscribed = false;
        }
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            cmd = cmds.recv() => {
                if matches!(cmd, Some(ChannelCmd::Close)) || cmd.is_none() { return; }
            }
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Unused-import guard for the `Map` type used in presence decoding signatures above.
#[allow(dead_code)]
type _PresenceMap = Map<String, Value>;
