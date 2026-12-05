//! Notification sounds: the built-in sound, your own imported sounds,
//! per-server/per-person rules and a per-source cooldown.
//!
//! The built-in sound is compiled in. Imported sounds live in
//! `<config>/Mimicord/sounds/`. Windows plays WAV files with `PlaySound`;
//! Linux plays them with PipeWire (`pw-play`), falling back to PulseAudio
//! (`paplay`) or ALSA (`aplay`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use eframe::egui;
use mimicord::client::{Alert, AlertKind, Source};
use serde::{Deserialize, Serialize};

static BUILT_IN: &[u8] = include_bytes!("../../assets/notification.wav");
pub const BUILT_IN_NAME: &str = "notification.wav";

/// A burst of messages from different places still plays one sound at a time.
const MIN_GAP: Duration = Duration::from_millis(1500);
/// Imported sounds bigger than this are refused (notification sounds are short).
const MAX_SOUND_BYTES: u64 = 5 * 1024 * 1024;

/// Formats the player can handle. Windows' PlaySound only does WAV.
#[cfg(windows)]
pub const FORMATS: &[&str] = &["wav"];
#[cfg(not(windows))]
pub const FORMATS: &[&str] = &["wav", "ogg", "oga", "opus", "flac", "mp3"];

/// Which incoming messages play a sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SoundMode {
    Off,
    /// DMs, @mentions and @everyone/@here.
    Pings,
    /// Every new message in a chat you aren't looking at.
    #[default]
    All,
}

impl SoundMode {
    pub fn label(self) -> &'static str {
        match self {
            SoundMode::Off => "Off",
            SoundMode::Pings => "Pings & DMs",
            SoundMode::All => "All messages",
        }
    }

    pub fn wants(self, kind: AlertKind) -> bool {
        match self {
            SoundMode::Off => false,
            SoundMode::Pings => kind == AlertKind::Ping,
            SoundMode::All => true,
        }
    }
}

/// A per-server or per-person override. `None` fields use the defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SoundRule {
    /// Display name, remembered so Settings can list it.
    pub name: String,
    pub mode: Option<SoundMode>,
    /// File name in the sounds folder; `None` uses the default sound.
    pub sound: Option<String>,
}

/// The sound settings, kept inside `Settings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    pub mode: SoundMode,
    /// Default sound file name in the sounds folder; `None` = built-in.
    pub sound: Option<String>,
    /// At most one sound per server or person in this many seconds.
    pub cooldown_secs: u32,
    /// Keyed by `Source::key()` (`server:…`, `user:…`, `group:…`).
    pub rules: BTreeMap<String, SoundRule>,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self { mode: SoundMode::All, sound: None, cooldown_secs: 60, rules: BTreeMap::new() }
    }
}

impl SoundSettings {
    /// What to play for this alert, or `None` if it should stay quiet.
    /// A rule for the sender wins over a rule for the server or group.
    pub fn resolve(&self, alert: &Alert) -> Option<Option<String>> {
        let user_rule = self.rules.get(&Source::User(alert.author_id.clone()).key());
        let place_rule = self.rules.get(&alert.source.key());
        let mode = user_rule.and_then(|r| r.mode).or(place_rule.and_then(|r| r.mode)).unwrap_or(self.mode);
        if !mode.wants(alert.kind) {
            return None;
        }
        let sound = user_rule.and_then(|r| r.sound.clone()).or(place_rule.and_then(|r| r.sound.clone()));
        Some(sound.or_else(|| self.sound.clone()))
    }
}

/// Decides which alerts make a sound, applying the cooldowns.
#[derive(Default)]
pub struct Player {
    last_any: Option<Instant>,
    last_by_source: HashMap<Source, Instant>,
}

impl Player {
    pub fn alert(&mut self, settings: &SoundSettings, alerts: &[Alert]) {
        if let Some(sound) = self.pick(settings, alerts, Instant::now()) {
            play(sound.as_deref());
        }
    }

