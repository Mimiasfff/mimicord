//! Downloads profile pictures and server icons from Discord's CDN and hands
//! the bytes to egui, which decodes them in the background and caches them
//! as small GPU textures.
//!
//! Kept light on purpose: only small sizes are requested (64–96 px), at most
//! a few downloads run at once, and images are only fetched when something
//! on screen actually needs them.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use mimicord::model::sf;
use tokio::runtime::Handle;

const CDN: &str = "https://cdn.discordapp.com";
const MAX_IN_FLIGHT: usize = 8;
/// Above this many chat images, ones not seen for `MEDIA_IDLE` are freed.
const MEDIA_SOFT_CAP: usize = 40;
const MEDIA_IDLE: Duration = Duration::from_secs(60);

enum State {
    Queued,
    Ready {
        animated_uri: Option<String>,
        animation_plays: Option<bool>,
    },
    Failed,
}

pub struct Images {
    audio: crate::audio::Audio,
    audio_channel: Option<String>,
    ctx: egui::Context,
    rt: Handle,
    http: reqwest::Client,
    state: HashMap<String, State>,
    queue: VecDeque<(String, String)>,
    in_flight: usize,
    tx: Sender<(String, Option<Vec<u8>>)>,
    rx: Receiver<(String, Option<Vec<u8>>)>,
    enabled: bool,
    /// Chat media key -> when it was last on screen.
    media_used: HashMap<String, Instant>,
}

impl Images {
    pub fn new(ctx: egui::Context, rt: Handle, enabled: bool) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("mimicord/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        let (tx, rx) = channel();
        Self {
            audio: crate::audio::Audio::default(),
            audio_channel: None,
            ctx,
            rt,
            http,
            state: HashMap::new(),
            queue: VecDeque::new(),
            in_flight: 0,
            tx,
            rx,
            enabled,
            media_used: HashMap::new(),
        }
    }

