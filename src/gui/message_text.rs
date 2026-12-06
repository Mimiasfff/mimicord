use std::sync::Arc;

use eframe::egui::{
    self, Color32, Label, Rect, TextStyle, Ui,
    text::{LayoutJob, TextFormat},
    vec2,
};
use mimicord::{
    format::{MessagePart, content_parts},
    model::Message,
    store::Store,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    emoji,
    images::Images,
    markdown,
    media::{self, Look},
    theme,
};

#[derive(Default)]
struct ParseMarkdown;

impl egui::cache::ComputerMut<&str, Arc<[markdown::Span]>> for ParseMarkdown {
    fn compute(&mut self, content: &str) -> Arc<[markdown::Span]> {
        markdown::spans(content).into()
    }
}

type MarkdownCache = egui::cache::FrameCache<Arc<[markdown::Span]>, ParseMarkdown>;

pub fn show(
    ui: &mut Ui,
    message: &Message,
    text: &str,
    images: &mut Images,
    look: Look,
    store: &Store,
) {
    if text.is_empty() {
        return;
    }
    let options = TextOptions {
        id: egui::Id::unique(&message.id),
        broadcast: message.mention_everyone,
        edited: message.edited_timestamp.is_some(),
    };
    render(ui, &message.content, images, look, store, options);
}

pub(crate) fn show_fragment(ui: &mut Ui, text: &str, images: &mut Images, look: Look, store: &Store) {
    let options = TextOptions { id: ui.next_auto_id(), broadcast: false, edited: false };
    render(ui, text, images, look, store, options);
}

struct TextOptions {
    id: egui::Id,
    broadcast: bool,
    edited: bool,
}

fn render(ui: &mut Ui, text: &str, images: &mut Images, look: Look, store: &Store, options: TextOptions) {
    let palette = theme::p();
    let font_id = TextStyle::Body.resolve(ui.style());
    let normal = TextFormat {
        font_id: font_id.clone(),
        color: palette.text,
        ..Default::default()
    };
    let marker = ['■', '◆', '●']
        .into_iter()
        .find(|marker| !text.contains(*marker));
    let mut inline = Vec::new();
    let mut actions = Vec::new();
    let mut job = LayoutJob::default();

    let spans = ui.ctx().memory_mut(|memory| {
        memory.caches.cache::<MarkdownCache>().get(text).clone()
    });
    for (index, span) in spans.iter().enumerate() {
        let style = &span.style;
        let spoiler = egui::Id::unique(("spoiler", options.id, index, &span.text));
        let hidden =
            style.spoiler && !ui.data(|data| data.get_temp::<bool>(spoiler).unwrap_or(false));
        let start = (hidden || style.link.is_some()).then(|| job.text.chars().count());
        let mut format = normal.clone();
        if style.code {
            format.font_id.family = egui::FontFamily::Monospace;
            format.background = palette.input;
        } else if style.bold {
            format.font_id.family = theme::semibold();
        }
        if style.heading > 0 {
            format.font_id.size += [0.0, 9.0, 6.0, 3.0][style.heading as usize];
        }
        if style.subtext {
            format.font_id.size *= 0.84;
            format.color = palette.muted;
        }
        if style.quote {
            format.color = palette.muted;
        }
        format.italics = style.italic;
        if style.link.is_some() && !hidden {
            format.color = palette.link;
        }
        let stroke = egui::Stroke::new(1.0, format.color);
        if style.underline || style.link.is_some() {
            format.underline = stroke;
        }
        if style.strike {
            format.strikethrough = stroke;
        }
        if hidden {
            format.color = palette.selected;
            format.background = palette.selected;
            format.underline = egui::Stroke::NONE;
            format.strikethrough = egui::Stroke::NONE;
        }

        if hidden {
            let mask: String = span
                .text
                .graphemes(true)
                .map(|part| {
                    if part == "\n" {
                        '\n'
                    } else if part.chars().all(char::is_whitespace) {
                        ' '
                    } else {
                        '▉'
                    }
                })
                .collect();
            job.append(&mask, 0.0, format.clone());
        } else if style.code {
            job.append(&span.text, 0.0, format.clone());
        } else {
            let mention = TextFormat {
                color: palette.strong,
                background: palette.accent.linear_multiply(0.32),
                ..format.clone()
            };
            for part in content_parts(&span.text, store) {
                match part {
                    MessagePart::Mention(value) => job.append(&value, 0.0, mention.clone()),
                    MessagePart::ChannelMention { id, label } => {
                        let offset = job.text.chars().count();
                        job.append(&label, 0.0, mention.clone());
                        actions.push((
                            offset..job.text.chars().count(), spoiler, false, None, Some(id.to_owned()),
                        ));
                    }
                    MessagePart::Text(value) => {
                        let mut start = 0;
                        if let Some(marker) = marker.filter(|_| look.images) {
                            for (offset, grapheme) in value.grapheme_indices(true) {
                                if !grapheme.is_ascii() && !grapheme.contains('\u{fe0e}')
                                    && let Some(emoji) = emojis::get(grapheme)
                                    && let Some(url) = emoji::twemoji_url(emoji.as_str())
                                    && let Some(uri) = inline_texture(ui, images, &url, false)
                                {
                                    append_text(
                                        &mut job,
                                        &value[start..offset],
                                        &format,
                                        &mention,
                                        options.broadcast,
                                    );
                                    append_emoji(&mut job, &mut inline, marker, uri, &format);
                                    start = offset + grapheme.len();
                                }
                            }
                        }
                        append_text(
                            &mut job,
                            &value[start..],
                            &format,
                            &mention,
                            options.broadcast,
                        );
                    }
                    MessagePart::CustomEmoji { name, id, animated } => {
                        if let Some(marker) = marker.filter(|_| look.images) {
                            let url = emoji::custom_url(id, animated);
                            if let Some(uri) = inline_texture(ui, images, &url, animated && look.animate) {
                                append_emoji(&mut job, &mut inline, marker, uri, &format);
                                continue;
                            }
                        }
                        job.append(&format!(":{name}:"), 0.0, format.clone());
                    }
                }
            }
        }
        if let Some(start) = start {
            actions.push((
                start..job.text.chars().count(),
                spoiler,
                hidden,
                style.link.clone(),
                None,
            ));
        }
    }
    if options.edited {
        job.append(
            " (edited)",
            0.0,
            TextFormat {
                color: palette.faint,
                ..normal
            },
        );
    }
    if inline.is_empty() && actions.is_empty() {
        ui.add(Label::new(job).wrap().selectable(true));
        return;
    }

    let (origin, galley, response) = Label::new(job)
        .wrap()
        .sense(egui::Sense::click())
        .selectable(false)
        .layout_in_ui(ui);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), "Formatted message")
    });
    ui.painter().galley(origin, galley.clone(), palette.text);

    if let Some(pos) = response.hover_pos() {
        let character = galley.cursor_from_pos(pos - origin).index.0;
        if let Some((_, spoiler, hidden, link, channel)) = actions
            .iter()
            .find(|(range, ..)| range.contains(&character))
        {
            if response.clicked() {
                if *hidden {
                    ui.data_mut(|data| data.insert_temp(*spoiler, true));
                } else if let Some(channel) = channel {
                    media::open_channel_mention(ui, channel);
                } else if let Some(link) = link {
                    media::open_chat_link(ui, link);
                }
            }
            let hint = if *hidden {
                "Reveal spoiler"
            } else if channel.is_some() {
                "Open channel in Mimicord"
            } else {
                link.as_deref().unwrap_or_default()
            };
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(hint);
        }
    }

    let mut inline = inline.into_iter();
    for row in &galley.rows {
        for glyph in &row.glyphs {
            if Some(glyph.chr) == marker
                && let Some(uri) = inline.next()
            {
                let size = glyph.font_height.min(row.size.y).min(glyph.advance_width);
                let center = origin
                    + row.pos.to_vec2()
                    + vec2(glyph.pos.x + glyph.advance_width * 0.5, row.size.y * 0.5);
                let rect = Rect::from_center_size(center, vec2(size, size));
                if ui.is_rect_visible(rect) {
                    egui::Image::from_uri(uri).show_loading_spinner(false).paint_at(ui, rect);
                }
            }
        }
    }
}
/// Keep the textual fallback until a texture can actually be painted.
fn inline_texture(ui: &Ui, images: &mut Images, url: &str, animate: bool) -> Option<String> {
    let uri = images.media(url, animate)?;
    let image = egui::Image::from_uri(uri.as_str());
    match image.load_for_size(ui.ctx(), vec2(20.0, 20.0)) {
        Ok(egui::load::TexturePoll::Ready { .. }) => Some(uri),
        _ => None,
    }
}