    /// Returns the sound to play now (a ping wins over a plain message), if any.
    fn pick(&mut self, settings: &SoundSettings, alerts: &[Alert], now: Instant) -> Option<Option<String>> {
        let cooldown = Duration::from_secs(settings.cooldown_secs.into());
        let ready = |source: &Source| self.last_by_source.get(source).is_none_or(|t| now.duration_since(*t) >= cooldown);
        let (alert, sound) = alerts
            .iter()
            .filter(|a| ready(&a.source))
            .filter_map(|a| Some((a, settings.resolve(a)?)))
            .max_by_key(|(a, _)| a.kind == AlertKind::Ping)?;
        if self.last_any.is_some_and(|t| now.duration_since(t) < MIN_GAP) {
            return None;
        }
        self.last_any = Some(now);
        self.last_by_source.insert(alert.source.clone(), now);
        self.last_by_source.retain(|_, t| now.duration_since(*t) < cooldown);
        Some(sound)
    }
}

// ------------------------------------------------------------------ library

pub fn sounds_dir() -> Option<PathBuf> {
    Some(crate::settings::config_dir("Mimicord")?.join("sounds"))
}

/// The imported sounds, by file name, sorted.
pub fn list() -> Vec<String> {
    let Some(dir) = sounds_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| has_supported_extension(n))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The name shown for a sound choice.
pub fn display_name(sound: Option<&str>) -> String {
    match sound {
        None => "Built-in".into(),
        Some(name) => Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.into()),
    }
}

fn has_supported_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| FORMATS.iter().any(|f| f.eq_ignore_ascii_case(e)))
}

/// Copies a sound file into the sounds folder and returns its new name.
pub fn import(from: &Path) -> Result<String> {
    let name = from.file_name().and_then(|n| n.to_str()).context("the file name isn't valid text")?;
    if !has_supported_extension(name) {
        bail!("{name}: use a {} file", FORMATS.join(", ").to_uppercase());
    }
    let size = std::fs::metadata(from).with_context(|| format!("couldn't read {name}"))?.len();
    if size > MAX_SOUND_BYTES {
        bail!("{name} is over 5 MB; notification sounds should be short");
    }
    let dir = sounds_dir().context("no config folder")?;
    std::fs::create_dir_all(&dir).context("couldn't create the sounds folder")?;
    let target = unique_name(&dir, &sanitize(name));
    std::fs::copy(from, dir.join(&target)).with_context(|| format!("couldn't copy {name}"))?;
    Ok(target)
}

/// Writes a sound (built-in when `None`) to a file the user picked.
pub fn export(sound: Option<&str>, to: &Path) -> Result<()> {
    match sound {
        None => std::fs::write(to, BUILT_IN)?,
        Some(name) => {
            std::fs::copy(path_of(name).context("sound not found")?, to)?;
        }
    }
    Ok(())
}

pub fn delete(name: &str) -> Result<()> {
    std::fs::remove_file(path_of(name).context("sound not found")?)?;
    Ok(())
}

/// Path of an imported sound, if it still exists.
fn path_of(name: &str) -> Option<PathBuf> {
    // Names come from settings; never let one escape the sounds folder.
    if name.contains(['/', '\\']) || name.starts_with('.') {
        return None;
    }
    let path = sounds_dir()?.join(name);
    path.is_file().then_some(path)
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')') { c } else { '_' })
        .collect();
    cleaned.trim_start_matches('.').to_string()
}

fn unique_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    (2..).map(|n| format!("{stem} ({n}).{ext}")).find(|n| !dir.join(n).exists()).expect("a free name")
}

// ------------------------------------------------------------------ dialogs

/// The last import/export result, shown under the sound list.
static STATUS: Mutex<Option<String>> = Mutex::new(None);

pub fn status() -> Option<String> {
    STATUS.lock().ok()?.clone()
}

