//! Rich message content: image attachments, file cards, link embeds, GIFs,
//! stickers, reactions, reply previews and presence dots.
//!
//! Images are requested through Discord's media proxy at the size they're
//! shown (×2 for sharp HiDPI), so a 4000 px photo downloads as ~800 px.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Label, Margin, Painter, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2,
};
use mimicord::model::{Attachment, Embed, EmbedMedia, Reaction, ReplyTo, StickerItem};

use crate::images::Images;
use crate::theme::{self, Palette, semibold};

const MAX: Vec2 = Vec2::new(400.0, 300.0);

/// What the current settings allow.
#[derive(Clone, Copy)]
pub struct Look {
    pub images: bool,
    pub animate: bool,
}

fn fit(w: u32, h: u32, max: Vec2) -> Vec2 {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let s = (max.x / w).min(max.y / h).min(1.0);
    vec2((w * s).max(32.0), (h * s).max(32.0))
}

/// Asks Discord's media proxy for a copy at (twice) the displayed size.
fn resized(url: &str, size: Vec2) -> String {
    if !(url.contains("media.discordapp.net") || url.contains("images-ext-")) {
        return url.to_string();
    }
    let (w, h) = ((size.x * 2.0).round() as u32, (size.y * 2.0).round() as u32);
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}width={w}&height={h}")
}

pub fn open(ui: &Ui, url: &str) {
    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
}

pub fn status_color(p: &Palette, status: &str) -> Color32 {
    match status {
        "online" => p.green,
        "idle" => p.yellow,
        "dnd" => p.red,
        _ => p.faint,
    }
}

/// Discord-style status badge: dot (online), moon (idle), bar (dnd),
/// hollow ring (offline / invisible). `ring` should match the background.
pub fn paint_status(painter: &Painter, c: Pos2, r: f32, status: &str, ring: Color32) {
    let p = theme::p();
    let color = status_color(&p, status);
    painter.circle_filled(c, r + 2.5, ring);
    painter.circle_filled(c, r, color);
    match status {
        "idle" => {
            painter.circle_filled(c - vec2(r * 0.45, r * 0.45), r * 0.62, ring);
        }
        "dnd" => {
            painter.rect_filled(Rect::from_center_size(c, vec2(r * 1.2, r * 0.42)), 1, ring);
        }
        "online" => {}
        _ => {
            painter.circle_filled(c, r * 0.45, ring);
        }
    }
}

/// Finds an image for a GIF picker entry or converts a known provider's clip.
pub fn gif_url(src: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(src).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let path = url.path();
    let (base, extension) = path.rsplit_once('.')?;
    let ext = extension.to_ascii_lowercase();
    if matches!(ext.as_str(), "gif" | "png" | "webp" | "jpg" | "jpeg") {
        return Some(src.to_owned());
    }
    if !matches!(ext.as_str(), "mp4" | "webm") {
        return None;
    }
    let host = url.host_str()?;
    let gif_path = if host == "media.tenor.com" {
        let (id, name) = base.rsplit_once('/')?;
        let id = id.strip_suffix("AAAPo")?;
        format!("{id}AAAAC/{name}.gif")
    } else if host == "giphy.com" || host.ends_with(".giphy.com") {
        format!("{base}.gif")
    } else {
        return None;
    };
    url.set_path(&gif_path);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

fn is_video_attachment(a: &Attachment) -> bool {
    a.content_type.as_deref().is_some_and(|kind| kind.starts_with("video/"))
        || a.filename.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "webm" | "mov" | "m4v" | "ogv" | "mkv")
        })
}

pub fn is_animated_image_url(url: &str) -> bool {
    reqwest::Url::parse(url).ok().is_some_and(|url| {
        url.path().rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gif") || ext.eq_ignore_ascii_case("webp"))
    })
}

/// A lazily-loaded image that keeps its aspect ratio and opens full size on click.
/// Shows an image. On click it opens the in-app lightbox when `lightbox` is
/// true (the `full` URL is an image), or the browser otherwise (a web page).
#[allow(clippy::too_many_arguments)]
fn picture(
    ui: &mut Ui,
    images: &mut Images,
    look: Look,
    fetch: &str,
    full: &str,
    size: Vec2,
    lightbox: bool,
) -> Response {
    let response = image_preview(ui, images, look, fetch, size, look.animate);
    if response.clicked() {
        if lightbox {
            open_lightbox(ui.ctx(), full);
        } else {
            open(ui, full);
        }
    }
    response
}