fn append_emoji(
    job: &mut LayoutJob,
    inline: &mut Vec<String>,
    marker: char,
    uri: String,
    format: &TextFormat,
) {
    let mut placeholder = format.clone();
    placeholder.color = Color32::TRANSPARENT;
    job.append(marker.encode_utf8(&mut [0; 4]), 0.0, placeholder);
    inline.push(uri);
}

fn append_text(
    job: &mut LayoutJob,
    text: &str,
    normal: &TextFormat,
    mention: &TextFormat,
    broadcast: bool,
) {
    if !broadcast {
        job.append(text, 0.0, normal.clone());
        return;
    }
    let mut end = 0;
    for (start, word) in text.split_word_bound_indices() {
        if word != "@" {
            continue;
        }
        let next = start + word.len();
        let tail = &text[next..];
        if let Some(name) = ["everyone", "here"].into_iter().find(|name| {
            tail.strip_prefix(name).is_some_and(|after| {
                after
                    .chars()
                    .next()
                    .is_none_or(|ch| !ch.is_alphanumeric() && ch != '_')
            })
        }) {
            job.append(&text[end..start], 0.0, normal.clone());
            end = next + name.len();
            job.append(&text[start..end], 0.0, mention.clone());
        }
    }
    job.append(&text[end..], 0.0, normal.clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_real_broadcasts_without_coloring_longer_words() {
        let mut job = LayoutJob::default();
        let normal = TextFormat::default();
        let highlighted = TextFormat {
            background: Color32::BLUE,
            ..Default::default()
        };
        append_text(
            &mut job,
            "hi @everyone, @here and @everyone_else",
            &normal,
            &highlighted,
            true,
        );
        let mentions: Vec<_> = job
            .sections
            .iter()
            .filter(|section| section.format.background == Color32::BLUE)
            .map(|section| &job.text[section.byte_range.start.0..section.byte_range.end.0])
            .collect();
        assert_eq!(mentions, ["@everyone", "@here"]);
        assert_eq!(job.text, "hi @everyone, @here and @everyone_else");
    }
}
