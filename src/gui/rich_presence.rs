use std::{sync::mpsc, time::Duration};

use anyhow::{Result, anyhow, bail};
use eframe::egui::{Button, RichText, TextEdit, Ui};
use mimicord::{client::Client, model::sf};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::oneshot,
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Editor {
    app_id: String,
    details: String,
    state: String,
    stop: Option<oneshot::Sender<()>>,
    status: Option<mpsc::Receiver<Result<&'static str>>>,
    feedback: Option<(bool, String)>,
    pending: bool,
}

impl Editor {
    pub fn show(&mut self, ui: &mut Ui, client: &Client) {
        if let Some(status) = &self.status {
            match status.try_recv() {
                Ok(result) => {
                    self.pending = false;
                    self.feedback = Some(match result {
                        Ok(message) => (true, message.into()),
                        Err(error) => {
                            self.stop = None;
                            (false, error.to_string())
                        }
                    });
                }
                Err(mpsc::TryRecvError::Disconnected) if self.stop.is_some() || self.pending => {
                    self.stop = None;
                    self.pending = false;
                    self.feedback = Some((false, "Discord desktop disconnected.".into()));
                }
                _ => {}
            }
        }
        crate::settings::setting_row(
            ui,
            "Discord Rich Presence",
            "Uses the Discord desktop app and the Application ID from your Developer Portal.",
            |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.app_id)
                        .hint_text("Application ID")
                        .char_limit(20),
                );
                ui.add(
                    TextEdit::singleline(&mut self.details)
                        .hint_text("Details")
                        .char_limit(128),
                );
                ui.add(
                    TextEdit::singleline(&mut self.state)
                        .hint_text("State")
                        .char_limit(128),
                );
                ui.horizontal_wrapped(|ui| {
                    if let Some(account) = client.store.my_id()
                        && ui
                            .add_enabled(
                                !self.pending
                                    && self.stop.is_none()
                                    && sf(self.app_id.trim()) != 0
                                    && (!self.details.trim().is_empty()
                                        || !self.state.trim().is_empty()),
                                Button::new("Publish activity"),
                            )
                            .clicked()
                    {
                        self.publish(ui, client, account);
                    }
                    if ui
                        .add_enabled(self.stop.is_some(), Button::new("Clear activity"))
                        .clicked()
                    {
                        if let Some(stop) = self.stop.take() {
                            let _ = stop.send(());
                        }
                        self.pending = true;
                        self.feedback = None;
                    }
                    if self.pending {
                        ui.spinner();
                    }
                });
                if let Some((ok, message)) = self.feedback.as_ref() {
                    ui.label(RichText::new(message).color(if *ok {
                        crate::theme::p().green
                    } else {
                        crate::theme::p().red
                    }));
                }
            },
        );
    }

    fn publish(&mut self, ui: &Ui, client: &Client, account: &str) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let (stop, mut stopped) = oneshot::channel();
        let (send, receive) = mpsc::channel();
        self.stop = Some(stop);
        self.status = Some(receive);
        self.pending = true;
        self.feedback = None;
        let app_id = self.app_id.trim().to_owned();
        let account = account.to_owned();
        let mut activity = json!({"type": 0});
        for (field, text) in [("details", &self.details), ("state", &self.state)] {
            if !text.trim().is_empty() {
                activity[field] = json!(text.trim());
            }
        }
        let ctx = ui.ctx().clone();
        let (_, runtime) = client.server_transport();
        runtime.spawn(async move {
            let connect = async {
                let mut socket = connect().await?;
                send_frame(&mut socket, 0, &json!({"v": 1, "client_id": app_id})).await?;
                let ready = receive_frame(&mut socket).await?;
                if ready["evt"] != "READY" { bail!("Discord desktop rejected this Application ID."); }
                if ready["data"]["user"]["id"] != account {
                    bail!("Sign in to the same account in Mimicord and Discord desktop.");
                }
                set_activity(&mut socket, activity, "publish").await?;
                loop {
                    let reply = receive_frame(&mut socket).await?;
                    if reply["nonce"] != "publish" { continue; }
                    if reply["evt"] == "ERROR" || reply["cmd"] != "SET_ACTIVITY" {
                        bail!("Discord rejected this Rich Presence activity.");
                    }
                    break;
                }
                Ok::<_, anyhow::Error>(socket)
            };
            let result = tokio::select! {
                _ = &mut stopped => return,
                result = timeout(WAIT, connect) => result.unwrap_or_else(|_| Err(anyhow!("Discord desktop timed out."))),
            };
            match result {
                Err(error) => { let _ = send.send(Err(error)); ctx.request_repaint(); }
                Ok(mut socket) => {
                    let _ = send.send(Ok("Discord desktop accepted the activity."));
                    ctx.request_repaint();
                    tokio::select! {
                        _ = &mut stopped => {
                            let result = timeout(WAIT, set_activity(&mut socket, Value::Null, "clear")).await
                                .map_err(|_| anyhow!("Discord desktop timed out."))
                                .and_then(|result| result).map(|()| "Activity cleared.");
                            let _ = send.send(result);
                            ctx.request_repaint();
                        }
                        _ = async { while receive_frame(&mut socket).await.is_ok() {} } => {
                            let _ = send.send(Err(anyhow!("Discord desktop disconnected.")));
                            ctx.request_repaint();
                        }
                    }
                }
            }
        });
    }
}