// --- In-app image lightbox: a click stashes the URL; the chat view reads it. ---

fn lightbox_id() -> egui::Id {
    egui::Id::NULL.with("mimicord_lightbox_req")
}

#[derive(Clone, Default)]
struct LightboxReq(String);

/// Requests the full-size image overlay for `url`.
pub fn open_lightbox(ctx: &egui::Context, url: &str) {
    if !url.is_empty() {
        ctx.data_mut(|d| d.insert_temp(lightbox_id(), LightboxReq(url.to_string())));
    }
}

/// Takes a pending lightbox request (the image URL), if any.
pub fn take_lightbox(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp::<LightboxReq>(lightbox_id())).map(|r| r.0).filter(|s| !s.is_empty())
}

fn image_preview(ui: &mut Ui, images: &mut Images, look: Look, fetch: &str, size: Vec2, animate: bool) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let r = CornerRadius::same(8);
    ui.painter().rect_filled(rect, r, p.input);
    let note = |ui: &Ui, text: &str| {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), p.faint);
    };
    if !look.images {
        note(ui, "Image (images are off)");
    } else if let Some(uri) = images.media(fetch, animate) {
        egui::Image::from_uri(uri).corner_radius(r).show_loading_spinner(false).paint_at(ui, rect);
    } else if images.failed(fetch) {
        note(ui, "Image unavailable");
    } else {
        note(ui, "Loading…");
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

pub fn attachment(ui: &mut Ui, images: &mut Images, look: Look, a: &Attachment) {
    let p = theme::p();
    if a.is_image() || a.is_gif() {
        let size = fit(a.width.unwrap_or(400), a.height.unwrap_or(300), MAX);
        let animated = a.is_gif() || is_animated_image_url(&a.url);
        let src = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
        let fetch = if animated && !a.url.is_empty() && !images.failed(&a.url) {
            a.url.clone()
        } else if animated {
            src.clone()
        } else {
            resized(src, size)
        };
        picture(ui, images, look, &fetch, if animated || a.url.is_empty() { &fetch } else { &a.url }, size, true).on_hover_text(&a.filename);
        return;
    }
    if is_video_attachment(a) && !a.url.is_empty() {
        let size = fit(a.width.unwrap_or(400), a.height.unwrap_or(225), MAX);
        video_preview(ui, images, look, None, Clip { page: &a.url, source: &a.url, looped: false }, size);
        ui.label(RichText::new(&a.filename).small().color(p.muted));
        return;
    }
    if images.show_audio(ui, a) { return; }
    // Other files: a card with name and size.
    Frame::new().fill(p.input).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_max_width(MAX.x);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(24.0, 30.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(r, 4, p.accent.linear_multiply(0.8));
            painter.rect_filled(Rect::from_min_size(r.right_top() - vec2(9.0, 0.0), vec2(9.0, 9.0)), 2, p.input);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let link = ui.add(
                    Label::new(RichText::new(&a.filename).color(p.link).family(semibold()))
                        .truncate()
                        .sense(Sense::click()),
                );
                if link.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Open / download").clicked() {
                    open(ui, &a.url);
                }
                ui.label(RichText::new(human_size(a.size)).small().color(p.faint));
            });
        });
    });
}

fn media_src(m: &EmbedMedia) -> &str {
    m.proxy_url.as_deref().filter(|s| !s.is_empty()).unwrap_or(&m.url)
}

