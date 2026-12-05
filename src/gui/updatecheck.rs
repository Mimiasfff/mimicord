//! In-app updates from the GitHub repo's releases: checking, the Updates
//! settings tab, the "new version" banner, and installing.
//!
//! - Windows: hands over to the bundled `mimicord-setup.exe --update`, which
//!   replaces the app and relaunches it.
//! - Linux (Arch package): downloads the release's `.pkg.tar.zst` and installs
//!   it with `pkexec pacman -U` (the desktop asks for your password), then
//!   offers to restart.
//!
//! The state is global so the banner and the settings tab share it.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, RichText};
use mimicord::update::{self, Release};
use tokio::runtime::Handle;

#[derive(Clone, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Box<Release>),
    Failed(String),
    /// Linux: downloading or installing the package.
    Working(String),
    /// Linux: the new version is installed; restart to use it.
    Installed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
static RUNTIME: OnceLock<(Handle, egui::Context)> = OnceLock::new();
/// Set when the app should quit so an update can replace it.
static QUIT: Mutex<bool> = Mutex::new(false);
/// The user closed the banner for this run.
static BANNER_DISMISSED: Mutex<bool> = Mutex::new(false);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn set_state(state: State) {
    if let Ok(mut s) = STATE.lock() {
        *s = state;
    }
    if let Some((_, ctx)) = RUNTIME.get() {
        ctx.request_repaint();
    }
}

/// Remembers the runtime; call once at start-up. Checks right away if asked.
pub fn init(rt: &Handle, ctx: &egui::Context, check_now: bool) {
    let _ = RUNTIME.set((rt.clone(), ctx.clone()));
    if check_now {
        check();
    }
}

/// True once, after the user chose to quit for an update.
pub fn take_quit_request() -> bool {
    QUIT.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or(false)
}

fn request_quit() {
    if let Ok(mut q) = QUIT.lock() {
        *q = true;
    }
    if let Some((_, ctx)) = RUNTIME.get() {
        ctx.request_repaint();
    }
}

// ------------------------------------------------------------------- token

/// Where a token typed into the Updates tab is saved.
fn token_file() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Mimicord"));
    #[cfg(not(windows))]
    let dir = crate::settings::config_dir("Mimicord");
    Some(dir?.join("update.token"))
}

/// A GitHub token for a private repo, and where it came from.
fn token() -> Option<(String, &'static str)> {
    if let Some(t) = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.trim().is_empty()) {
        return Some((t.trim().to_string(), "the GITHUB_TOKEN variable"));
    }
    if let Some(t) = token_file().and_then(|p| std::fs::read_to_string(p).ok()).filter(|t| !t.trim().is_empty()) {
        return Some((t.trim().to_string(), "your saved token"));
    }
    // The GitHub CLI's login, if it's installed and signed in.
    let out = std::process::Command::new("gh").args(["auth", "token"]).output().ok()?;
    let t = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !t.is_empty()).then_some((t, "your GitHub CLI login"))
}