async fn set_activity(
    socket: &mut (impl AsyncWrite + Unpin),
    activity: Value,
    nonce: &str,
) -> Result<()> {
    send_frame(
        socket,
        1,
        &json!({
            "cmd": "SET_ACTIVITY", "nonce": nonce,
            "args": {"pid": std::process::id(), "activity": activity}
        }),
    )
    .await
}

async fn send_frame(socket: &mut (impl AsyncWrite + Unpin), op: u32, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    socket.write_u32_le(op).await?;
    socket.write_u32_le(bytes.len().try_into()?).await?;
    socket.write_all(&bytes).await?;
    socket.flush().await?;
    Ok(())
}

async fn receive_frame(socket: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> Result<Value> {
    loop {
        let op = socket.read_u32_le().await?;
        let size = socket.read_u32_le().await? as usize;
        if size > 128 * 1024 {
            bail!("Discord sent an oversized RPC response.");
        }
        let mut bytes = vec![0; size];
        socket.read_exact(&mut bytes).await?;
        match op {
            1 => return Ok(serde_json::from_slice(&bytes)?),
            3 => {
                socket.write_u32_le(4).await?;
                socket.write_u32_le(size as u32).await?;
                socket.write_all(&bytes).await?;
                socket.flush().await?;
            }
            2 => bail!("Discord closed the Rich Presence connection."),
            _ => {}
        }
    }
}

#[cfg(windows)]
async fn connect() -> Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    for index in 0..10 {
        if let Ok(pipe) = ClientOptions::new().open(format!(r"\\.\pipe\discord-ipc-{index}")) {
            return Ok(pipe);
        }
    }
    bail!("Open the Discord desktop app to publish Rich Presence.")
}

#[cfg(target_os = "linux")]
async fn connect() -> Result<tokio::net::UnixStream> {
    use std::path::PathBuf;
    let dirs = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(std::iter::once(PathBuf::from("/tmp")));
    for dir in dirs.filter(|path| path.is_absolute()) {
        for index in 0..10 {
            if let Ok(socket) =
                tokio::net::UnixStream::connect(dir.join(format!("discord-ipc-{index}"))).await
            {
                return Ok(socket);
            }
        }
    }
    bail!("Open the Discord desktop app to publish Rich Presence.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rpc_responds_to_ping_and_reads_the_activity_acknowledgment() {
        let (mut client, mut server) = tokio::io::duplex(1024);
        let (response, ()) = tokio::join!(receive_frame(&mut client), async {
            server.write_u32_le(3).await.unwrap();
            server.write_u32_le(3).await.unwrap();
            server.write_all(&[1, 2, 3]).await.unwrap();
            assert_eq!(server.read_u32_le().await.unwrap(), 4);
            assert_eq!(server.read_u32_le().await.unwrap(), 3);
            let mut payload = [0; 3];
            server.read_exact(&mut payload).await.unwrap();
            assert_eq!(payload, [1, 2, 3]);
            send_frame(
                &mut server,
                1,
                &json!({"cmd":"SET_ACTIVITY","nonce":"publish"}),
            )
            .await
            .unwrap();
        });
        assert_eq!(response.unwrap()["nonce"], "publish");
    }
}