fn play_overlay(ui: &Ui, rect: Rect) {
    let c = rect.center();
    let painter = ui.painter();
    painter.circle_filled(c, 24.0, Color32::from_black_alpha(170));
    painter.add(Shape::convex_polygon(
        vec![c + vec2(-7.0, -10.0), c + vec2(11.0, 0.0), c + vec2(-7.0, 10.0)],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

struct Clip<'a> {
    page: &'a str,
    source: &'a str,
    looped: bool,
}

fn video_preview(
    ui: &mut Ui, images: &mut Images, look: Look, preview: Option<&EmbedMedia>,
    clip: Clip<'_>, size: Vec2,
) {
    let response = if let Some(image) = preview {
        image_preview(ui, images, look, &resized(media_src(image), size), size, false)
    } else {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        ui.painter().rect_filled(rect, 8, theme::p().input);
        response.on_hover_cursor(CursorIcon::PointingHand)
    };
    let playable = crate::video::supports_preview(clip.source);
    if response.clicked() {
        if !playable || crate::video::open(clip.source, clip.looped).is_err() {
            open(ui, clip.page);
        }
    }
    play_overlay(ui, response.rect);
    response.on_hover_text(if playable { "Play in Mimicord" } else { "Open video in browser" });
}

pub fn embed(ui: &mut Ui, images: &mut Images, look: Look, e: &Embed, store: &mimicord::store::Store) {
    let p = theme::p();
    let page = e.url.as_deref().unwrap_or_default();

    let preview = e.image.as_ref().or(e.thumbnail.as_ref());
    let video = e.video.as_ref();
    let video_url = if page.is_empty() { video.map_or("", |media| media.url.as_str()) } else { page };
    let video_source = video.map_or(video_url, |media| media.url.as_str());
    // Play GIF files in the lightbox and GIFs encoded as video in the built-in player.
    if e.kind == "gifv" {
        let (w, h) = preview.or(video).map_or((300, 200), |m| (m.width.unwrap_or(300), m.height.unwrap_or(200)));
        let size = fit(w, h, MAX);
        let gif = [video_source, page, preview.map_or("", |image| image.url.as_str()), preview.map_or("", media_src)]
            .into_iter()
            .filter_map(gif_url)
            .find(|url| is_animated_image_url(url) && !images.failed(url) && !images.is_still(url));
        if let Some(gif) = gif {
            let fetch = if look.animate { &gif } else { preview.map_or(gif.as_str(), media_src) };
            picture(ui, images, look, fetch, &gif, size, true);
        } else if crate::video::supports_preview(video_source) {
            video_preview(ui, images, look, preview, Clip { page: video_url, source: video_source, looped: true }, size);
        } else if let Some(image) = preview {
            picture(ui, images, look, media_src(image), media_src(image), size, true);
        }
        return;
    }
    if e.kind == "image" && preview.is_some() {
        if let Some(m) = preview {
            let size = fit(m.width.unwrap_or(400), m.height.unwrap_or(300), MAX);
            let full = if page.is_empty() { &m.url } else { page };
            let animated = is_animated_image_url(full) || is_animated_image_url(&m.url);
            let fetch = if animated && is_animated_image_url(full) && !images.failed(full) {
                full.to_owned()
            } else if animated {
                media_src(m).to_owned()
            } else {
                resized(media_src(m), size)
            };
            picture(ui, images, look, &fetch, if animated { &fetch } else { &m.url }, size, true);
        }
        return;
    }

    let is_video = (e.kind == "video" || video.is_some()) && !video_url.is_empty();
    let has_footer = e.footer.as_ref().is_some_and(|f| !f.text.is_empty());
    let has_text = e.title.is_some()
        || e.description.is_some()
        || e.author.is_some()
        || e.provider.is_some()
        || !e.fields.is_empty()
        || has_footer;
    let preview_url = web_link(page).then(|| reqwest::Url::parse(page).ok()).flatten();
    if !has_text && preview.is_none() && !is_video && preview_url.is_none() {
        return;
    }
    let bar = e
        .color
        .filter(|c| *c != 0)
        .map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
        .unwrap_or(p.selected);
    let resp = Frame::new()
        .fill(p.sidebar)
        .corner_radius(8)
        .inner_margin(Margin { left: 16, right: 14, top: 10, bottom: 12 })
        .show(ui, |ui| {
            ui.set_max_width(MAX.x + 32.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            if let Some(pv) = &e.provider
                && !pv.name.is_empty()
            {
                ui.label(RichText::new(&pv.name).small().color(p.muted));
            }
            if let Some(a) = &e.author
                && !a.name.is_empty()
            {
                ui.label(RichText::new(&a.name).small().family(semibold()).color(p.strong));
            }
            if let Some(t) = &e.title {
                if page.is_empty() {
                    crate::message_text::show_fragment(ui, &format!("**{t}**"), images, look, store);
                } else {
                    let resp = ui.add(
                        Label::new(RichText::new(t).family(semibold()).color(p.link))
                        .wrap()
                        .sense(Sense::click()),
                );
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        open(ui, page);
                    }
                }
            }
            if e.title.as_deref().is_none_or(str::is_empty)
                && let Some(url) = &preview_url
                && let Some(host) = url.host_str()
                && ui.link(host).clicked()
            {
                open(ui, page);
            }
            if let Some(d) = &e.description {
                let short: String = d.chars().take(4096).collect();
                let more = if d.chars().count() > 4096 { "…" } else { "" };
                crate::message_text::show_fragment(ui, &format!("{short}{more}"), images, look, store);
            }
            // Rich (bot) embed fields: inline fields share a row, others stack.
            render_fields(ui, &e.fields, images, look, store);
            if is_video {
                ui.add_space(4.0);
                let (w, h) = preview.or(video).map_or((400, 225), |m| (m.width.unwrap_or(400), m.height.unwrap_or(225)));
                video_preview(ui, images, look, preview, Clip { page: video_url, source: video_source, looped: false }, fit(w, h, MAX));
            } else if let Some(m) = &e.image {
                ui.add_space(4.0);
                let size = fit(m.width.unwrap_or(400), m.height.unwrap_or(225), MAX);
                picture(ui, images, look, media_src(m), &m.url, size, true);
            } else if let Some(t) = &e.thumbnail {
                ui.add_space(4.0);
                let size = fit(t.width.unwrap_or(80), t.height.unwrap_or(80), vec2(80.0, 80.0));
                picture(ui, images, look, media_src(t), &t.url, size, true);
            }
            if let Some(f) = e.footer.as_ref().filter(|f| !f.text.is_empty()) {
                ui.add_space(4.0);
                ui.label(RichText::new(&f.text).small().color(p.muted));
            }
        })
        .response;
    let r = resp.rect;
    ui.painter().rect_filled(
        Rect::from_min_size(r.min, vec2(4.0, r.height())),
        CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 },
        bar,
    );
}

/// Renders a rich embed's fields. Inline fields share a row (up to 3), others
/// take a full row — matching how Discord lays bot embeds out.
fn render_fields(ui: &mut Ui, fields: &[mimicord::model::EmbedField], images: &mut Images, look: Look, store: &mimicord::store::Store) {
    let mut i = 0;
    while i < fields.len() {
        if fields[i].inline {
            let mut run = 1;
            while run < 3 && i + run < fields.len() && fields[i + run].inline {
                run += 1;
            }
            ui.add_space(4.0);
            let slice = &fields[i..i + run];
            ui.columns(run, |cols| {
                for (c, field) in slice.iter().enumerate() {
                    field_block(&mut cols[c], field, images, look, store);
                }
            });
            i += run;
        } else {
            ui.add_space(4.0);
            field_block(ui, &fields[i], images, look, store);
            i += 1;
        }
    }
}

fn field_block(ui: &mut Ui, f: &mimicord::model::EmbedField, images: &mut Images, look: Look, store: &mimicord::store::Store) {
    if !f.name.is_empty() {
        crate::message_text::show_fragment(ui, &format!("**{}**", f.name), images, look, store);
    }
    if !f.value.is_empty() {
        crate::message_text::show_fragment(ui, &f.value, images, look, store);
    }
}

pub fn message_components(ui: &mut Ui, components: &[mimicord::model::MessageComponent])
    -> Option<mimicord::model::MessageComponent>
{
    let mut clicked = None;
    draw_components(ui, components, &mut clicked);
    clicked
}

fn draw_components(
    ui: &mut Ui,
    components: &[mimicord::model::MessageComponent],
    clicked: &mut Option<mimicord::model::MessageComponent>,
) {
    for component in components {
        match component.kind {
            1 => {
                ui.horizontal_wrapped(|ui| draw_components(ui, &component.components, clicked));
            }
            2 => {
                let palette = theme::p();
                let label = if component.label.is_empty() {
                    if component.sku_id.is_some() { "Premium" } else { "Open action" }
                } else {
                    &component.label
                };
                let direct = component.url.as_deref().filter(|url| component.style == 5 && web_link(url));
                let action = component.action_id();
                let available = !component.disabled && (direct.is_some() || action.is_some());
                let fill = match component.style {
                    1 => palette.accent,
                    3 => palette.green,
                    4 => palette.red,
                    _ => palette.selected,
                };
                let button = egui::Button::new(RichText::new(label).color(if matches!(component.style, 1 | 3 | 4) {
                    palette.accent_ink()
                } else {
                    palette.strong
                })).fill(fill);
                let hint = match (available, direct) {
                    (false, _) if component.sku_id.is_some() => "Purchases are handled by Discord",
                    (false, _) => "Unavailable",
                    (true, Some(url)) => url,
                    (true, None) => "Use this bot action",
                };
                if ui.add_enabled(available, button).on_hover_text(hint).clicked() {
                    if let Some(url) = direct {
                        open_chat_link(ui, url);
                    } else {
                        *clicked = Some(component.clone());
                    }
                }
            }
            3 | 5..=8 => {
                let label = component.placeholder.as_deref().filter(|label| !label.is_empty())
                    .unwrap_or("Choose an option");
                if ui.add_enabled(component.action_id().is_some(), egui::Button::new(format!("{label}  ▾"))).clicked() {
                    *clicked = Some(component.clone());
                }
            }
            _ => {
                draw_components(ui, &component.components, clicked);
                if let Some(accessory) = &component.accessory {
                    draw_components(ui, std::slice::from_ref(accessory.as_ref()), clicked);
                }
            }
        }
    }
}

fn channel_link(url: &str) -> Option<mimicord::client::ChannelLink> {
    let url = reqwest::Url::parse(url).ok()?;
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.host_str(), Some("discord.com" | "canary.discord.com" | "ptb.discord.com" | "discordapp.com"))
    {
        return None;
    }
    let mut path = url.path_segments()?;
    if path.next()? != "channels" { return None; }
    let guild = path.next()?;
    let channel = path.next()?;
    let message = path.next().filter(|part| !part.is_empty());
    if path.next().is_some() || (guild != "@me" && mimicord::model::sf(guild) == 0)
        || mimicord::model::sf(channel) == 0 || message.is_some_and(|id| mimicord::model::sf(id) == 0)
    {
        return None;
    }
    Some(mimicord::client::ChannelLink {
        guild: Some(guild.to_owned()),
        channel: channel.to_owned(),
        message: message.map(str::to_owned),
    })
}

