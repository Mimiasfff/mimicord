//! The user profile popup: a Discord-style card with banner/accent header,
//! avatar, bio, pronouns, "member since", mutual servers & friends, and an
//! editable private note.
//!
//! `show` is called during drawing (while the store is borrowed), so it can't
//! touch the client directly — it returns a `ProfileAction` the caller applies
//! afterwards (fetch the profile, or save the note).

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Margin, Popup, Rect, Response, RichText, Sense,
    TextEdit, Ui, pos2, vec2,
};
use mimicord::store::Store;

use crate::{
    images::Images,
    media::paint_status,
    theme::{self, semibold},
};

const CDN: &str = "https://cdn.discordapp.com";
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

#[derive(Clone)]
pub enum ProfileAction {
    /// Fetch this user's full profile + note.
    Fetch(String),
    /// Save (or clear, with "") the note on this user.
    SaveNote(String, String),
}

/// egui-memory key where an open profile stashes its pending action, so the
/// top-level chat view can apply it after drawing (the call sites are deep in
/// free functions that can't reach the client).
fn pending_id() -> egui::Id {
    egui::Id::NULL.with("mimicord_pending_profile_action")
}

/// Wrapper so the action can live in egui temp data (which needs `Default`).
#[derive(Clone, Default)]
struct Pending(Option<ProfileAction>);

/// Takes any pending profile action stashed by a popup this frame.
pub fn take_pending(ctx: &egui::Context) -> Option<ProfileAction> {
    ctx.data_mut(|d| d.remove_temp::<Pending>(pending_id())).and_then(|p| p.0)
}

/// Shows the profile popup for `response`. Any action is stashed in ctx data
/// (read it with `pending_id()` after the frame is drawn).
pub fn show(
    response: &Response,
    images: &mut Images,
    user_id: &str,
    display_name: &str,
    username: Option<&str>,
    avatar: Option<&str>,
    store: &Store,
) {
    response.clone().on_hover_cursor(CursorIcon::PointingHand);
    let inner = Popup::from_toggle_button_response(response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(320.0).gap(6.0).show(|ui| {
        card(ui, images, user_id, display_name, username, avatar, store)
    });
    let Some(inner) = inner else { return };
    // Fetch on first open; a note edit supersedes it (the fetch already ran).
    let mut action = None;
    let needs_fetch = !user_id.is_empty()
        && user_id.bytes().all(|b| b.is_ascii_digit())
        && store.full_profiles.get(user_id).is_none_or(|p| !p.loaded);
    if needs_fetch {
        action = Some(ProfileAction::Fetch(user_id.to_string()));
    }
    if let Some(save) = inner.inner {
        action = Some(save);
    }
    if let Some(action) = action {
        response.ctx.data_mut(|d| d.insert_temp(pending_id(), Pending(Some(action))));
    }
}

fn created_at(user_id: &str) -> Option<String> {
    let id: u64 = user_id.parse().ok()?;
    let secs = ((id >> 22).checked_add(DISCORD_EPOCH_MS)? / 1000) as i64;
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.format("%b %-d, %Y").to_string())
}

