//! Discord Gateway (the live WebSocket connection).
//!
//! Handles heartbeats, zombie-connection detection, resuming after drops,
//! and exponential backoff, so the client stays connected without the user
//! noticing network hiccups.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc::UnboundedReceiver, watch};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};

use crate::client::{AppEvent, EventTx};

const GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const QUERY: &str = "/?v=10&encoding=json";

// Bot intents: GUILDS, GUILD_MESSAGES, GUILD_MESSAGE_REACTIONS, GUILD_MESSAGE_TYPING,
// DIRECT_MESSAGES, DIRECT_MESSAGE_REACTIONS, DIRECT_MESSAGE_TYPING, MESSAGE_CONTENT
const BOT_INTENTS: u64 = (1 << 0) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15)
    | (1 << 24) | (1 << 25); // Guild and direct-message poll votes.

#[derive(Deserialize)]
struct Payload {
    op: u8,
    #[serde(default)]
    d: Value,
    s: Option<u64>,
    t: Option<String>,
}

struct Session {
    id: String,
    resume_url: String,
}

enum Exit {
    Reconnect,
    Fatal(String),
}

/// `cmds` carries outgoing gateway requests such as member list subscriptions.
/// Presence retains only the newest selection.
pub async fn run(
    token: String,
    bot: bool,
    tx: EventTx,
    mut cmds: UnboundedReceiver<Value>,
    mut presence: watch::Receiver<Value>,
) {
    let mut session: Option<Session> = None;
    let mut seq: Option<u64> = None;
    let mut backoff = 1u64;

    loop {
        if tx.is_closed() {
            return;
        }
        let _ = tx.send(AppEvent::Conn("Connecting…".into()));
        match connect_once(&token, bot, &mut session, &mut seq, &tx, &mut cmds, &mut presence).await {
            Ok(Exit::Reconnect) => {
                backoff = 1;
                sleep(Duration::from_millis(500)).await;
            }
            Ok(Exit::Fatal(msg)) => {
                let _ = tx.send(AppEvent::Fatal(msg));
                return;
            }
            Err(e) => {
                let _ = tx.send(AppEvent::Conn(format!(
                    "Disconnected ({e}), retrying in {backoff}s"
                )));
                sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(60);
            }
        }
    }
}

fn text(v: Value) -> WsMessage {
    WsMessage::Text(v.to_string().into())
}

fn identify(token: &str, bot: bool, presence: &Value) -> Value {
    let properties = json!({
        "os": std::env::consts::OS,
        "browser": "Mimicord",
        "device": "Mimicord",
    });
    if bot {
        json!({ "op": 2, "d": {
            "token": token,
            "intents": BOT_INTENTS,
            "properties": properties,
            "presence": presence,
        }})
    } else {
        json!({ "op": 2, "d": {
            "token": token,
            "properties": properties,
            "presence": presence,
            "compress": false,
        }})
    }
}