fn save_token(token: &str) -> std::io::Result<()> {
    let path = token_file().ok_or_else(|| std::io::Error::other("no config folder"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, token.trim())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn forget_token() {
    if let Some(path) = token_file() {
        let _ = std::fs::remove_file(path);
    }
}

// ------------------------------------------------------------------ checks

/// Starts a background check (does nothing while one is running).
pub fn check() {
    let Some((rt, _)) = RUNTIME.get() else { return };
    if matches!(state(), State::Checking | State::Working(_)) {
        return;
    }
    set_state(State::Checking);
    rt.spawn(async move {
        let token = tokio::task::spawn_blocking(token).await.ok().flatten();
        let result = update::latest(token.as_ref().map(|(t, _)| t.as_str())).await;
        set_state(match result {
            Ok(r) if update::is_newer(&r.tag, update::current_version()) => State::Available(Box::new(r)),
            Ok(_) => State::UpToDate,
            Err(e) => State::Failed(format!("{e:#}")),
        });
    });
}

/// Installs the available release (see the module docs per platform).
pub fn install(release: &Release) {
    #[cfg(windows)]
    {
        let _ = release;
        if launch_setup() {
            request_quit();
        } else {
            set_state(State::Failed("The updater (mimicord-setup.exe) isn't next to the app. Download the new version from the releases page.".into()));
        }
    }
    #[cfg(target_os = "linux")]
    linux::install(release.clone());
}

/// Launches the bundled updater (`mimicord-setup.exe --update`).
#[cfg(windows)]
fn launch_setup() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let Some(dir) = me.parent() else { return false };
    let setup = dir.join("mimicord-setup.exe");
    setup.exists() && std::process::Command::new(&setup).arg("--update").current_dir(dir).spawn().is_ok()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    /// Where the packaged app lives; other paths are source builds.
    pub const INSTALLED_EXE: &str = "/usr/bin/mimicord-gui";

    pub fn is_packaged() -> bool {
        std::env::current_exe().is_ok_and(|p| p == std::path::Path::new(INSTALLED_EXE))
    }

    /// The Arch package among the release's files.
    pub fn package_asset(release: &Release) -> Option<&update::Asset> {
        release.assets.iter().find(|a| a.name.starts_with("mimicord-") && a.name.ends_with("-x86_64.pkg.tar.zst"))
    }

    pub fn install(release: Release) {
        let Some((rt, _)) = RUNTIME.get() else { return };
        let Some(asset) = package_asset(&release).cloned() else {
            set_state(State::Failed(format!("Release {} has no Linux package to install.", release.tag)));
            return;
        };
        set_state(State::Working(format!("Downloading {}…", release.tag)));
        rt.spawn(async move {
            let token = tokio::task::spawn_blocking(token).await.ok().flatten();
            let bytes = match update::download(&asset, token.as_ref().map(|(t, _)| t.as_str())).await {
                Ok(b) => b,
                Err(e) => return set_state(State::Failed(format!("Download failed: {e:#}"))),
            };
            let dir = std::env::temp_dir().join("mimicord-update");
            let path = dir.join(&asset.name);
            if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &bytes)) {
                return set_state(State::Failed(format!("Couldn't save the package: {e}")));
            }
            set_state(State::Working("Installing… approve the password prompt.".into()));
            let result = tokio::task::spawn_blocking(move || {
                std::process::Command::new("pkexec").args(["pacman", "-U", "--noconfirm"]).arg(&path).output()
            })
            .await;
            let _ = std::fs::remove_dir_all(&dir);
            set_state(match result {
                Ok(Ok(out)) if out.status.success() => State::Installed(release.tag.clone()),
                // pkexec: 126 = the prompt was dismissed, 127 = not authorized.
                Ok(Ok(out)) if matches!(out.status.code(), Some(126 | 127)) => State::Failed("Update cancelled.".into()),
                Ok(Ok(out)) => {
                    let err = String::from_utf8_lossy(&out.stderr);
                    let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("pacman failed");
                    State::Failed(format!("Install failed: {last}"))
                }
                Ok(Err(e)) => State::Failed(format!("Couldn't run pkexec: {e}")),
                Err(e) => State::Failed(format!("Install failed: {e}")),
            });
        });
    }

    /// Starts the newly installed app and quits this one.
    pub fn restart() {
        if std::process::Command::new(INSTALLED_EXE).spawn().is_ok() {
            request_quit();
        }
    }
}

// ---------------------------------------------------------------------- UI

/// What "Update now" can do on this platform/install, or why it can't.
fn can_install(release: &Release) -> Result<(), String> {
    #[cfg(windows)]
    {
        let _ = release;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        if !linux::is_packaged() {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            return Err(format!(
                "This copy runs from a source build ({exe}). Update the source with git pull and rebuild, or install the package."
            ));
        }
        if linux::package_asset(release).is_none() {
            return Err(format!("Release {} has no Linux package yet.", release.tag));
        }
        Ok(())
    }
}