#[allow(clippy::too_many_arguments)]
fn card(
    ui: &mut Ui,
    images: &mut Images,
    user_id: &str,
    display_name: &str,
    username: Option<&str>,
    avatar: Option<&str>,
    store: &Store,
) -> Option<ProfileAction> {
    let p = theme::p();
    let mut action = None;
    let profile = store.full_profiles.get(user_id);
    let presence = store.presences.get(user_id);
    let username = username.or_else(|| store.profiles.get(user_id).map(|u| u.username.as_str()));

    ui.spacing_mut().item_spacing.y = 6.0;

    // --- Banner / accent header with the avatar overlapping it. ---
    let width = ui.available_width();
    let header_h = 60.0;
    let (header, _) = ui.allocate_exact_size(vec2(width, header_h + 28.0), Sense::hover());
    let banner_rect = Rect::from_min_size(header.min, vec2(width, header_h));
    let accent = profile
        .and_then(|pr| pr.accent_color)
        .map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
        .unwrap_or(p.accent);
    ui.painter().rect_filled(banner_rect, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, accent);
    if let Some(hash) = profile.and_then(|pr| pr.banner.as_deref()) {
        let ext = if hash.starts_with("a_") { "gif" } else { "png" };
        let url = format!("{CDN}/banners/{user_id}/{hash}.{ext}?size=480");
        if let Some(uri) = images.media(&url, false) {
            egui::Image::from_uri(uri)
                .corner_radius(CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                .paint_at(ui, banner_rect);
        }
    }
    // Avatar, overlapping the banner's bottom-left.
    let av_size = 68.0;
    let av_center = pos2(header.left() + 16.0 + av_size / 2.0, banner_rect.bottom());
    ui.painter().circle_filled(av_center, av_size / 2.0 + 5.0, p.sidebar);
    let av_rect = Rect::from_center_size(av_center, vec2(av_size, av_size));
    if let Some(uri) = images.avatar(user_id, avatar) {
        egui::Image::from_uri(uri).corner_radius((av_size / 2.0) as u8).paint_at(ui, av_rect);
    } else {
        ui.painter().circle_filled(av_center, av_size / 2.0, p.input);
        if let Some(initial) = display_name.chars().next() {
            ui.painter().text(av_center, Align2::CENTER_CENTER, initial.to_uppercase().to_string(), FontId::new(28.0, semibold()), p.strong);
        }
    }
    if let Some(presence) = presence {
        paint_status(ui.painter(), av_center + vec2(av_size / 2.0 - 7.0, av_size / 2.0 - 7.0), 7.0, &presence.status, p.sidebar);
    }

    // --- Body in a rounded inner panel. ---
    Frame::new().fill(p.bg).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(display_name).family(semibold()).size(18.0).color(p.strong));
        if let Some(username) = username.filter(|n| !n.is_empty() && *n != display_name) {
            ui.label(RichText::new(format!("@{username}")).color(p.muted));
        }
        if let Some(pronouns) = profile.and_then(|pr| pr.pronouns.as_deref()).filter(|t| !t.trim().is_empty()) {
            ui.label(RichText::new(pronouns).small().color(p.muted));
        }

        if let Some(identity) = store.server_identity(user_id) {
            crate::account_controls::server_tag(ui, images, store, identity);
        }

        // Profile badges (Nitro, HypeSquad, Active Developer, …).
        if let Some(badges) = profile.map(|pr| &pr.badges).filter(|b| !b.is_empty()) {
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for b in badges {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                    let url = format!("https://cdn.discordapp.com/badge-icons/{}.png?size=24", b.icon);
                    let icon = images.media(&url, false).map(|uri| egui::Image::from_uri(uri).show_loading_spinner(false));
                    if let Some(icon) = icon.as_ref().filter(|icon| matches!(
                        icon.load_for_size(ui.ctx(), rect.size()),
                        Ok(egui::load::TexturePoll::Ready { .. })
                    )) {
                        icon.paint_at(ui, rect);
                    } else {
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "◆", egui::FontId::proportional(12.0), p.muted);
                    }
                    resp.on_hover_text(if b.description.is_empty() { "Discord profile badge" } else { &b.description });
                }
            });
        }

        // Custom status / activity line.
        if let Some(activity) = presence.and_then(|pr| pr.activity.as_deref()) {
            ui.add_space(2.0);
            ui.label(RichText::new(activity).color(p.text));
        }
        if let Some(presence) = presence {
            show_activities(ui, presence, false);
        }

        if profile.is_none_or(|pr| !pr.loaded) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading profile…").small().color(p.muted));
            });
        }

        if let Some(bio) = profile.and_then(|pr| pr.bio.as_deref()).filter(|t| !t.trim().is_empty()) {
            section(ui, "ABOUT ME");
            crate::message_text::show_fragment(
                ui, bio, images, crate::media::Look { images: true, animate: false }, store,
            );
        }

        if let Some(track) = presence.and_then(|pr| pr.spotify.as_ref()) {
            section(ui, "LISTENING TO SPOTIFY");
            ui.label(RichText::new(&track.title).family(semibold()).color(p.text));
            if let Some(artist) = &track.artist {
                ui.label(RichText::new(format!("by {artist}")).small().color(p.muted));
            }
        }

        if let Some(since) = created_at(user_id) {
            section(ui, "MEMBER SINCE");
            ui.label(RichText::new(since).color(p.text));
        }

        // Mutual servers.
        if let Some(pr) = profile.filter(|pr| !pr.mutual_guilds.is_empty()) {
            section(ui, &format!("{} MUTUAL SERVER{}", pr.mutual_guilds.len(), plural(pr.mutual_guilds.len())));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for g in pr.mutual_guilds.iter().take(10) {
                    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                    match images.guild_icon(&g.id, g.icon.as_deref()) {
                        Some(uri) => egui::Image::from_uri(uri).corner_radius(14).paint_at(ui, rect),
                        None => {
                            ui.painter().rect_filled(rect, 14, p.input);
                            let initials: String = g.name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
                            ui.painter().text(rect.center(), Align2::CENTER_CENTER, initials.to_uppercase(), FontId::proportional(11.0), p.strong);
                        }
                    }
                    resp.on_hover_text(&g.name);
                }
            });
        }

        // Mutual friends.
        let mf_count = profile.map(|pr| pr.mutual_friends_count.max(pr.mutual_friends.len() as u32)).unwrap_or(0);
        if mf_count > 0 {
            section(ui, &format!("{mf_count} MUTUAL FRIEND{}", plural(mf_count as usize)));
            if let Some(pr) = profile {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for f in pr.mutual_friends.iter().take(10) {
                        let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                        match images.avatar(&f.id, f.avatar.as_deref()) {
                            Some(uri) => egui::Image::from_uri(uri).corner_radius(14).paint_at(ui, rect),
                            None => {
                                ui.painter().circle_filled(rect.center(), 14.0, theme::name_color(&f.id));
                            }
                        }
                        resp.on_hover_text(&f.name);
                    }
                });
            }
        }

        // Private note (editable), user accounts only.
        if user_id.bytes().all(|b| b.is_ascii_digit()) && !user_id.is_empty() {
            section(ui, "NOTE");
            if let Some(save) = note_editor(ui, user_id, profile) {
                action = Some(save);
            }
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Open in Discord").clicked() {
                crate::media::open(ui, &format!("https://discord.com/users/{user_id}"));
            }
            if ui.button("Copy ID").clicked() {
                ui.ctx().copy_text(user_id.to_owned());
            }
        });
    });

    action
}