async fn connect_once(
    token: &str,
    bot: bool,
    session: &mut Option<Session>,
    seq: &mut Option<u64>,
    tx: &EventTx,
    cmds: &mut UnboundedReceiver<Value>,
    presence: &mut watch::Receiver<Value>,
) -> Result<Exit> {
    let url = match session {
        Some(s) => format!("{}{QUERY}", s.resume_url.trim_end_matches('/')),
        None => GATEWAY_URL.to_string(),
    };
    let (ws, _) = connect_async(url.as_str()).await?;
    let (mut sink, mut stream) = ws.split();

    // 1. Hello: tells us how often to heartbeat.
    let hello: Payload = loop {
        match stream.next().await {
            Some(Ok(WsMessage::Text(t))) => break serde_json::from_str(t.as_str())?,
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.into()),
            None => bail!("closed before hello"),
        }
    };
    if hello.op != 10 {
        bail!("expected hello, got op {}", hello.op);
    }
    let interval = Duration::from_millis(hello.d["heartbeat_interval"].as_u64().unwrap_or(41_250));

    // 2. Resume the old session if we have one, otherwise identify fresh.
    let first = match (session.as_ref(), *seq) {
        (Some(s), Some(n)) => json!({ "op": 6, "d": { "token": token, "session_id": s.id, "seq": n }}),
        _ => identify(token, bot, &presence.borrow_and_update()),
    };
    sink.send(text(first)).await?;

    // First heartbeat is jittered, as Discord asks.
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let jitter = (nanos % 1000) as f64 / 1000.0;
    let mut next_beat = Instant::now() + interval.mul_f64(jitter);
    let mut acked = true;
    let mut ready = false;

    loop {
        tokio::select! {
            cmd = cmds.recv(), if ready => {
                let Some(cmd) = cmd else { return Ok(Exit::Fatal("client closed".into())) };
                sink.send(text(cmd)).await?;
            }
            changed = presence.changed(), if ready => {
                if changed.is_err() {
                    return Ok(Exit::Fatal("client closed".into()));
                }
                let update = json!({ "op": 3, "d": &*presence.borrow_and_update() });
                sink.send(text(update)).await?;
            }
            _ = sleep_until(next_beat) => {
                if !acked {
                    bail!("heartbeat not acknowledged");
                }
                acked = false;
                sink.send(text(json!({ "op": 1, "d": *seq }))).await?;
                next_beat = Instant::now() + interval;
            }
            msg = stream.next() => {
                let msg = match msg {
                    None => bail!("connection closed"),
                    Some(Err(e)) => return Err(e.into()),
                    Some(Ok(m)) => m,
                };
                match msg {
                    WsMessage::Text(t) => {
                        let p: Payload = serde_json::from_str(t.as_str())?;
                        if p.s.is_some() {
                            *seq = p.s;
                        }
                        match p.op {
                            0 => {
                                let t = p.t.unwrap_or_default();
                                match t.as_str() {
                                    "READY" => {
                                        ready = true;
                                        *session = Some(Session {
                                            id: p.d["session_id"].as_str().unwrap_or_default().to_string(),
                                            resume_url: p.d["resume_gateway_url"].as_str().unwrap_or("wss://gateway.discord.gg").to_string(),
                                        });
                                        let _ = tx.send(AppEvent::Conn("Connected".into()));
                                    }
                                    "RESUMED" => {
                                        presence.mark_changed();
                                        ready = true;
                                        let _ = tx.send(AppEvent::Conn("Connected (resumed)".into()));
                                    }
                                    _ => {}
                                }
                                if !tx.send(AppEvent::Dispatch { t, d: p.d }) {
                                    return Ok(Exit::Fatal("client closed".into()));
                                }
                            }
                            1 => sink.send(text(json!({ "op": 1, "d": *seq }))).await?,
                            7 => return Ok(Exit::Reconnect),
                            9 => {
                                if !p.d.as_bool().unwrap_or(false) {
                                    *session = None;
                                    *seq = None;
                                }
                                sleep(Duration::from_secs(2)).await;
                                return Ok(Exit::Reconnect);
                            }
                            11 => acked = true,
                            _ => {}
                        }
                    }
                    WsMessage::Close(frame) => {
                        let Some(frame) = frame else { bail!("server closed the connection") };
                        let code: u16 = frame.code.into();
                        match code {
                            4004 => return Ok(Exit::Fatal("Discord rejected the token (4004). Check DISCORD_TOKEN.".into())),
                            4010..=4012 => return Ok(Exit::Fatal(format!("Gateway setup error ({code}): {}", frame.reason))),
                            4013 => return Ok(Exit::Fatal(
                                "Discord says the login type doesn't match the token (4013). Restart and paste the token again.".into()
                            )),
                            4014 => return Ok(Exit::Fatal(
                                "Bot needs Message Content Intent (4014): Developer Portal → Bot → turn it on, save, restart.".into()
                            )),
                            4007 | 4009 => {
                                *session = None;
                                *seq = None;
                            }
                            _ => {}
                        }
                        bail!("closed with {code} {}", frame.reason);
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc::unbounded_channel;
    use tokio_tungstenite::accept_async;

    #[test]
    fn resume_sends_latest_presence_and_custom_status_to_the_gateway() {
        for status in ["online", "idle", "dnd", "invisible"] {
            assert_presence_after_resume(status);
        }
    }

    fn assert_presence_after_resume(status: &str) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let mut session = Some(Session {
                    id: "fixture-session".into(),
                    resume_url: format!("ws://{}", listener.local_addr().unwrap()),
                });
                let mut seq = Some(1);
                let (tx, _events) = crate::client::channel(None);
                let (_commands, mut commands) = unbounded_channel();
                let desired = json!({"status":status, "since":0, "afk":false, "activities":[
                    {"type":4, "name":"Custom Status", "state":"Fixture status"}
                ]});
                let (_publisher, mut presence) = watch::channel(desired.clone());
                let peer = async {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut ws = accept_async(stream).await.unwrap();
                    ws.send(text(json!({"op":10,"d":{"heartbeat_interval":40000}}))).await.unwrap();
                    let first = ws.next().await.unwrap().unwrap();
                    let first: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
                    assert_eq!(first["op"], 6);
                    ws.send(text(json!({"op":0,"t":"RESUMED","s":2,"d":{}}))).await.unwrap();
                    loop {
                        let update = ws.next().await.unwrap().unwrap();
                        let update: Value = serde_json::from_str(update.to_text().unwrap()).unwrap();
                        if update["op"] == 3 {
                            assert_eq!(update["d"], desired);
                            break;
                        }
                    }
                    ws.send(text(json!({"op":7}))).await.unwrap();
                    // Let the client read the reconnect message before closing TCP.
                    while let Some(Ok(_)) = ws.next().await {}
                };
                let (outcome, ()) = tokio::join!(
                    connect_once("fixture", false, &mut session, &mut seq, &tx, &mut commands, &mut presence),
                    peer,
                );
                assert!(matches!(outcome, Ok(Exit::Reconnect)));
            }).await.unwrap();
        });
    }
}
