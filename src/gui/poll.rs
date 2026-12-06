use eframe::egui::{self, Frame, Margin, RichText, Stroke, Ui, vec2};
use mimicord::model::{Poll, sf};

use crate::{emoji, images::Images, media::Look, theme};

pub fn show(ui: &mut Ui, poll: &Poll, images: &mut Images, look: Look) {
    let p = theme::p();
    ui.add_space(5.0);
    Frame::new()
        .fill(p.sidebar)
        .stroke(Stroke::new(1.0, p.border()))
        .corner_radius(10)
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_max_width(370.0);
            ui.label(
                RichText::new(poll.question.text.as_deref().unwrap_or("Poll"))
                    .strong()
                    .color(p.strong),
            );
            if poll.answers.is_empty() {
                return;
            }
            ui.add_space(3.0);
            for answer in &poll.answers {
                let result = poll.results.as_ref().and_then(|results| {
                    results
                        .answer_counts
                        .iter()
                        .find(|item| item.id == answer.answer_id)
                });
                let voted = result.is_some_and(|count| count.me_voted);
                let background = if voted {
                    theme::mix(p.input, p.accent, 0.2)
                } else {
                    p.input
                };
                Frame::new()
                    .fill(background)
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if let Some(icon) = &answer.poll_media.emoji {
                                let uri = match icon.id.as_deref().filter(|id| sf(id) != 0) {
                                    Some(id) if look.images => images.media(
                                        &emoji::custom_url(id, icon.animated),
                                        icon.animated && look.animate,
                                    ),
                                    _ => None,
                                };
                                if let Some(uri) = uri {
                                    ui.add(
                                        egui::Image::from_uri(uri)
                                            .fit_to_exact_size(vec2(18.0, 18.0))
                                            .show_loading_spinner(false),
                                    );
                                } else if let Some(name) = &icon.name {
                                    ui.label(name);
                                }
                            }
                            if let Some(text) = &answer.poll_media.text {
                                ui.label(text);
                            }
                            if poll.results.is_some() {
                                let count = result.map_or(0, |result| result.count);
                                let noun = if count == 1 { "vote" } else { "votes" };
                                ui.label(
                                    RichText::new(format!("{count} {noun}"))
                                        .small()
                                        .color(p.muted),
                                );
                            }
                            if voted {
                                ui.label(RichText::new("Your vote").small().color(p.accent_text()));
                            }
                        });
                    });
            }
            ui.add_space(3.0);
            let expiry = poll
                .expiry
                .as_deref()
                .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok());
            let closed = poll
                .results
                .as_ref()
                .is_some_and(|results| results.is_finalized)
                || expiry.is_some_and(|expiry| expiry <= chrono::Utc::now());
            let footer = if closed {
                "Poll closed".to_owned()
            } else if let Some(expiry) = expiry {
                format!(
                    "Ends {}",
                    expiry.with_timezone(&chrono::Local).format("%b %d, %H:%M")
                )
            } else {
                "Poll open".to_owned()
            };
            ui.label(RichText::new(footer).small().color(p.muted));
            if poll.allow_multiselect && !closed {
                ui.label(
                    RichText::new("Multiple answers allowed")
                        .small()
                        .color(p.muted),
                );
            }
        });
}