/// The note text box. Keeps a per-user draft in egui memory, seeded from the
/// fetched note once it loads; returns SaveNote when the box loses focus.
/// Show the activities reported by Discord, alongside the custom status.
pub(crate) fn show_activities(ui: &mut Ui, presence: &mimicord::model::Presence, include_primary: bool) {
    let spotify = presence.spotify.as_ref();
    let spotify_line = spotify.map(|track| format!("Listening to {}", track.title));
    let activities = presence.activities.iter().enumerate().filter(|(index, text)| {
        let is_primary = !include_primary && *index == 0 && presence.activity.as_ref() == Some(*text);
        !is_primary && spotify_line.as_ref() != Some(*text)
    });
    if let Some(track) = spotify {
        section(ui, "SPOTIFY");
        ui.label(RichText::new(&track.title).family(semibold()));
        if let Some(artist) = &track.artist {
            ui.label(artist);
        }
        if let Some(album) = &track.album {
            ui.label(RichText::new(album).small().color(theme::p().muted));
        }
    }
    let mut activities = activities.peekable();
    if activities.peek().is_some() {
        section(ui, "ACTIVITY");
        for (_, activity) in activities {
            ui.label(activity);
        }
    }
}

fn note_editor(ui: &mut Ui, user_id: &str, profile: Option<&mimicord::store::FullProfile>) -> Option<ProfileAction> {
    let p = theme::p();
    let note_id = ui.make_persistent_id(("note", user_id));
    let seeded_id = note_id.with("seeded");
    let loaded = profile.map(|pr| pr.loaded).unwrap_or(false);
    let seeded = ui.data(|d| d.get_temp::<bool>(seeded_id)).unwrap_or(false);
    let mut draft = ui.data(|d| d.get_temp::<String>(note_id)).unwrap_or_default();
    if loaded && !seeded {
        draft = profile.and_then(|pr| pr.note.clone()).unwrap_or_default();
        ui.data_mut(|d| {
            d.insert_temp(note_id, draft.clone());
            d.insert_temp(seeded_id, true);
        });
    }

    let mut save = None;
    Frame::new().fill(p.input).corner_radius(8).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
        let resp = ui.add(
            TextEdit::multiline(&mut draft)
                .id(note_id.with("edit"))
                .hint_text(RichText::new("Click to add a note (only you can see this)").color(p.faint))
                .desired_rows(1)
                .desired_width(f32::INFINITY)
                .frame(Frame::NONE),
        );
        if resp.changed() {
            ui.data_mut(|d| d.insert_temp(note_id, draft.clone()));
        }
        if resp.lost_focus() {
            let current = profile.and_then(|pr| pr.note.clone()).unwrap_or_default();
            if draft != current {
                save = Some(ProfileAction::SaveNote(user_id.to_string(), draft.clone()));
            }
        }
    });
    save
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "S" }
}

fn section(ui: &mut Ui, title: &str) {
    let p = theme::p();
    ui.add_space(8.0);
    ui.label(RichText::new(title).size(10.5).family(semibold()).color(p.muted));
    ui.add_space(1.0);
}
