use std::{
    io::Cursor,
    num::{NonZeroU16, NonZeroU32},
    sync::{Arc, mpsc},
    time::Duration,
};

use eframe::egui::{self, Frame, Margin, RichText, Ui};
use mimicord::model::Attachment;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use tokio::runtime::Handle;

use crate::{media, theme};

const MAX_AUDIO: usize = 64 * 1024 * 1024;
const MAX_OPUS_FILE: usize = 12 * 1024 * 1024;
const MAX_OPUS_SECONDS: usize = 20 * 60;
const OPUS_RATE: NonZeroU32 = NonZeroU32::new(48_000).unwrap();

pub struct Audio {
    url: Option<String>,
    waiting: Option<mpsc::Receiver<Result<Recording, &'static str>>>,
    download: Option<tokio::task::AbortHandle>,
    track: Option<Track>,
    error: Option<String>,
    seek: Option<f64>,
    volume: f32,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            url: None,
            waiting: None,
            download: None,
            track: None,
            error: None,
            seek: None,
            volume: 100.0,
        }
    }
}

enum Recording {
    File(Arc<[u8]>),
    Opus(OpusSource),
}

impl Recording {
    fn prepare(bytes: Vec<u8>, voice_message: bool) -> Result<Self, &'static str> {
        let first_page = bytes.get(26).map_or(0, |count| 27 + usize::from(*count));
        let opus = bytes.starts_with(b"OggS")
            && bytes
                .get(first_page..)
                .is_some_and(|body| body.starts_with(b"OpusHead"));
        if voice_message || opus {
            return decode_opus(&bytes).map(Self::Opus);
        }
        Ok(Self::File(bytes.into()))
    }

    fn append(&self, player: &Player) -> Result<Option<Duration>, &'static str> {
        let duration = match self {
            Self::File(bytes) => {
                let source =
                    decode(bytes.clone()).map_err(|_| "This audio format isn't supported.")?;
                let duration = source.total_duration();
                player.append(source);
                duration
            }
            Self::Opus(samples) => {
                player.append(samples.clone());
                samples.total_duration()
            }
        };
        Ok(duration)
    }
}

struct Track {
    player: Player,
    _device: MixerDeviceSink,
    recording: Recording,
    duration: Option<Duration>,
}

fn voice_message(attachment: &Attachment) -> bool {
    attachment
        .waveform
        .as_ref()
        .is_some_and(|waveform| !waveform.is_empty())
}

fn source(attachment: &Attachment) -> Option<&str> {
    let audio = voice_message(attachment)
        || attachment
            .content_type
            .as_deref()
            .is_some_and(|kind| kind.starts_with("audio/"))
        || attachment
            .filename
            .rsplit_once('.')
            .is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac"
                )
            });
    if !audio {
        return None;
    }
    let url = reqwest::Url::parse(&attachment.url).ok()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some("cdn.discordapp.com" | "media.discordapp.net")
        ))
    .then_some(attachment.url.as_str())
}

impl Audio {
    pub fn stop(&mut self) {
        if let Some(download) = self.download.take() {
            download.abort();
        }
        *self = Self {
            volume: self.volume,
            ..Self::default()
        };
    }