    /// A single download provides both the static preview and the animation.
    pub fn media(&mut self, url: &str, animate: bool) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let key = media_key(url);
        self.media_used.insert(key.clone(), Instant::now());
        let uri = self.request(key, || url.to_owned())?;
        if animate
            && let Some(State::Ready { animated_uri: Some(animated_uri), animation_plays }) = self.state.get_mut(&uri)
        {
            if animation_plays.is_none() {
                // Initialize the format-specific decoder before selecting a frame.
                // The normal first paint would decode it after frame selection,
                // which leaves an idle window without timing information.
                let image = egui::Image::from_uri(animated_uri.as_str());
                if let Ok(egui::load::TexturePoll::Pending { .. }) =
                    image.load_for_size(&self.ctx, egui::Vec2::splat(1.0))
                {
                    self.ctx.request_repaint_after(Duration::from_millis(16));
                    return Some(animated_uri.clone());
                }
                let id = egui::Id::unique(animated_uri.as_str());
                *animation_plays = Some(self.ctx.data_mut(|data| {
                    let Some(durations) = data.get_temp::<egui::FrameDurations>(id) else {
                        return false;
                    };
                    if durations.all().len() <= 1 {
                        return false;
                    }
                    if durations.all().any(|delay| delay.as_millis() < 20) {
                        // A zero delay otherwise makes egui skip every frame.
                        let delays = durations.all().map(|delay| {
                            if delay.as_millis() < 20 { Duration::from_millis(100) } else { *delay }
                        }).collect();
                        data.insert_temp(id, egui::FrameDurations::new(delays));
                    }
                    true
                }));
            }
            if *animation_plays == Some(true) {
                return Some(animated_uri.clone());
            }
        }
        Some(uri)
    }

    /// Copy the displayed image through the platform clipboard integration.
    pub fn copy_image(&self, url: &str) -> bool {
        let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = self.ctx.try_load_bytes(&media_key(url)) else {
            return false;
        };
        let Ok(image) = image::load_from_memory(&bytes) else {
            return false;
        };
        let rgba = image.into_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        self.ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(size, &rgba));
        true
    }

    /// A candidate that has loaded as a still can be replaced with a playable rendition.
    pub fn is_still(&self, url: &str) -> bool {
        matches!(
            self.state.get(&media_key(url)),
            Some(State::Ready { animated_uri: None, .. } | State::Ready { animation_plays: Some(false), .. })
        )
    }

    /// True once a download failed or returned something other than an image.
    pub fn failed(&self, url: &str) -> bool {
        matches!(self.state.get(&media_key(url)), Some(State::Failed))
    }

    /// Turning images off also frees the textures already loaded.
    pub fn show_audio(&mut self, ui: &mut egui::Ui, attachment: &mimicord::model::Attachment) -> bool {
        self.audio.show(ui, &self.rt, attachment)
    }

    pub fn set_audio_channel(&mut self, channel: Option<&str>) {
        if self.audio_channel.as_deref() != channel {
            self.stop_audio();
            self.audio_channel = channel.map(str::to_owned);
        }
    }

    pub fn stop_audio(&mut self) {
        self.audio.stop();
    }

    pub fn set_enabled(&mut self, on: bool) {
        if !on {
            for (key, state) in &self.state {
                forget_ready(&self.ctx, key, state);
            }
            self.state.clear();
            self.queue.clear();
            self.media_used.clear();
        }
        self.enabled = on;
    }

    /// Collects finished downloads and frees chat media that hasn't been on
    /// screen for a while. Call once per frame.
    pub fn pump(&mut self) {
        let now = Instant::now();
        if self.media_used.len() > MEDIA_SOFT_CAP {
            let stale: Vec<String> = self
                .media_used
                .iter()
                .filter(|(_, t)| now.duration_since(**t) > MEDIA_IDLE)
                .map(|(k, _)| k.clone())
                .collect();
            for key in stale {
                self.media_used.remove(&key);
                if let Some(state) = self.state.remove(&key) {
                    forget_ready(&self.ctx, &key, &state);
                }
            }
        }
        while let Ok((key, bytes)) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            if !matches!(self.state.get(&key), Some(State::Queued)) {
                continue;
            }
            let state = match bytes {
                Some(bytes) if image::guess_format(&bytes).is_ok() => {
                    let animated_uri = if self.media_used.contains_key(&key) {
                        animation_extension(&bytes).map(|extension| format!("{key}.{extension}"))
                    } else {
                        None
                    };
                    let bytes = egui::load::Bytes::from(bytes);
                    if let Some(uri) = &animated_uri {
                        self.ctx.include_bytes(uri.clone(), bytes.clone());
                    }
                    self.ctx.include_bytes(key.clone(), bytes);
                    State::Ready { animated_uri, animation_plays: None }
                }
                _ => State::Failed,
            };
            self.state.insert(key, state);
        }
        self.start_queued();
    }

    fn start_queued(&mut self) {
        while self.in_flight < MAX_IN_FLIGHT
            && let Some((key, url)) = self.queue.pop_front()
        {
            self.in_flight += 1;
            let (http, tx, ctx) = (self.http.clone(), self.tx.clone(), self.ctx.clone());
            self.rt.spawn(async move {
                let bytes = async {
                    let res = http.get(&url).send().await.ok()?;
                    if !res.status().is_success() {
                        return None;
                    }
                    res.bytes().await.ok().map(|b| b.to_vec())
                }
                .await;
                let _ = tx.send((key, bytes));
                ctx.request_repaint();
            });
        }
    }

    /// Returns the egui image URI once the image is downloaded, and queues
    /// the download the first time it's asked for.
    fn request(&mut self, key: String, url: impl FnOnce() -> String) -> Option<String> {
        if !self.enabled {
            return None;
        }
        match self.state.get(&key) {
            Some(State::Ready { .. }) => return Some(key),
            Some(_) => return None,
            None => {}
        }
        self.state.insert(key.clone(), State::Queued);
        self.queue.push_back((key, url()));
        self.start_queued();
        None
    }

    pub fn avatar(&mut self, user_id: &str, hash: Option<&str>) -> Option<String> {
        match hash {
            Some(h) => self.request(format!("bytes://mimicord/avatar/{user_id}/{h}"), || {
                format!("{CDN}/avatars/{user_id}/{h}.webp?size=64")
            }),
            None => {
                let idx = (sf(user_id) >> 22) % 6;
                self.request(format!("bytes://mimicord/default-avatar/{idx}"), || {
                    format!("{CDN}/embed/avatars/{idx}.png")
                })
            }
        }
    }

    pub fn guild_icon(&mut self, guild_id: &str, hash: Option<&str>) -> Option<String> {
        let h = hash?;
        self.request(format!("bytes://mimicord/icon/{guild_id}/{h}"), || {
            format!("{CDN}/icons/{guild_id}/{h}.webp?size=96")
        })
    }

    pub fn group_icon(&mut self, channel_id: &str, hash: Option<&str>) -> Option<String> {
        let h = hash?;
        self.request(format!("bytes://mimicord/group-icon/{channel_id}/{h}"), || {
            format!("{CDN}/channel-icons/{channel_id}/{h}.webp?size=64")
        })
    }
}