fn set_status(text: String) {
    if let Ok(mut s) = STATUS.lock() {
        *s = Some(text);
    }
}

/// Opens a file picker and imports the chosen sounds (in the background).
pub fn import_dialog(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let files = rfd::FileDialog::new()
            .set_title("Add notification sounds")
            .add_filter("Sounds", FORMATS)
            .pick_files()
            .unwrap_or_default();
        let mut done = Vec::new();
        for file in files {
            match import(&file) {
                Ok(name) => done.push(display_name(Some(&name))),
                Err(e) => set_status(format!("{e:#}")),
            }
        }
        if !done.is_empty() {
            set_status(format!("Added {}.", done.join(", ")));
        }
        ctx.request_repaint();
    });
}

/// Opens a save dialog and writes a copy of the sound there (in the background).
pub fn export_dialog(ctx: &egui::Context, sound: Option<String>) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let file_name = sound.clone().unwrap_or_else(|| BUILT_IN_NAME.into());
        let ext = Path::new(&file_name).extension().and_then(|e| e.to_str()).unwrap_or("wav").to_string();
        let Some(to) = rfd::FileDialog::new()
            .set_title("Save notification sound")
            .set_file_name(&file_name)
            .add_filter("Sound", &[ext.as_str()])
            .save_file()
        else {
            return;
        };
        match export(sound.as_deref(), &to) {
            Ok(()) => set_status(format!("Saved {}.", to.display())),
            Err(e) => set_status(format!("Couldn't save the sound: {e:#}")),
        }
        ctx.request_repaint();
    });
}

/// Shows the sounds folder in the file manager.
pub fn open_folder() {
    let Some(dir) = sounds_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(windows)]
    let opener = "explorer";
    #[cfg(not(windows))]
    let opener = "xdg-open";
    let _ = std::process::Command::new(opener).arg(dir).spawn();
}

// ----------------------------------------------------------------- playback

/// Starts a sound (built-in when `None` or missing) and returns at once.
pub fn play(sound: Option<&str>) {
    let path = sound.and_then(path_of);
    play_now(path);
}

#[cfg(windows)]
fn play_now(path: Option<PathBuf>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT};
    match path {
        // SAFETY: the wide string is NUL-terminated and only read during the call.
        Some(path) => unsafe {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
        },
        // SAFETY: with SND_MEMORY the first argument points at an in-memory WAV;
        // BUILT_IN is 'static, so it outlives the asynchronous playback.
        None => unsafe {
            PlaySoundW(BUILT_IN.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        },
    }
}

#[cfg(target_os = "linux")]
fn play_now(path: Option<PathBuf>) {
    std::thread::spawn(move || {
        let Some(path) = path.or_else(built_in_file) else { return };
        for player in ["pw-play", "paplay", "aplay"] {
            let mut cmd = std::process::Command::new(player);
            if player == "aplay" {
                cmd.arg("-q");
            }
            let started = cmd
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            // Wait so the process is reaped; this is our own thread.
            if let Ok(mut child) = started {
                let _ = child.wait();
                return;
            }
        }
    });
}

/// Writes the built-in sound to the config folder (once per version of it).
#[cfg(target_os = "linux")]
fn built_in_file() -> Option<PathBuf> {
    let dir = crate::settings::config_dir("Mimicord")?;
    let path = dir.join(BUILT_IN_NAME);
    let current = std::fs::metadata(&path).is_ok_and(|m| m.len() == BUILT_IN.len() as u64);
    if !current {
        std::fs::create_dir_all(&dir).ok()?;
        let tmp = dir.join("notification.wav.tmp");
        std::fs::write(&tmp, BUILT_IN).ok()?;
        std::fs::rename(&tmp, &path).ok()?;
    }
    Some(path)
}

// ----------------------------------------------------------------------- UI

