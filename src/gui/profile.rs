use eframe::egui::{self, Align2, CursorIcon, FontId, Popup, Response, RichText, Sense, vec2};
use mimicord::store::Store;

use crate::{
    images::Images,
    media::paint_status,
    theme::{self, semibold},
};

/// Shows the user details already available in the current chat.
pub fn show(
    response: &Response,
    images: &mut Images,
    user_id: &str,
    display_name: &str,
    username: Option<&str>,
    avatar: Option<&str>,
    store: &Store,
) {
    let presence = store.presences.get(user_id);
    let profile = store.profiles.get(user_id);
    let username = username.or_else(|| profile.map(|profile| profile.username.as_str()));
    response.clone().on_hover_cursor(CursorIcon::PointingHand);
    Popup::from_toggle_button_response(response)
        .width(230.0)
        .gap(6.0)
        .show(|ui| {
            let palette = theme::p();
            let side = 48.0;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                if let Some(uri) = images.avatar(user_id, avatar) {
                    egui::Image::from_uri(uri)
                        .corner_radius(24)
                        .paint_at(ui, rect);
                } else {
                    ui.painter()
                        .circle_filled(rect.center(), side / 2.0, palette.input);
                    if let Some(initial) = display_name.chars().next() {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            initial.to_uppercase().to_string(),
                            FontId::new(22.0, semibold()),
                            palette.strong,
                        );
                    }
                }
                if let Some(presence) = presence {
                    paint_status(
                        ui.painter(),
                        rect.right_bottom() - vec2(5.0, 5.0),
                        5.0,
                        &presence.status,
                        palette.bg,
                    );
                }
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(display_name)
                            .family(semibold())
                            .color(palette.strong),
                    );
                    if let Some(username) =
                        username.filter(|name| !name.is_empty() && *name != display_name)
                    {
                        ui.label(
                            RichText::new(format!("@{username}"))
                                .small()
                                .color(palette.muted),
                        );
                    }
                });
            });
            if let Some(profile) = profile {
                if let Some(pronouns) = profile
                    .pronouns
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                {
                    ui.label(RichText::new(pronouns).small().color(palette.muted));
                }
                if let Some(bio) = profile
                    .bio
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                {
                    ui.separator();
                    ui.label(RichText::new("About").family(semibold()));
                    ui.label(bio);
                }
            }
            if let Some(presence) = presence {
                let spotify_summary = presence
                    .spotify
                    .as_ref()
                    .map(|track| format!("Listening to {}", track.title));
                if presence.activities.is_empty()
                    && let Some(activity) = &presence.activity
                {
                    ui.label(RichText::new(activity).color(palette.muted));
                }
                for activity in &presence.activities {
                    if Some(activity.as_str()) != spotify_summary.as_deref() {
                        ui.label(RichText::new(activity).color(palette.muted));
                    }
                }
                if let Some(track) = &presence.spotify {
                    ui.separator();
                    ui.label(RichText::new("Listening on Spotify").family(semibold()));
                    ui.label(&track.title);
                    if let Some(artist) = &track.artist {
                        ui.label(artist);
                    }
                    if let Some(album) = &track.album {
                        ui.label(RichText::new(album).small().color(palette.muted));
                    }
                }
            }
            ui.separator();
            if !user_id.is_empty()
                && user_id.bytes().all(|byte| byte.is_ascii_digit())
                && ui.button("Open profile in Discord").clicked()
            {
                crate::media::open(ui, &format!("https://discord.com/users/{user_id}"));
            }
            if ui.button("Copy user ID").clicked() {
                ui.ctx().copy_text(user_id.to_owned());
            }
        });
}