fn media_key(url: &str) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hash);
    format!("bytes://mimicord/media/{:016x}", hash.finish())
}

fn animation_extension(bytes: &[u8]) -> Option<&'static str> {
    if egui::has_gif_magic_header(bytes) {
        return Some("gif");
    }
    if matches!(image::guess_format(bytes), Ok(image::ImageFormat::WebP))
        && image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|decoder| decoder.has_animation())
    {
        return Some("webp");
    }
    None
}

fn forget_ready(ctx: &egui::Context, key: &str, state: &State) {
    if let State::Ready { animated_uri, .. } = state {
        ctx.forget_image(key);
        if let Some(uri) = animated_uri {
            let id = egui::Id::unique(uri);
            let count = ctx.data_mut(|data| {
                let count = data.get_temp::<egui::FrameDurations>(id).map_or(0, |frames| frames.all().len());
                data.remove::<egui::FrameDurations>(id);
                count
            });
            ctx.forget_image(uri);
            for index in 0..count {
                ctx.forget_image(&format!("{uri}#{index}"));
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[tokio::test]
    async fn moving_gif_and_still_preview_share_one_download() {
        check_gif_frames(100).await;
        check_gif_frames(0).await;
    }

    async fn check_gif_frames(delay: u32) {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let mut images = Images::new(ctx.clone(), Handle::current(), true);
        let url = "https://example.com/animation";
        let key = media_key(url);
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for color in [Rgba([255, 0, 0, 255]), Rgba([0, 255, 0, 255])] {
                encoder.encode_frame(Frame::from_parts(
                    RgbaImage::from_pixel(1, 1, color), 0, 0, Delay::from_numer_denom_ms(delay, 1),
                )).unwrap();
            }
        }
        images.state.insert(key.clone(), State::Queued);
        images.media_used.insert(key.clone(), Instant::now());
        images.tx.send((key.clone(), Some(bytes))).unwrap();
        images.pump();

        ctx.begin_pass(egui::RawInput { time: Some(0.0), ..Default::default() });
        assert_eq!(images.media(url, false).as_deref(), Some(key.as_str()));
        let animated = images.media(url, true).unwrap();
        assert!(animated.ends_with(".gif"));
        assert!(images.queue.is_empty());
        let image = egui::Image::from_uri(animated);
        let egui::load::TexturePoll::Ready { texture: first_frame } =
            image.load_for_size(&ctx, egui::vec2(120.0, 80.0)).unwrap()
        else { panic!("Expected a decoded inline frame") };
        let mut first = ctx.end_pass();
        first.textures_delta.clear();
        assert!(first.viewport_output[&egui::ViewportId::ROOT].repaint_delay <= Duration::from_millis(100));

        ctx.begin_pass(egui::RawInput { time: Some(0.15), ..Default::default() });
        let full = egui::Image::from_uri(images.media(url, true).unwrap())
            .fit_to_exact_size(egui::vec2(800.0, 600.0));
        assert!(full.source(&ctx).uri().unwrap().ends_with("#1"));
        let egui::load::TexturePoll::Ready { texture: second_frame } =
            full.load_for_size(&ctx, egui::vec2(800.0, 600.0)).unwrap()
        else { panic!("Expected a decoded full-view frame") };
        assert_ne!(first_frame.id, second_frame.id);
        assert!(images.copy_image(url));
        let mut frame = ctx.end_pass();
        frame.textures_delta.clear();
        assert!(frame.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyImage(image) if image.resolution() == [1, 1])
        }));
    }
}
