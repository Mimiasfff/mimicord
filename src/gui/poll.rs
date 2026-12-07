use eframe::egui::{self, Frame, Margin, RichText, Stroke, Ui, vec2};
use mimicord::model::{Poll, sf};

use crate::{emoji, images::Images, media::Look, theme};

pub fn show(
    ui: &mut Ui,
    message: &mimicord::model::Message,
    poll: &Poll,
    images: &mut Images,
    look: Look,
    can_vote: bool,
) {
    let vote_key = ui.make_persistent_id(("poll_choices", &message.id));
    let current: Vec<_> = poll
        .answers
        .iter()
        .filter(|answer| {
            poll.results.as_ref().is_some_and(|results| {
                results
                    .answer_counts
                    .iter()
                    .any(|count| count.id == answer.answer_id && count.me_voted)
            })
        })
        .map(|answer| answer.answer_id)
        .collect();
    let can_vote = can_vote && poll.is_open();
    let mut selection = ui
        .data(|data| data.get_temp::<Vec<u32>>(vote_key))
        .unwrap_or_else(|| current.clone());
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
                            if can_vote {
                                let selected = selection.contains(&answer.answer_id);
                                let symbol = if selected { "●" } else { "○" };
                                if ui
                                    .small_button(symbol)
                                    .on_hover_text(
                                        answer
                                            .poll_media
                                            .text
                                            .as_deref()
                                            .unwrap_or("Select answer"),
                                    )
                                    .clicked()
                                {
                                    if selected {
                                        selection.retain(|id| *id != answer.answer_id);
                                    } else {
                                        if !poll.allow_multiselect {
                                            selection.clear();
                                        }
                                        selection.push(answer.answer_id);
                                    }
                                }
                            }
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
            let closed = !poll.is_open();
            if can_vote {
                let changed = selection.len() != current.len()
                    || selection.iter().any(|id| !current.contains(id));
                if crate::settings::primary_button(
                    ui,
                    changed,
                    if selection.is_empty() {
                        "Clear vote"
                    } else {
                        "Vote"
                    },
                )
                .clicked()
                {
                    let vote = Vote {
                        channel: message.channel_id.clone(),
                        message: message.id.clone(),
                        answers: selection.clone(),
                    };
                    ui.data_mut(|data| {
                        data.remove::<Vec<u32>>(vote_key);
                        data.insert_temp(vote_id(), vote);
                    });
                } else if changed {
                    ui.data_mut(|data| data.insert_temp(vote_key, selection));
                } else {
                    ui.data_mut(|data| data.remove::<Vec<u32>>(vote_key));
                }
            }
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
#[derive(Clone, Default)]
pub struct Vote {
    pub channel: String,
    pub message: String,
    pub answers: Vec<u32>,
}

fn vote_id() -> egui::Id {
    egui::Id::NULL.with("poll_vote")
}

pub fn take_vote(ctx: &egui::Context) -> Option<Vote> {
    ctx.data_mut(|data| data.remove_temp(vote_id()))
}

pub struct Composer {
    pub channel: String,
    pub draft: mimicord::model::PollDraft,
}

impl Composer {
    pub fn new(channel: String) -> Self {
        Self {
            channel,
            draft: mimicord::model::PollDraft {
                question: String::new(),
                answers: vec![String::new(), String::new()],
                hours: 24,
                multiple: false,
            },
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> (bool, bool) {
        let response = egui::Modal::new(egui::Id::NULL.with("poll_composer")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 50.0).clamp(240.0, 440.0));
            ui.heading("Create a poll");
            ui.add(
                egui::TextEdit::singleline(&mut self.draft.question)
                    .hint_text("Question")
                    .char_limit(300)
                    .desired_width(f32::INFINITY),
            );
            let mut remove = None;
            let can_remove = self.draft.answers.len() > 2;
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for (index, answer) in self.draft.answers.iter_mut().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(answer)
                                        .hint_text(format!("Answer {}", index + 1))
                                        .char_limit(55)
                                        .desired_width((ui.available_width() - 42.0).max(100.0)),
                                );
                                if can_remove
                                    && ui
                                        .small_button("×")
                                        .on_hover_text("Remove answer")
                                        .clicked()
                                {
                                    remove = Some(index);
                                }
                            });
                        });
                    }
                });
            if let Some(index) = remove {
                self.draft.answers.remove(index);
            }
            if self.draft.answers.len() < 10 && ui.button("Add answer").clicked() {
                self.draft.answers.push(String::new());
            }
            ui.checkbox(&mut self.draft.multiple, "Allow multiple answers");
            ui.horizontal_wrapped(|ui| {
                ui.label("Duration");
                let durations = [
                    (1, "1 hour"),
                    (4, "4 hours"),
                    (8, "8 hours"),
                    (24, "1 day"),
                    (72, "3 days"),
                    (168, "1 week"),
                ];
                let current = durations
                    .iter()
                    .find(|(hours, _)| *hours == self.draft.hours)
                    .map_or("Choose", |(_, label)| *label);
                egui::ComboBox::from_id_salt("poll_duration")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (hours, label) in durations {
                            ui.selectable_value(&mut self.draft.hours, hours, label);
                        }
                    });
            });
            crate::settings::action_row(ui, |ui| {
                let send = crate::settings::primary_button(
                    ui,
                    self.draft.payload().is_some(),
                    "Post poll",
                )
                .clicked();
                let close = ui.button("Cancel").clicked();
                (send, close)
            })
            .inner
        });
        (
            response.inner.0,
            response.inner.1 || response.should_close(),
        )
    }
}