/// Mode + sound choices for one server or person, used in right-click menus.
pub fn rule_menu(ui: &mut egui::Ui, settings: &mut SoundSettings, key: String, name: &str) {
    let default_mode = settings.mode;
    let rule = settings.rules.get(&key).cloned().unwrap_or_default();
    let mut mode = rule.mode;
    let mut sound = rule.sound.clone();

    ui.label(egui::RichText::new("Play a sound for").size(12.5).color(crate::theme::p().muted));
    ui.radio_value(&mut mode, None, format!("Default ({})", default_mode.label()));
    for m in [SoundMode::All, SoundMode::Pings, SoundMode::Off] {
        ui.radio_value(&mut mode, Some(m), m.label());
    }
    ui.separator();
    ui.label(egui::RichText::new("Sound").size(12.5).color(crate::theme::p().muted));
    ui.radio_value(&mut sound, None, format!("Default ({})", display_name(settings.sound.as_deref())));
    let mut choices: Vec<Option<String>> = vec![Some(String::new())];
    choices.extend(list().into_iter().map(Some));
    for choice in choices {
        // `Some("")` stands for "the built-in sound" explicitly.
        let label = match choice.as_deref() {
            Some("") => "Built-in".to_string(),
            other => display_name(other),
        };
        if ui.radio_value(&mut sound, choice.clone(), label).clicked() {
            play(choice.as_deref().filter(|s| !s.is_empty()));
        }
    }

    let changed = mode != rule.mode || sound != rule.sound;
    if changed {
        if mode.is_none() && sound.is_none() {
            settings.rules.remove(&key);
        } else {
            settings.rules.insert(key.clone(), SoundRule { name: name.to_string(), mode, sound });
        }
    }
    if settings.rules.contains_key(&key) {
        ui.separator();
        if ui.button("Reset to default").clicked() {
            settings.rules.remove(&key);
            ui.close();
        }
    }
}

/// A combo box choosing between the built-in sound and imported ones.
/// `allow_default` adds a "Default" entry (stored as `None`).
pub fn sound_picker(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, value: &mut Option<String>, sounds: &[String], allow_default: bool) {
    let shown = match value.as_deref() {
        None if allow_default => "Default".to_string(),
        Some("") => "Built-in".to_string(),
        other => display_name(other),
    };
    egui::ComboBox::from_id_salt(id).selected_text(shown).show_ui(ui, |ui| {
        if allow_default {
            ui.selectable_value(value, None, "Default");
            ui.selectable_value(value, Some(String::new()), "Built-in");
        } else {
            ui.selectable_value(value, None, "Built-in");
        }
        for name in sounds {
            ui.selectable_value(value, Some(name.clone()), display_name(Some(name)));
        }
    });
}

use crate::settings::{choice, hint, primary_button};

/// A rounded row inside a card, for list items.
fn list_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = crate::theme::p();
    egui::Frame::new()
        .fill(crate::theme::mix(p.input, p.bg, 0.35))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Settings: when to play, which sound, and the cooldown.
pub fn settings_ui(ui: &mut egui::Ui, s: &mut SoundSettings, sounds: &[String]) {
    egui::Grid::new("sound_grid").num_columns(2).spacing([24.0, 14.0]).show(ui, |ui| {
        ui.label("Play for");
        ui.horizontal(|ui| {
            choice(ui, &mut s.mode, SoundMode::All, SoundMode::All.label())
                .on_hover_text("New messages in chats you aren't looking at");
            choice(ui, &mut s.mode, SoundMode::Pings, SoundMode::Pings.label())
                .on_hover_text("DMs, @mentions and @everyone");
            choice(ui, &mut s.mode, SoundMode::Off, SoundMode::Off.label());
        });
        ui.end_row();
        ui.label("Sound");
        ui.horizontal(|ui| {
            sound_picker(ui, "default_sound", &mut s.sound, sounds, false);
            if ui.button("▶ Play").clicked() {
                play(s.sound.as_deref());
            }
        });
        ui.end_row();
        ui.label("Cooldown");
        ui.add(egui::Slider::new(&mut s.cooldown_secs, 0..=600).suffix(" s"));
        ui.end_row();
    });
    ui.add_space(4.0);
    hint(ui, "Each server or person plays at most one sound per cooldown, so busy chats don't spam you.");
}

