//! Syncs *this PC's* game and Spotify activity to Discord, like the official
//! client's game detection — Windows only.
//!
//! A background task polls the running processes (against Discord's public
//! "detectable games" list) and the Spotify window title, builds the presence
//! activities, and sends changes to the UI, which broadcasts them via op-3.
//!
//! Limitations: the Spotify card is built from the window title ("Artist -
//! Track"), so it shows "Listening to Spotify" with the track/artist but not
//! album art (that needs the Spotify Web API). Game detection reports the game
//! name + start time.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde_json::{Value, json};
use tokio::runtime::Handle;

type SpotifyResult = Result<Option<(String, bool)>, String>;

#[derive(Default)]
pub struct SpotifyConnection {
    result: Option<SpotifyResult>,
    pending: Option<Receiver<SpotifyResult>>,
}

impl SpotifyConnection {
    pub fn show(&mut self, ui: &mut egui::Ui, client: &mimicord::client::Client) {
        if let Some(result) = self
            .pending
            .as_ref()
            .and_then(|pending| pending.try_recv().ok())
        {
            self.result = Some(result);
            self.pending = None;
        }
        crate::settings::setting_row(
            ui,
            "Linked Spotify",
            "Check the Spotify connection on your Discord account.",
            |ui| {
                match &self.result {
                    Some(Ok(Some((name, enabled)))) => {
                        ui.label(format!(
                            "{name} · Listening activity {}",
                            if *enabled { "on" } else { "off" }
                        ));
                    }
                    Some(Ok(None)) => {
                        ui.label("No Spotify connection.");
                    }
                    Some(Err(error)) => {
                        ui.label(egui::RichText::new(error).color(crate::theme::p().red));
                    }
                    None => {}
                }
                if let Some(track) = client
                    .store
                    .my_id()
                    .and_then(|id| client.store.presences.get(id))
                    .and_then(|presence| presence.spotify.as_ref())
                {
                    ui.label(match &track.artist {
                        Some(artist) => format!("Listening to {} by {artist}", track.title),
                        None => format!("Listening to {}", track.title),
                    });
                }
                if self.pending.is_some() {
                    ui.spinner();
                } else if ui.button("Check connection").clicked() {
                    let (http, rt) = client.server_transport();
                    let ctx = ui.ctx().clone();
                    let (send, receive) = channel();
                    self.pending = Some(receive);
                    rt.spawn(async move {
                        let _ = send.send(
                            http.spotify_connection()
                                .await
                                .map_err(|error| error.to_string()),
                        );
                        ctx.request_repaint();
                    });
                }
            },
        );
    }
}

const DETECTABLE_URL: &str = "https://discord.com/api/v10/applications/detectable";
const POLL_SECS: u64 = 15;

/// A running activity sync. Dropping it (or calling `stop`) ends the task.
pub struct ActivitySync {
    stop: Arc<AtomicBool>,
    rx: Receiver<Vec<Value>>,
}

impl ActivitySync {
    pub fn start(rt: &Handle, ctx: &egui::Context) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (task_stop, ctx) = (stop.clone(), ctx.clone());
        rt.spawn(run(task_stop, tx, ctx));
        Self { stop, rx }
    }

    /// Returns the newest activity set if it changed since the last poll.
    pub fn take(&self) -> Option<Vec<Value>> {
        let mut latest = None;
        while let Ok(v) = self.rx.try_recv() {
            latest = Some(v);
        }
        latest
    }
}