fn channel_link_id() -> egui::Id {
    egui::Id::NULL.with("open_mimicord_channel")
}

pub fn open_chat_link(ui: &Ui, target: &str) {
    if let Some(link) = channel_link(target) {
        ui.data_mut(|data| data.insert_temp(channel_link_id(), link));
    } else {
        open(ui, target);
    }
}

pub fn open_channel_mention(ui: &Ui, channel: &str) {
    let link = mimicord::client::ChannelLink { guild: None, channel: channel.to_owned(), message: None };
    ui.data_mut(|data| data.insert_temp(channel_link_id(), link));
}

pub fn take_channel_link(ctx: &egui::Context) -> Option<mimicord::client::ChannelLink> {
    ctx.data_mut(|data| data.remove_temp(channel_link_id()))
}

fn web_link(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "https" | "http") && url.host_str().is_some()
            && url.username().is_empty() && url.password().is_none()
    })
}

pub fn sticker_image_url(id: &str, format_type: u8) -> Option<String> {
    let extension = match format_type {
        1 | 2 => "png",
        4 => "gif",
        _ => return None,
    };
    Some(format!("https://media.discordapp.net/stickers/{id}.{extension}?size=160"))
}

pub fn sticker(ui: &mut Ui, images: &mut Images, look: Look, s: &StickerItem) {
    let p = theme::p();
    let Some(url) = sticker_image_url(&s.id, s.format_type) else {
        ui.label(RichText::new(format!("[sticker: {}]", s.name)).italics().color(p.faint));
        return;
    };
    let animate = s.format_type == 4 && look.animate;
    let size = vec2(160.0, 160.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if look.images
        && let Some(uri) = images.media(&url, animate)
    {
        egui::Image::from_uri(uri).show_loading_spinner(false).paint_at(ui, rect);
    } else {
        ui.painter().rect_filled(rect, 12, p.input);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, &s.name, FontId::proportional(13.0), p.muted);
    }
    resp.on_hover_text(&s.name);
}