/// Settings: imported sounds, with play / save a copy / remove.
pub fn library_ui(ui: &mut egui::Ui, s: &mut SoundSettings, sounds: &[String]) {
    let p = crate::theme::p();
    let mut removed = None;
    ui.spacing_mut().item_spacing.y = 8.0;
    let mut row = |ui: &mut egui::Ui, sound: Option<&String>| {
        list_row(ui, |ui| {
            ui.horizontal(|ui| {
                let name = display_name(sound.map(String::as_str));
                ui.label(egui::RichText::new(name).family(crate::theme::semibold()).color(p.strong));
                if sound.is_none() {
                    ui.label(egui::RichText::new("built in").size(12.0).color(p.muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(name) = sound
                        && ui.button("Remove").clicked()
                    {
                        match delete(name) {
                            Ok(()) => removed = Some(name.clone()),
                            Err(e) => set_status(format!("Couldn't remove {name}: {e:#}")),
                        }
                    }
                    if ui.button("Save a copy…").clicked() {
                        export_dialog(ui.ctx(), sound.cloned());
                    }
                    if ui.button("▶").on_hover_text("Play").clicked() {
                        play(sound.map(String::as_str));
                    }
                });
            });
        });
    };
    row(ui, None);
    for name in sounds {
        row(ui, Some(name));
    }
    if let Some(name) = removed {
        // Anything that used it goes back to the default sound.
        if s.sound.as_deref() == Some(name.as_str()) {
            s.sound = None;
        }
        for rule in s.rules.values_mut() {
            if rule.sound.as_deref() == Some(name.as_str()) {
                rule.sound = None;
            }
        }
        s.rules.retain(|_, r| r.mode.is_some() || r.sound.is_some());
        set_status(format!("Removed {}.", display_name(Some(&name))));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if primary_button(ui, true, "Add sounds…").clicked() {
            import_dialog(ui.ctx());
        }
        if ui.button("Open sounds folder").clicked() {
            open_folder();
        }
    });
    hint(ui, format!("Formats: {}. Up to 5 MB each.", FORMATS.join(", ").to_uppercase()));
    if let Some(text) = status() {
        ui.label(egui::RichText::new(text).color(p.accent_text()));
    }
}

