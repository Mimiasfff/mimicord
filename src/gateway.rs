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
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep, sleep_until};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};

use crate::client::{AppEvent, EventTx};

const GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const QUERY: &str = "/?v=10&encoding=json";

// Bot intents: GUILDS, GUILD_MESSAGES, GUILD_MESSAGE_REACTIONS, GUILD_MESSAGE_TYPING,
// DIRECT_MESSAGES, DIRECT_MESSAGE_REACTIONS, DIRECT_MESSAGE_TYPING, MESSAGE_CONTENT
const BOT_INTENTS: u64 = (1 << 0) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15);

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

/// `cmds` carries outgoing gateway payloads from the app (status changes,
/// member list subscriptions). They are queued while reconnecting.
pub async fn run(token: String, bot: bool, tx: EventTx, mut cmds: UnboundedReceiver<Value>) {
    let mut status = "online".to_string();
    let mut session: Option<Session> = None;
    let mut seq: Option<u64> = None;
    let mut backoff = 1u64;

    loop {
        if tx.is_closed() {
            return;
        }
        let _ = tx.send(AppEvent::Conn("Connecting…".into()));
        match connect_once(&token, bot, &mut session, &mut seq, &tx, &mut cmds, &mut status).await {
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

fn identify(token: &str, bot: bool, status: &str) -> Value {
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
        }})
    } else {
        json!({ "op": 2, "d": {
            "token": token,
            "properties": properties,
            "presence": { "status": status, "since": 0, "activities": [], "afk": false },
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
    status: &mut String,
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
        _ => identify(token, bot, status),
    };
    sink.send(text(first)).await?;

    // First heartbeat is jittered, as Discord asks.
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let jitter = (nanos % 1000) as f64 / 1000.0;
    let mut next_beat = Instant::now() + interval.mul_f64(jitter);
    let mut acked = true;

    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { return Ok(Exit::Fatal("client closed".into())) };
                if cmd["op"].as_u64() == Some(3)
                    && let Some(s) = cmd["d"]["status"].as_str()
                {
                    *status = s.to_string();
                }
                sink.send(text(cmd)).await?;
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
                                        *session = Some(Session {
                                            id: p.d["session_id"].as_str().unwrap_or_default().to_string(),
                                            resume_url: p.d["resume_gateway_url"].as_str().unwrap_or("wss://gateway.discord.gg").to_string(),
                                        });
                                        let _ = tx.send(AppEvent::Conn("Connected".into()));
                                    }
                                    "RESUMED" => {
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