/// The API string Discord wants for a reaction: a unicode emoji, or `name:id`
/// for a custom one.
fn reaction_api(r: &Reaction) -> String {
    match &r.emoji.id {
        Some(id) => format!("{}:{id}", r.emoji.name.clone().unwrap_or_default()),
        None => r.emoji.name.clone().unwrap_or_default(),
    }
}

/// Draws the reaction chips. Returns the clicked one as (api string, should_add).
pub fn reactions(ui: &mut Ui, images: &mut Images, look: Look, list: &[Reaction]) -> Option<(String, bool)> {
    if list.is_empty() {
        return None;
    }
    let p = theme::p();
    let mut clicked = None;
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for r in list {
            let (fill, stroke) = if r.me {
                (p.accent.linear_multiply(0.22), Stroke::new(1.0, p.accent))
            } else {
                (p.input, Stroke::new(1.0, p.input))
            };
            let name = r.emoji.name.clone().unwrap_or_default();
            let resp = Frame::new()
                .fill(fill)
                .stroke(stroke)
                .corner_radius(8)
                .inner_margin(Margin::symmetric(7, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        let glyph = match r.emoji.id.as_deref() {
                            Some(id) => Some(crate::emoji::Glyph::Custom { id, name: &name, animated: r.emoji.animated }),
                            None => crate::emoji::unicode_glyph(&name),
                        };
                        if let Some(glyph) = glyph {
                            glyph.paint(ui, images, rect, look);
                        } else {
                            ui.painter().with_clip_rect(rect).text(rect.center(), Align2::CENTER_CENTER, &name, FontId::proportional(15.0), p.text);
                        }
                        let color = if r.me { p.strong } else { p.muted };
                        ui.label(RichText::new(r.count.to_string()).small().family(semibold()).color(color));
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(match (r.emoji.id.is_some(), r.me) {
                    (true, true) => format!(":{name}: · Remove reaction"),
                    (true, false) => format!(":{name}: · React"),
                    (false, true) => format!("{name} · Remove reaction"),
                    (false, false) => format!("{name} · React"),
                });
            if resp.clicked() {
                clicked = Some((reaction_api(r), !r.me));
            }
        }
    });
    clicked
}