/// The Updates tab: version, checking and installing.
pub fn version_ui(ui: &mut egui::Ui, check_on_start: &mut bool) {
    use crate::settings::{hint, primary_button};
    let p = crate::theme::p();

    egui::Grid::new("update_info").num_columns(2).spacing([24.0, 12.0]).show(ui, |ui| {
        ui.label("Installed");
        ui.label(RichText::new(format!("Mimicord {}", update::current_version())).family(crate::theme::semibold()).color(p.strong));
        ui.end_row();
        ui.label("Updates from");
        ui.hyperlink_to(update::repo(), format!("https://github.com/{}/releases", update::repo()));
        ui.end_row();
    });
    ui.add_space(12.0);

    let state = state();
    let busy = matches!(state, State::Checking | State::Working(_));
    ui.horizontal(|ui| {
        if primary_button(ui, !busy, "Check for updates").clicked() {
            check();
        }
        if busy {
            ui.spinner();
        }
    });
    ui.add_space(4.0);
    let status = |ui: &mut egui::Ui, text: &str, color: egui::Color32| {
        ui.label(RichText::new(text).size(14.5).color(color));
    };
    match &state {
        State::Idle => {}
        State::Checking => status(ui, "Checking GitHub…", p.text),
        State::UpToDate => status(ui, &format!("✓ You're up to date ({}).", update::current_version()), p.green),
        State::Failed(e) => status(ui, e, p.red),
        State::Working(text) => status(ui, text, p.text),
        State::Installed(tag) => {
            status(ui, &format!("✓ {tag} is installed. Restart Mimicord to use it."), p.green);
            #[cfg(target_os = "linux")]
            if primary_button(ui, true, "Restart now").clicked() {
                linux::restart();
            }
        }
        State::Available(release) => {
            status(ui, &format!("Mimicord {} is available.", release.tag), p.strong);
            ui.horizontal(|ui| {
                if can_install(release).is_ok() && primary_button(ui, true, "Update now").clicked() {
                    install(release);
                }
                if ui.button("Release page").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&release.url));
                }
            });
            if let Err(why) = can_install(release) {
                hint(ui, why);
            }
            if !release.notes.trim().is_empty() {
                ui.add_space(6.0);
                egui::CollapsingHeader::new(RichText::new("What's new").family(crate::theme::semibold()))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                            ui.label(release.notes.trim());
                        });
                    });
            }
        }
    }

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(4.0);
    ui.checkbox(check_on_start, "Check for updates when Mimicord starts");
}

/// The Updates tab: the GitHub token for a private repo.
pub fn access_ui(ui: &mut egui::Ui, token_draft: &mut String) {
    use crate::settings::{hint, primary_button};
    match token() {
        Some((_, from)) => hint(ui, format!("Using {from}.")),
        None => hint(ui, "No GitHub token found. A private repo needs one with read access to its contents."),
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(token_draft).password(true).hint_text("Paste a GitHub token").desired_width(220.0));
        if primary_button(ui, !token_draft.trim().is_empty(), "Save").clicked() {
            match save_token(token_draft) {
                Ok(()) => token_draft.clear(),
                Err(e) => set_state(State::Failed(format!("Couldn't save the token: {e}"))),
            }
        }
    });
    if token_file().is_some_and(|p| p.exists()) && ui.button("Forget saved token").clicked() {
        forget_token();
    }
}

/// A slim bar across the top when a new version is available or installed.
pub fn banner(ui: &mut egui::Ui) {
    let state = state();
    if BANNER_DISMISSED.lock().is_ok_and(|d| *d) {
        return;
    }
    let text = match &state {
        State::Available(r) => format!("A new version of Mimicord is available ({}).", r.tag),
        State::Working(t) => t.clone(),
        State::Installed(tag) => format!("{tag} is installed. Restart to use it."),
        _ => return,
    };
    let p = crate::theme::p();
    egui::Panel::top("update_banner")
        .exact_size(38.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.accent).inner_margin(egui::Margin::symmetric(14, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(text).family(crate::theme::semibold()).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new("Later").color(egui::Color32::WHITE)).clicked()
                        && let Ok(mut d) = BANNER_DISMISSED.lock()
                    {
                        *d = true;
                    }
                    let action = match &state {
                        State::Available(r) if can_install(r).is_ok() => Some("Update now"),
                        State::Available(_) => Some("View release"),
                        #[cfg(target_os = "linux")]
                        State::Installed(_) => Some("Restart now"),
                        _ => None,
                    };
                    let Some(action) = action else { return };
                    let button = egui::Button::new(RichText::new(action).family(crate::theme::semibold()).color(p.accent))
                        .fill(egui::Color32::WHITE)
                        .corner_radius(8);
                    if ui.add(button).clicked() {
                        match &state {
                            State::Available(r) if can_install(r).is_ok() => install(r),
                            State::Available(r) => ui.ctx().open_url(egui::OpenUrl::new_tab(&r.url)),
                            #[cfg(target_os = "linux")]
                            State::Installed(_) => linux::restart(),
                            _ => {}
                        }
                    }
                });
            });
        });
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn finds_the_arch_package_asset() {
        use mimicord::update::{Asset, Release};
        let asset = |name: &str| Asset { name: name.into(), id: 1, browser_download_url: String::new() };
        let release = Release {
            tag: "v0.1.6".into(),
            version: "0.1.6".into(),
            assets: vec![asset("mimicord-gui.exe"), asset("mimicord-0.1.6-1-x86_64.pkg.tar.zst")],
            notes: String::new(),
            url: String::new(),
        };
        assert_eq!(super::linux::package_asset(&release).unwrap().name, "mimicord-0.1.6-1-x86_64.pkg.tar.zst");
    }
}