    pub fn show(&mut self, ui: &mut Ui, rt: &Handle, file: &Attachment) -> bool {
        let Some(url) = source(file) else {
            return false;
        };
        self.finish_load();
        let voice = voice_message(file);
        let limit = if voice { MAX_OPUS_FILE } else { MAX_AUDIO };
        let active = self.url.as_deref() == Some(url);
        let loading = active && self.waiting.is_some();
        let mut start = false;
        let p = theme::p();
        Frame::new()
            .fill(p.input)
            .stroke(egui::Stroke::new(1.0, p.selected))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width().min(376.0));
                ui.horizontal(|ui| {
                    let title = if voice {
                        "Voice message"
                    } else {
                        &file.filename
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Open file").clicked() {
                            media::open(ui, url);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(title).strong().color(p.strong))
                                    .truncate(),
                            )
                            .on_hover_text(&file.filename);
                        });
                    });
                });
                ui.add_space(3.0);
                let track = if active { self.track.as_ref() } else { None };
                let known_duration = file
                    .duration_secs
                    .filter(|seconds| *seconds > 0.0 && *seconds <= 86_400.0)
                    .map(Duration::from_secs_f64);
                let total = track.and_then(|track| track.duration).or(known_duration);
                let playing =
                    track.is_some_and(|track| !track.player.is_paused() && !track.player.empty());
                if playing {
                    ui.ctx().request_repaint_after(Duration::from_millis(120));
                }
                ui.horizontal(|ui| {
                    let label = if loading {
                        "Loading…"
                    } else if playing {
                        "Pause"
                    } else {
                        "Play"
                    };
                    let response = ui
                        .add_enabled_ui(!loading && file.size <= limit as u64, |ui| {
                            ui.add_sized(
                                [68.0, 25.0],
                                egui::Button::new(label).fill(if playing {
                                    p.selected
                                } else {
                                    p.hover
                                }),
                            )
                        })
                        .inner;
                    if response.clicked() {
                        if let Some(track) = track {
                            if playing {
                                track.player.pause();
                            } else if track.player.empty() {
                                match track.recording.append(&track.player) {
                                    Ok(_) => track.player.play(),
                                    Err(error) => self.error = Some(error.to_owned()),
                                }
                            } else {
                                track.player.play();
                            }
                        } else {
                            start = true;
                        }
                    }

                    let elapsed = track.map_or(Duration::ZERO, |track| track.player.get_pos());
                    if let Some(total) = total.filter(|duration| !duration.is_zero()) {
                        let length = total.as_secs_f64();
                        let mut position = self
                            .seek
                            .filter(|_| active)
                            .unwrap_or(elapsed.as_secs_f64())
                            .min(length);
                        ui.spacing_mut().slider_width = (ui.available_width() - 85.0).max(30.0);
                        let progress = ui
                            .add_enabled(
                                track.is_some_and(|track| !track.player.empty()),
                                egui::Slider::new(&mut position, 0.0..=length)
                                    .show_value(false)
                                    .trailing_fill(true),
                            )
                            .on_hover_text("Seek audio");
                        if progress.dragged() {
                            self.seek = Some(position);
                        }
                        if progress.drag_stopped() || (progress.changed() && !progress.dragged()) {
                            self.seek = None;
                            if let Some(track) = track
                                && track
                                    .player
                                    .try_seek(Duration::from_secs_f64(position))
                                    .is_err()
                            {
                                self.error = Some("This audio file can't seek.".into());
                            }
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                clock(Duration::from_secs_f64(position)),
                                clock(total)
                            ))
                            .small()
                            .monospace()
                            .color(p.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(clock(elapsed))
                                .small()
                                .monospace()
                                .color(p.muted),
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Volume").small().color(p.muted));
                    ui.spacing_mut().slider_width = ui.available_width().min(110.0);
                    if ui
                        .add(
                            egui::Slider::new(&mut self.volume, 0.0..=100.0)
                                .step_by(1.0)
                                .show_value(false)
                                .trailing_fill(true),
                        )
                        .on_hover_text("Playback volume")
                        .changed()
                        && let Some(track) = &self.track
                    {
                        track.player.set_volume(self.volume / 100.0);
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", self.volume))
                            .small()
                            .monospace()
                            .color(p.muted),
                    );
                });
                if file.size > limit as u64 {
                    ui.label(
                        RichText::new("File is too large for inline playback.")
                            .small()
                            .color(p.muted),
                    );
                } else if active && let Some(error) = &self.error {
                    ui.label(RichText::new(error).small().color(p.red));
                }
            });
        if start {
            self.load(ui, rt, url, voice, limit);
        }
        true
    }

    fn load(&mut self, ui: &Ui, rt: &Handle, url: &str, voice: bool, limit: usize) {
        self.stop();
        self.url = Some(url.to_owned());
        let requested = url.to_owned();
        let context = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.waiting = Some(receive);
        self.download = Some(
            rt.spawn(async move {
                let result = match download(&requested, limit).await {
                    Ok(bytes) => {
                        tokio::task::spawn_blocking(move || Recording::prepare(bytes, voice))
                            .await
                            .unwrap_or(Err("Couldn't prepare this recording."))
                    }
                    Err(error) => Err(error),
                };
                let _ = send.send(result);
                context.request_repaint();
            })
            .abort_handle(),
        );
    }

    fn finish_load(&mut self) {
        let Some(rx) = &self.waiting else {
            return;
        };
        let data = match rx.try_recv() {
            Ok(data) => data,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Audio download stopped."),
        };
        self.waiting = None;
        self.download = None;
        let result = data.and_then(|recording| {
            let device = DeviceSinkBuilder::open_default_sink()
                .map_err(|_| "Couldn't open the default audio device.")?;
            let player = Player::connect_new(device.mixer());
            player.set_volume(self.volume / 100.0);
            let duration = recording.append(&player)?;
            Ok(Track {
                player,
                _device: device,
                recording,
                duration,
            })
        });
        match result {
            Ok(track) => self.track = Some(track),
            Err(error) => self.error = Some(error.to_owned()),
        }
    }
}

#[derive(Clone)]
struct OpusSource {
    samples: Arc<Vec<i16>>,
    channels: NonZeroU16,
    position: usize,
}

impl Iterator for OpusSource {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = *self.samples.get(self.position)?;
        self.position += 1;
        Some(rodio::Sample::from(sample) / 32_768.0)
    }
}

impl Source for OpusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        OPUS_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        let frames = self.samples.len() / usize::from(self.channels.get());
        Some(Duration::from_secs_f64(
            frames as f64 / f64::from(OPUS_RATE.get()),
        ))
    }

    fn try_seek(&mut self, time: Duration) -> Result<(), rodio::source::SeekError> {
        let frames = (time.as_secs_f64() * f64::from(OPUS_RATE.get())) as usize;
        self.position = frames
            .saturating_mul(usize::from(self.channels.get()))
            .min(self.samples.len());
        Ok(())
    }
}