impl Drop for ActivitySync {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

async fn run(stop: Arc<AtomicBool>, tx: Sender<Vec<Value>>, ctx: egui::Context) {
    let games = fetch_detectable().await;
    let mut last: Vec<Value> = Vec::new();
    // Remember when the current game started, for the "elapsed" timer.
    let mut game_since: Option<(String, u64)> = None;

    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let games = games.clone();
        let snapshot = tokio::task::spawn_blocking(scan).await.unwrap_or_default();
        let activities = build(&snapshot, &games, &mut game_since);
        if activities != last {
            last = activities.clone();
            if tx.send(activities).is_err() {
                return;
            }
            ctx.request_repaint();
        }
        tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Builds the presence activities from a scan: at most one game + Spotify.
fn build(
    snapshot: &Scan,
    games: &HashMap<String, (String, String)>,
    game_since: &mut Option<(String, u64)>,
) -> Vec<Value> {
    let mut out = Vec::new();

    // Game: the first running executable Discord knows about.
    let game = snapshot.exes.iter().find_map(|exe| games.get(exe));
    match game {
        Some((id, name)) => {
            let start = match game_since {
                Some((prev, since)) if prev == name => *since,
                _ => {
                    let t = now_ms();
                    *game_since = Some((name.clone(), t));
                    t
                }
            };
            out.push(json!({
                "name": name,
                "type": 0,
                "application_id": id,
                "timestamps": { "start": start },
            }));
        }
        None => *game_since = None,
    }

    // Spotify: parsed from the window title "Artist - Track".
    if let Some((artist, track)) = &snapshot.spotify {
        out.push(json!({
            "name": "Spotify",
            "type": 2,
            "details": track,
            "state": artist,
            "assets": { "large_text": track },
        }));
    }
    out
}

/// A snapshot of local state (lowercased exe names + Spotify now-playing).
#[derive(Default)]
struct Scan {
    exes: Vec<String>,
    spotify: Option<(String, String)>,
}

/// Fetches Discord's public detectable-games list: exe name -> (app id, name).
async fn fetch_detectable() -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    let Ok(res) = reqwest::get(DETECTABLE_URL).await else {
        return map;
    };
    let Ok(apps) = res.json::<Vec<Value>>().await else {
        return map;
    };
    for app in &apps {
        let (Some(id), Some(name)) = (app["id"].as_str(), app["name"].as_str()) else {
            continue;
        };
        for exe in app["executables"].as_array().into_iter().flatten() {
            if exe["is_launcher"].as_bool() == Some(true) || exe["os"].as_str() != Some("win32") {
                continue;
            }
            if let Some(path) = exe["name"].as_str() {
                let base = path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(path)
                    .to_ascii_lowercase();
                if !base.is_empty() {
                    map.entry(base)
                        .or_insert_with(|| (id.to_string(), name.to_string()));
                }
            }
        }
    }
    map
}

// ---------------------------------------------------------------- Windows scan

#[cfg(windows)]
fn scan() -> Scan {
    let (exes, pid_to_exe) = running_processes();
    let spotify = spotify_now_playing(&pid_to_exe);
    Scan { exes, spotify }
}

#[cfg(not(windows))]
fn scan() -> Scan {
    Scan::default()
}

#[cfg(windows)]
fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

#[cfg(windows)]
fn running_processes() -> (Vec<String>, HashMap<u32, String>) {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut exes = Vec::new();
    let mut pid_to_exe = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return (exes, pid_to_exe);
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = wide_to_string(&entry.szExeFile).to_ascii_lowercase();
                if !name.is_empty() {
                    pid_to_exe.insert(entry.th32ProcessID, name.clone());
                    exes.push(name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    (exes, pid_to_exe)
}

#[cfg(windows)]
fn spotify_now_playing(pid_to_exe: &HashMap<u32, String>) -> Option<(String, String)> {
    for (pid, title) in visible_windows() {
        if pid_to_exe.get(&pid).map(String::as_str) != Some("spotify.exe") {
            continue;
        }
        // Playing => "Artist - Track"; paused/idle => "Spotify" / "Spotify Free".
        if let Some((artist, track)) = title.split_once(" - ") {
            let (artist, track) = (artist.trim(), track.trim());
            if !artist.is_empty() && !track.is_empty() {
                return Some((artist.to_string(), track.to_string()));
            }
        }
    }
    None
}

#[cfg(windows)]
fn visible_windows() -> Vec<(u32, String)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible,
    };

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            let out = &mut *(lparam as *mut Vec<(u32, String)>);
            if IsWindowVisible(hwnd) == 0 || GetWindowTextLengthW(hwnd) == 0 {
                return 1;
            }
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len <= 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            out.push((pid, wide_to_string(&buf[..len as usize])));
            1
        }
    }

    let mut out: Vec<(u32, String)> = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut out as *mut _ as LPARAM);
    }
    out
}
