//! Desktop notifications for DMs and mentions, plus window-title
//! unread badges. All local; nothing leaves the machine.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use mimicord::client::Notification;
#[cfg(windows)]
use tauri_winrt_notification::{IconCrop, Toast};
use tokio::runtime::Handle;

/// A stable per-user app id so Windows groups our toasts and shows our name.
/// We register it (name + icon) under HKCU the first time, no admin needed.
#[cfg(windows)]
const APP_ID: &str = "com.mimicord.desktop";

static ICON_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Writes the app icon next to our config so toasts can show it, and registers
/// the app id with Windows (name "Mimicord" + that icon). Call once at start.
pub fn init(icon_png: &[u8]) {
    let path = (|| {
        let dir = crate::settings::config_dir("Mimicord")?;
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("icon.png");
        if !path.exists() {
            std::fs::write(&path, icon_png).ok()?;
        }
        Some(path)
    })();
    #[cfg(windows)]
    register(path.as_deref());
    let _ = ICON_PATH.set(path);
}

/// Registers the AppUserModelID under HKCU so toasts read "Mimicord" with our
/// icon instead of a generic PowerShell entry. Best-effort; failure is fine.
#[cfg(windows)]
fn register(icon: Option<&std::path::Path>) {
    use std::process::Command;
    let key = format!("HKCU\\Software\\Classes\\AppUserModelId\\{APP_ID}");
    let _ = Command::new("reg").args(["add", &key, "/v", "DisplayName", "/t", "REG_SZ", "/d", "Mimicord", "/f"]).output();
    if let Some(icon) = icon.and_then(|p| p.to_str()) {
        let _ = Command::new("reg").args(["add", &key, "/v", "IconUri", "/t", "REG_SZ", "/d", icon, "/f"]).output();
    }
}

/// Shows a desktop toast. The sender's avatar is downloaded (and cached) on
/// the network runtime, then the toast is shown with it — so each toast shows
/// the right person, with the app icon as a fallback.
pub fn show(rt: &Handle, n: &Notification) {
    let n = n.clone();
    rt.spawn(async move {
        let avatar = fetch_avatar(&n.avatar_url).await;
        let _ = tokio::task::spawn_blocking(move || show_now(&n, avatar.as_deref())).await;
    });
}

#[cfg(windows)]
fn show_now(n: &Notification, avatar: Option<&Path>) {
    let mut toast = Toast::new(APP_ID).title(&n.author).text1(&n.body);
    // Second line: where it came from (server/channel), or that it's a DM.
    match &n.context {
        Some(ctx) => toast = toast.text2(ctx),
        None if n.is_dm => toast = toast.text2("Direct Message"),
        None => {}
    }
    // Prefer the sender's avatar; fall back to the app icon.
    let icon = avatar.or_else(|| ICON_PATH.get().and_then(|p| p.as_deref()));
    if let Some(icon) = icon {
        toast = toast.icon(icon, IconCrop::Circular, &n.author);
    }
    // A failed toast must never crash the app.
    let _ = toast.show();
}

#[cfg(target_os = "linux")]
fn show_now(n: &Notification, avatar: Option<&Path>) {
    let mut command = std::process::Command::new("notify-send");
    command.args(["--app-name=Mimicord", "--hint=string:desktop-entry:com.mimicord.desktop"]);
    if let Some(icon) = avatar.or_else(|| ICON_PATH.get().and_then(|path| path.as_deref())) {
        command.arg("--icon").arg(icon);
    }
    let mut body = escape_markup(&n.body);
    if let Some(context) = &n.context {
        body.push('\n');
        body.push_str(&escape_markup(context));
    } else if n.is_dm {
        body.push_str("\nDirect Message");
    }
    let _ = command.arg("--").arg(escape_markup(&n.author)).arg(body).output();
}

#[cfg(target_os = "linux")]
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Downloads an avatar to a per-URL cache file under the temp dir, reusing it
/// if already present. Returns None on any failure (the toast still shows).
async fn fetch_avatar(url: &str) -> Option<PathBuf> {
    if url.is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let dir = std::env::temp_dir().join("mimicord-avatars");
    let path = dir.join(format!("{:016x}.png", h.finish()));
    if path.exists() {
        return Some(path);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let bytes = reqwest::get(url).await.ok()?.bytes().await.ok()?;
    if bytes.len() < 64 {
        return None;
    }
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}