fn decode_opus(bytes: &[u8]) -> Result<OpusSource, &'static str> {
    use fabric_opus::{MultistreamDecoder, OpusHead};

    const INVALID: &str = "This Ogg Opus recording couldn't be decoded.";
    if bytes.len() > MAX_OPUS_FILE {
        return Err("This Ogg Opus file is too large for inline playback.");
    }
    let packets = fabric_ogg::packets(bytes).map_err(|_| INVALID)?;
    let header = packets
        .iter()
        .find(|packet| packet.first && packet.data.starts_with(b"OpusHead"))
        .ok_or(INVALID)?;
    let head = OpusHead::parse(&header.data).map_err(|_| INVALID)?;
    let channels = NonZeroU16::new(head.channels.into())
        .filter(|channels| channels.get() <= 2)
        .ok_or("Inline Opus playback supports mono or stereo audio.")?;
    let width = usize::from(channels.get());
    let max_frames = OPUS_RATE.get() as usize * (MAX_OPUS_SECONDS + 1);
    let gain = head.gain();
    let mut decoder = MultistreamDecoder::new(&head).map_err(|_| INVALID)?;
    let mut samples = Vec::new();
    let mut end_granule = None;
    for packet in packets
        .iter()
        .filter(|packet| packet.serial == header.serial && !packet.first)
    {
        if packet.data.starts_with(b"OpusTags") {
            continue;
        }
        let decoded = decoder.decode(&packet.data).map_err(|_| INVALID)?;
        if samples.len() + decoded.len() > max_frames * width {
            return Err("This Ogg Opus recording is too long for inline playback.");
        }
        // Keep long messages seekable without retaining a full-size float buffer.
        samples.extend(
            decoded
                .into_iter()
                .map(|sample| (sample * gain * 32_768.0) as i16),
        );
        if packet.last {
            end_granule = packet.granule.and_then(|value| usize::try_from(value).ok());
            break;
        }
    }
    if let Some(end) = end_granule {
        samples.truncate(end.saturating_mul(width));
    }
    let skip = usize::from(head.pre_skip) * width;
    if samples.len() <= skip {
        return Err(INVALID);
    }
    samples.drain(..skip);
    Ok(OpusSource {
        samples: Arc::new(samples),
        channels,
        position: 0,
    })
}

fn decode(bytes: Arc<[u8]>) -> Result<Decoder<Cursor<Arc<[u8]>>>, rodio::decoder::DecoderError> {
    Decoder::builder()
        .with_byte_len(bytes.len() as u64)
        .with_seekable(true)
        .with_data(Cursor::new(bytes))
        .build()
}

async fn download(url: &str, limit: usize) -> Result<Vec<u8>, &'static str> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|_| "Could not start the audio download.")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "Audio is unavailable. Its attachment link may have expired.")?;
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err("This audio file is too large for inline playback.");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Audio download interrupted.")?
    {
        if bytes.len() + chunk.len() > limit {
            return Err("This audio file is too large for inline playback.");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_retains_duration_and_seeks() {
        const RATE: u32 = 8_000;
        const DATA_SIZE: u32 = RATE * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + DATA_SIZE).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&DATA_SIZE.to_le_bytes());
        bytes.resize(bytes.len() + DATA_SIZE as usize, 0);
        let mut audio = decode(bytes.into()).unwrap();
        assert_eq!(audio.total_duration(), Some(Duration::from_secs(1)));
        audio.try_seek(Duration::from_millis(750)).unwrap();
        assert!(audio.next().is_some());
    }

    #[test]
    fn discord_voice_message_decodes_and_can_seek() {
        // A mono Ogg stream with one 20 ms Opus silence packet and 312 samples of pre-skip.
        let hex = "4f6767530002000000000000000001000000000000001c9ff5d901134f707573486561640101380180bb00000000004f6767530000000000000000000001000000010000008758601a01104f7075735461677300000000000000004f6767530004c00300000000000001000000020000002993b0dd0103f8fffe";
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let Recording::Opus(mut audio) = Recording::prepare(bytes, false).unwrap() else {
            panic!("Expected an Ogg Opus source");
        };
        assert_eq!(audio.channels().get(), 1);
        assert_eq!(audio.total_duration(), Some(Duration::from_micros(13_500)));
        audio.try_seek(Duration::from_millis(10)).unwrap();
        assert!(audio.next().unwrap().is_finite());

        let message: Attachment = serde_json::from_value(serde_json::json!({
            "filename":"voice-message.ogg", "url":"https://cdn.discordapp.com/attachments/1/2/voice-message.ogg",
            "duration_secs":0.0135, "waveform":"AAEC"
        })).unwrap();
        assert!(voice_message(&message));
        assert_eq!(message.duration_secs, Some(0.0135));
        assert!(source(&message).is_some());
        assert!(decode_opus(b"OggS").is_err());
    }

    #[test]
    fn volume_survives_stopping_audio() {
        let mut audio = Audio {
            volume: 37.0,
            ..Audio::default()
        };
        audio.stop();
        assert_eq!(audio.volume, 37.0);
    }
}