/// Settings: the per-server and per-person rules.
pub fn rules_ui(ui: &mut egui::Ui, s: &mut SoundSettings, sounds: &[String]) {
    let p = crate::theme::p();
    if s.rules.is_empty() {
        hint(ui, "Right-click a server icon, a DM or a member to give them their own sound, or mute them.");
        return;
    }
    let default_mode = s.mode;
    let mut remove = None;
    ui.spacing_mut().item_spacing.y = 8.0;
    for (key, rule) in s.rules.iter_mut() {
        let kind = match key.split(':').next() {
            Some("server") => "Server",
            Some("group") => "Group DM",
            _ => "Person",
        };
        let name = if rule.name.is_empty() { key.clone() } else { rule.name.clone() };
        list_row(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&name).family(crate::theme::semibold()).color(p.strong));
                ui.label(egui::RichText::new(kind).size(12.0).color(p.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Reset").on_hover_text("Back to the default sound settings").clicked() {
                        remove = Some(key.clone());
                    }
                });
            });
            ui.horizontal(|ui| {
                let shown = rule.mode.map_or_else(|| format!("Default ({})", default_mode.label()), |m| m.label().to_string());
                egui::ComboBox::from_id_salt(("rule_mode", key.as_str())).width(170.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut rule.mode, None, "Default");
                    for m in [SoundMode::All, SoundMode::Pings, SoundMode::Off] {
                        ui.selectable_value(&mut rule.mode, Some(m), m.label());
                    }
                });
                sound_picker(ui, ("rule_sound", key.as_str()), &mut rule.sound, sounds, true);
            });
        });
    }
    if let Some(key) = remove {
        s.rules.remove(&key);
    }
    s.rules.retain(|_, r| r.mode.is_some() || r.sound.is_some());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(kind: AlertKind, source: Source, author: &str) -> Alert {
        Alert { kind, source, author_id: author.into() }
    }

    fn server(id: &str) -> Source {
        Source::Server(id.into())
    }

    #[test]
    fn modes_pick_the_right_alerts() {
        assert!(!SoundMode::Off.wants(AlertKind::Ping));
        assert!(!SoundMode::Pings.wants(AlertKind::Message));
        assert!(SoundMode::Pings.wants(AlertKind::Ping));
        assert!(SoundMode::All.wants(AlertKind::Message));
    }

    #[test]
    fn rules_override_defaults_and_people_beat_servers() {
        let mut s = SoundSettings::default();
        s.rules.insert("server:1".into(), SoundRule { name: "Busy".into(), mode: Some(SoundMode::Pings), sound: Some("a.wav".into()) });
        s.rules.insert("user:9".into(), SoundRule { name: "Friend".into(), mode: Some(SoundMode::All), sound: None });

        // Server rule: plain messages muted, pings use its sound.
        assert_eq!(s.resolve(&alert(AlertKind::Message, server("1"), "5")), None);
        assert_eq!(s.resolve(&alert(AlertKind::Ping, server("1"), "5")), Some(Some("a.wav".into())));
        // The friend's rule wins inside that server; sound falls back to the server's.
        assert_eq!(s.resolve(&alert(AlertKind::Message, server("1"), "9")), Some(Some("a.wav".into())));
        // Elsewhere: defaults.
        assert_eq!(s.resolve(&alert(AlertKind::Message, server("2"), "5")), Some(None));
        s.mode = SoundMode::Off;
        assert_eq!(s.resolve(&alert(AlertKind::Ping, server("2"), "5")), None);
    }

    #[test]
    fn one_sound_per_source_per_cooldown() {
        let s = SoundSettings::default();
        let mut p = Player::default();
        let t0 = Instant::now();
        let a = [alert(AlertKind::Message, server("1"), "5")];
        let b = [alert(AlertKind::Message, server("2"), "5")];
        assert!(p.pick(&s, &a, t0).is_some());
        // Same server within a minute: quiet. Another server after the short gap: plays.
        assert!(p.pick(&s, &a, t0 + Duration::from_secs(10)).is_none());
        assert!(p.pick(&s, &b, t0 + Duration::from_secs(10)).is_some());
        assert!(p.pick(&s, &a, t0 + Duration::from_secs(59)).is_none());
        assert!(p.pick(&s, &a, t0 + Duration::from_secs(61)).is_some());
    }

    #[test]
    fn a_muted_source_does_not_use_up_the_slot() {
        let mut s = SoundSettings::default();
        s.rules.insert("server:1".into(), SoundRule { mode: Some(SoundMode::Off), ..Default::default() });
        let mut p = Player::default();
        let both = [alert(AlertKind::Message, server("1"), "5"), alert(AlertKind::Ping, server("2"), "6")];
        assert!(p.pick(&s, &both, Instant::now()).is_some());
    }

    #[test]
    fn import_names_stay_inside_the_folder() {
        assert_eq!(sanitize("../evil/x.wav"), "_evil_x.wav");
        assert_eq!(sanitize(".hidden.wav"), "hidden.wav");
        assert!(path_of("../settings.json").is_none());
        assert!(has_supported_extension("Ding.WAV"));
        assert!(!has_supported_extension("ding.exe"));
    }

    #[test]
    fn bundled_sound_is_a_wav() {
        assert_eq!(&BUILT_IN[0..4], b"RIFF");
        assert_eq!(&BUILT_IN[8..12], b"WAVE");
    }
}
