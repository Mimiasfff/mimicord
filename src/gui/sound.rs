//! Notification sound for new messages and pings.
//!
//! The sound is built into the binary. Windows plays it from memory with
//! `PlaySound`; Linux writes it next to the settings once and plays it with
//! PipeWire (`pw-play`), falling back to PulseAudio (`paplay`) or ALSA (`aplay`).

use std::time::{Duration, Instant};

use mimicord::client::Alert;
use serde::{Deserialize, Serialize};

static SOUND: &[u8] = include_bytes!("../../assets/notification.wav");

/// A burst of messages plays one sound, not one per message.
const MIN_GAP: Duration = Duration::from_millis(1500);

/// Which incoming messages play the notification sound.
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
    /// Whether this batch of alerts should make a sound.
    pub fn wants(self, alerts: &[Alert]) -> bool {
        match self {
            SoundMode::Off => false,
            SoundMode::Pings => alerts.contains(&Alert::Ping),
            SoundMode::All => !alerts.is_empty(),
        }
    }
}

#[derive(Default)]
pub struct Player {
    last: Option<Instant>,
}

impl Player {
    /// Plays the sound for these alerts unless one played very recently.
    pub fn alert(&mut self, mode: SoundMode, alerts: &[Alert]) {
        if !mode.wants(alerts) {
            return;
        }
        let now = Instant::now();
        if self.last.is_some_and(|t| now.duration_since(t) < MIN_GAP) {
            return;
        }
        self.last = Some(now);
        play();
    }
}

/// Starts the sound and returns at once. Failures are silent.
#[cfg(windows)]
pub fn play() {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // SAFETY: with SND_MEMORY the first argument points at an in-memory WAV;
    // SOUND is 'static, so it outlives the asynchronous playback.
    unsafe {
        PlaySoundW(SOUND.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(target_os = "linux")]
pub fn play() {
    std::thread::spawn(|| {
        let Some(path) = sound_file() else { return };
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
fn sound_file() -> Option<std::path::PathBuf> {
    let dir = crate::settings::config_dir("Mimicord")?;
    let path = dir.join("notification.wav");
    let current = std::fs::metadata(&path).is_ok_and(|m| m.len() == SOUND.len() as u64);
    if !current {
        std::fs::create_dir_all(&dir).ok()?;
        let tmp = dir.join("notification.wav.tmp");
        std::fs::write(&tmp, SOUND).ok()?;
        std::fs::rename(&tmp, &path).ok()?;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_pick_the_right_alerts() {
        let msg = [Alert::Message];
        let ping = [Alert::Message, Alert::Ping];
        assert!(!SoundMode::Off.wants(&ping));
        assert!(!SoundMode::Pings.wants(&msg));
        assert!(SoundMode::Pings.wants(&ping));
        assert!(SoundMode::All.wants(&msg));
        assert!(!SoundMode::All.wants(&[]));
    }

    #[test]
    fn bundled_sound_is_a_wav() {
        assert_eq!(&SOUND[0..4], b"RIFF");
        assert_eq!(&SOUND[8..12], b"WAVE");
    }
}
