//! In-app "a new version is available" check, and launching the updater.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use mimicord::update;
use tokio::runtime::Handle;

/// Private-repo token, same sources the installer uses (optional).
fn token() -> Option<String> {
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let path = PathBuf::from(base).join("Mimicord").join("update.token");
        if let Ok(t) = std::fs::read_to_string(path)
            && !t.trim().is_empty()
        {
            return Some(t.trim().to_string());
        }
    }
    std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty())
}

/// Starts a background check. Sends `Some(tag)` if a newer release exists,
/// `None` otherwise (including on any error — update checks are best-effort).
pub fn spawn(rt: &Handle, ctx: &egui::Context) -> Receiver<Option<String>> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    rt.spawn(async move {
        let result = update::latest(token().as_deref()).await;
        let newer = result.ok().filter(|r| update::is_newer(&r.tag, update::current_version())).map(|r| r.tag);
        let _ = tx.send(newer);
        ctx.request_repaint();
    });
    rx
}

/// Launches the bundled updater (`mimicord-setup.exe`) to update and relaunch.
/// Returns true if it started (the app should then exit).
pub fn launch_updater() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let Some(dir) = me.parent() else { return false };
    let setup = dir.join("mimicord-setup.exe");
    if !setup.exists() {
        return false;
    }
    std::process::Command::new(&setup).arg("--update").current_dir(dir).spawn().is_ok()
}

/// Where to point the user when the updater isn't bundled (dev builds).
pub fn releases_page() -> String {
    format!("https://github.com/{}/releases/latest", update::repo())
}