/// The "replying to" line shown above a reply.
pub fn reply_preview(ui: &mut Ui, r: &ReplyTo, indent: f32) {
    let p = theme::p();
    ui.horizontal(|ui| {
        ui.add_space(indent);
        let (rect, _) = ui.allocate_exact_size(vec2(26.0, 14.0), Sense::hover());
        let painter = ui.painter();
        let stroke = Stroke::new(2.0, p.selected);
        let (x, y) = (rect.left() + 6.0, rect.bottom());
        painter.line_segment([pos2(x, y), pos2(x, rect.center().y)], stroke);
        painter.line_segment([pos2(x, rect.center().y), pos2(rect.right(), rect.center().y)], stroke);
        ui.label(RichText::new(format!("@{}", r.author.display())).small().family(semibold()).color(p.muted));
        let snippet: String = r.content.chars().take(90).collect::<String>().replace('\n', " ");
        let snippet = if snippet.is_empty() { "Click to see attachment".to_string() } else { snippet };
        ui.add(Label::new(RichText::new(snippet).small().color(p.faint)).truncate());
    });
}

#[cfg(test)]
mod tests {
    use super::{gif_url, is_animated_image_url, is_video_attachment};
    use mimicord::model::Attachment;

    #[test]
    fn converts_tenor_and_giphy_clips_to_gifs() {
        assert_eq!(
            gif_url("https://media.tenor.com/abc123AAAPo/cat-dance.mp4").as_deref(),
            Some("https://media.tenor.com/abc123AAAAC/cat-dance.gif")
        );
        assert_eq!(
            gif_url("https://media.giphy.com/media/xyz/giphy.mp4").as_deref(),
            Some("https://media.giphy.com/media/xyz/giphy.gif")
        );
        assert_eq!(gif_url("https://cdn.discordapp.com/a/b/c.gif").as_deref(), Some("https://cdn.discordapp.com/a/b/c.gif"));
        assert_eq!(gif_url("https://example.com/video.mp4"), None);
        assert_eq!(gif_url("https://giphy.com.example.com/video.mp4"), None);
        assert_eq!(
            gif_url("https://media.giphy.com/media/xyz/giphy.webm").as_deref(),
            Some("https://media.giphy.com/media/xyz/giphy.gif")
        );
    }

    #[test]
    fn detects_gifs_with_queries_and_video_attachments_with_missing_metadata() {
        assert!(is_animated_image_url("https://cdn.discordapp.com/example.GIF?token=example"));
        let attachment: Attachment = serde_json::from_str(r#"{"filename":"video.WEBM"}"#).unwrap();
        assert!(is_video_attachment(&attachment));
        let ordinary: Attachment = serde_json::from_str(r#"{"filename":"image.png"}"#).unwrap();
        assert!(!is_video_attachment(&ordinary));
    }
}
