//! A small curated set of common emoji, rendered in color via the public
//! Twemoji image set (loaded through the normal image cache). Picking one
//! reacts to a message with the real unicode character.

/// Twemoji PNG URL for a unicode emoji string. Returns None if empty.
/// Served from jsDelivr's public CDN (no account data is sent).
pub fn twemoji_url(emoji: &str) -> Option<String> {
    let code = codepoints(emoji);
    if code.is_empty() {
        return None;
    }
    Some(format!(
        "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.3/assets/72x72/{code}.png"
    ))
}

/// A canonical URL shared by chat, reactions, and the picker.
pub fn custom_url(id: &str, animated: bool) -> String {
    let extension = if animated { "gif" } else { "png" };
    format!("https://cdn.discordapp.com/emojis/{id}.{extension}?size=48")
}

const SHORTCODES: &[(&str, &str)] = &[
    ("100", "💯"),
    ("angry", "😠"),
    ("blush", "😊"),
    ("broken_heart", "💔"),
    ("clap", "👏"),
    ("cry", "😢"),
    ("eyes", "👀"),
    ("fire", "🔥"),
    ("heart", "❤️"),
    ("heart_eyes", "😍"),
    ("joy", "😂"),
    ("laughing", "😆"),
    ("ok_hand", "👌"),
    ("party_popper", "🎉"),
    ("partying_face", "🥳"),
    ("pleading_face", "🥺"),
    ("pray", "🙏"),
    ("rofl", "🤣"),
    ("saluting_face", "🫡"),
    ("skull", "💀"),
    ("smile", "😄"),
    ("sob", "😭"),
    ("sparkles", "✨"),
    ("sweat_smile", "😅"),
    ("thinking", "🤔"),
    ("thumbsdown", "👎"),
    ("thumbsup", "👍"),
    ("tada", "🎉"),
    ("wave", "👋"),
    ("wink", "😉"),
];

/// Search the Unicode names and shortcode aliases already bundled with the app.
pub fn unicode_matches(
    query: &str,
    prefix_only: bool,
    limit: usize,
) -> Vec<(&'static str, &'static str)> {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::OnceLock;
    static INDEX: OnceLock<BTreeMap<String, &'static str>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut index = BTreeMap::new();
        for emoji in emojis::iter() {
            let name = emoji.name().to_lowercase().replace([' ', '-'], "_");
            index.entry(name).or_insert(emoji.as_str());
            for alias in emoji.shortcodes() {
                index.insert(alias.to_owned(), emoji.as_str());
            }
        }
        for &(alias, emoji) in SHORTCODES {
            index.insert(alias.to_owned(), emoji);
        }
        index
    });
    let mut seen = HashSet::new();
    index
        .get_key_value(query)
        .into_iter()
        .chain(
            index
                .range(query.to_owned()..)
                .take_while(|(name, _)| name.starts_with(query)),
        )
        .chain(
            (!prefix_only)
                .then(|| index.iter())
                .into_iter()
                .flatten()
                .filter(|(name, _)| name.contains(query)),
        )
        .filter_map(|(name, &value)| seen.insert(value).then_some((name.as_str(), value)))
        .take(limit)
        .collect()
}

#[derive(Clone, Copy)]
pub enum Glyph<'a> {
    Unicode(&'static str),
    Custom {
        id: &'a str,
        name: &'a str,
        animated: bool,
    },
}

impl Glyph<'_> {
    pub fn title(self) -> String {
        match self {
            Self::Unicode(value) => emojis::get(value)
                .map_or(value, emojis::Emoji::name)
                .to_owned(),
            Self::Custom { name, .. } => format!(":{name}:"),
        }
    }

    pub fn paint(
        self,
        ui: &eframe::egui::Ui,
        images: &mut crate::images::Images,
        rect: eframe::egui::Rect,
        look: crate::media::Look,
    ) {
        use eframe::egui::{Align2, FontId, Image, load::TexturePoll};
        if !ui.is_rect_visible(rect) {
            return;
        }
        let (url, animated, fallback) = match self {
            Self::Unicode(value) => (
                look.images.then(|| twemoji_url(value)).flatten(),
                false,
                value,
            ),
            Self::Custom { id, animated, .. } => {
                (look.images.then(|| custom_url(id, animated)), animated, "◇")
            }
        };
        if let Some(url) = url
            && let Some(uri) = images.media(&url, animated && look.animate)
            && let Ok(TexturePoll::Ready { texture }) =
                Image::from_uri(uri).load_for_size(ui.ctx(), rect.size())
        {
            Image::from_texture(texture).paint_at(ui, rect);
            return;
        }
        ui.painter().with_clip_rect(rect).text(
            rect.center(),
            Align2::CENTER_CENTER,
            fallback,
            FontId::proportional(rect.height() * 0.85),
            crate::theme::p().muted,
        );
    }
}

pub fn unicode_glyph(value: &str) -> Option<Glyph<'static>> {
    if value.is_ascii() || value.contains('\u{fe0e}') {
        return None;
    }
    emojis::get(value).map(|emoji| Glyph::Unicode(emoji.as_str()))
}

/// Returns the byte offset and name of the emoji shortcode at the end of a draft.
pub fn shortcode_at(draft: &str, cursor: usize) -> Option<(std::ops::Range<usize>, &str)> {
    let prefix = draft.get(..cursor)?;
    let name_end = prefix.strip_suffix(':').map_or(cursor, str::len);
    let name_start = draft[..name_end].rfind(':')?;
    let name = &draft[name_start + 1..name_end];
    let boundary = draft[..name_start]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '—'));
    let is_name = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    if !boundary || name.is_empty() || !name.bytes().all(is_name) {
        return None;
    }
    let mut end = cursor;
    if name_end == cursor {
        end += draft[cursor..]
            .bytes()
            .take_while(|byte| is_name(*byte))
            .count();
        if draft.as_bytes().get(end) == Some(&b':') {
            end += 1;
        }
    }
    Some((name_start..end, name))
}

pub struct CustomEmojiTag<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub animated: bool,
}

/// A single explicit Discord custom emoji at the beginning of a label or message.
fn custom_tag(text: &str) -> Option<(usize, CustomEmojiTag<'_>)> {
    let end = text.find('>')?;
    let tag = text[..end].strip_prefix('<')?;
    let (kind, qualified) = tag.split_once(':')?;
    let (name, id) = qualified.split_once(':')?;
    if !matches!(kind, "" | "a")
        || name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        || mimicord::model::sf(id) == 0
    {
        return None;
    }
    Some((
        end + 1,
        CustomEmojiTag {
            id,
            name,
            animated: kind == "a",
        },
    ))
}

enum NamePart<'a> {
    Text(&'a str),
    Custom(CustomEmojiTag<'a>),
}

fn name_parts<'a>(text: &'a str, custom: &'a [mimicord::store::CustomEmoji]) -> Vec<NamePart<'a>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut cursor = 0;
    while let Some((index, marker)) = text[cursor..]
        .char_indices()
        .find(|(_, c)| matches!(c, '<' | ':'))
    {
        let index = cursor + index;
        let rest = &text[index..];
        let matched = if marker == '<' {
            custom_tag(rest)
        } else {
            rest[1..]
                .find(':')
                .filter(|end| (1..=32).contains(end))
                .and_then(|end| {
                    let name = &rest[1..end + 1];
                    custom
                        .iter()
                        .find(|item| item.available && item.name == name)
                        .map(|item| {
                            (
                                end + 2,
                                CustomEmojiTag {
                                    id: &item.id,
                                    name,
                                    animated: item.animated,
                                },
                            )
                        })
                })
        };
        if let Some((length, emoji)) = matched {
            if start < index {
                parts.push(NamePart::Text(&text[start..index]));
            }
            parts.push(NamePart::Custom(emoji));
            cursor = index + length;
            start = cursor;
        } else {
            cursor = index + 1;
        }
    }
    if start < text.len() {
        parts.push(NamePart::Text(&text[start..]));
    }
    parts
}

#[cfg(test)]
#[test]
fn channel_names_parse_qualified_emoji_and_preserve_unknown_shortcodes() {
    let parts = name_parts("channel-<a:dance:123>-<:welcome:456>-:unknown:", &[]);
    assert!(matches!(
        parts.as_slice(),
        [
            NamePart::Text("channel-"),
            NamePart::Custom(CustomEmojiTag {
                name: "dance",
                id: "123",
                animated: true
            }),
            NamePart::Text("-"),
            NamePart::Custom(CustomEmojiTag {
                name: "welcome",
                id: "456",
                animated: false
            }),
            NamePart::Text("-:unknown:"),
        ]
    ));
}

/// Draws a single channel name in an existing row, preserving its hit target.
pub fn paint_channel_name(
    ui: &eframe::egui::Ui,
    images: &mut crate::images::Images,
    bounds: eframe::egui::Rect,
    name: &str,
    font: eframe::egui::FontId,
    color: eframe::egui::Color32,
    custom: &[mimicord::store::CustomEmoji],
    look: crate::media::Look,
) {
    use eframe::egui::{Rect, pos2, vec2};
    use unicode_segmentation::UnicodeSegmentation;

    let painter = ui.painter().with_clip_rect(bounds);
    let size = (font.size * 1.1).min(bounds.height());
    let cy = bounds.center().y;
    let mut x = bounds.left();
    let paint_text = |text: &str, x: &mut f32| {
        if text.is_empty() {
            return;
        }
        let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
        let width = galley.size().x;
        painter.galley(pos2(*x, cy - galley.size().y / 2.0), galley, color);
        *x += width;
    };
    let mut paint_emoji = |glyph: Glyph<'_>, x: &mut f32| {
        let region = Rect::from_center_size(pos2(*x + size / 2.0, cy), vec2(size, size));
        if region.right() <= bounds.right() {
            glyph.paint(ui, images, region, look);
        }
        *x += size + 1.0;
    };
    for part in name_parts(name, custom) {
        if x >= bounds.right() {
            break;
        }
        match part {
            NamePart::Custom(emoji) => {
                if look.images {
                    paint_emoji(
                        Glyph::Custom {
                            id: emoji.id,
                            animated: emoji.animated,
                            name: emoji.name,
                        },
                        &mut x,
                    );
                } else {
                    paint_text(&format!(":{}:", emoji.name), &mut x);
                }
            }
            NamePart::Text(text) => {
                let mut start = 0;
                if look.images {
                    for (offset, grapheme) in text.grapheme_indices(true) {
                        if let Some(glyph) = unicode_glyph(grapheme) {
                            paint_text(&text[start..offset], &mut x);
                            if x < bounds.right() {
                                paint_emoji(glyph, &mut x);
                            }
                            start = offset + grapheme.len();
                            if x >= bounds.right() {
                                break;
                            }
                        }
                    }
                }
                if x < bounds.right() {
                    paint_text(&text[start..], &mut x);
                }
            }
        }
    }
}

/// Emoji-only messages use larger tiles for Unicode and custom emoji alike.
pub fn emoji_message(mut text: &str) -> Option<Vec<Glyph<'_>>> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut glyphs = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return (!glyphs.is_empty()).then_some(glyphs);
        }
        if glyphs.len() == 30 {
            return None;
        }
        if let Some((length, emoji)) = custom_tag(text) {
            glyphs.push(Glyph::Custom {
                id: emoji.id,
                name: emoji.name,
                animated: emoji.animated,
            });
            text = &text[length..];
        } else {
            let grapheme = text.graphemes(true).next()?;
            glyphs.push(unicode_glyph(grapheme)?);
            text = &text[grapheme.len()..];
        }
    }
}

#[cfg(test)]
mod shortcode_tests {
    use super::*;

    #[test]
    fn current_emoji_assets_keep_joiners_and_normalize_selectors() {
        assert!(twemoji_url("🫩").unwrap().ends_with("/1fae9.png"));
        assert!(twemoji_url("1️⃣").unwrap().ends_with("/31-20e3.png"));
        assert!(
            twemoji_url("👩🏽‍💻")
                .unwrap()
                .ends_with("/1f469-1f3fd-200d-1f4bb.png")
        );
        assert!(custom_url("123", true).ends_with("/123.gif?size=48"));
        assert!(custom_url("123", false).ends_with("/123.png?size=48"));
    }

    #[test]
    fn recognizes_custom_emoji_only_when_no_message_text_would_be_lost() {
        let tags = emoji_message(" <:hello:123>👩🏽‍💻<a:party:456> ").unwrap();
        assert!(matches!(
            tags.as_slice(),
            [
                Glyph::Custom {
                    name: "hello",
                    id: "123",
                    animated: false
                },
                Glyph::Unicode("👩🏽‍💻"),
                Glyph::Custom {
                    name: "party",
                    id: "456",
                    animated: true
                },
            ]
        ));
        assert!(emoji_message("Hello <:hello:123>").is_none());
        assert!(emoji_message("<:hello:../../>").is_none());
        assert_eq!(unicode_matches("hedgehog", false, 2)[0].1, "🦔");
    }

    #[test]
    fn recognizes_a_trailing_shortcode_after_unicode_text() {
        assert_eq!(shortcode_at("😄 :so", 8), Some((5..8, "so")));
        assert_eq!(shortcode_at(":sob:", 5), Some((0..5, "sob")));
        assert_eq!(shortcode_at("(:hedgehog:) later", 5), Some((1..11, "hed")));
        assert!(SHORTCODES.contains(&("sob", "😭")));
        assert_eq!(shortcode_at("https://example.org", 8), None);
        assert_eq!(shortcode_at("12:34", 5), None);
        assert_eq!(shortcode_at("<:sob:123>", 6), None);
    }
}

/// Lower-case hyphen-joined code points, dropping the variation selector
/// (U+FE0F), matching Twemoji's filenames.
fn codepoints(emoji: &str) -> String {
    emoji
        .chars()
        .filter(|c| *c != '\u{fe0f}' || emoji.contains('\u{200d}'))
        .map(|c| format!("{:x}", c as u32))
        .collect::<Vec<_>>()
        .join("-")
}

/// (category name, emojis). Deliberately compact — the most-used ones.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Smileys",
        &[
            "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰",
            "😍", "🤩", "😘", "😗", "😚", "😙", "😋", "😛", "😜", "🤪", "😝", "🤑", "🤗", "🤭",
            "🤫", "🤔", "🤐", "😐", "😑", "😶", "😏", "😒", "🙄", "😬", "🤥", "😌", "😔", "😪",
            "🤤", "😴", "😷", "🤒", "🤕", "🤢", "🤮", "🥵", "🥶", "🥴", "😵", "🤯", "🤠", "🥳",
            "😎", "🤓", "🧐", "😕", "😟", "🙁", "😮", "😯", "😲", "😳", "🥺", "😦", "😧", "😨",
            "😰", "😥", "😢", "😭", "😱", "😖", "😣", "😞", "😓", "😩", "😫", "🥱", "😤", "😡",
            "😠", "🤬", "😈", "👿", "💀", "💩", "🤡", "👻", "👽", "🤖",
        ],
    ),
    (
        "Gestures",
        &[
            "👋", "🤚", "🖐", "✋", "🖖", "👌", "🤌", "🤏", "✌", "🤞", "🤟", "🤘", "🤙", "👈", "👉",
            "👆", "👇", "☝", "👍", "👎", "✊", "👊", "🤛", "🤜", "👏", "🙌", "👐", "🤲", "🙏", "✍",
            "💪", "🦾", "🖕",
        ],
    ),
    (
        "Hearts",
        &[
            "❤", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "🤎", "💔", "❣", "💕", "💞", "💓", "💗",
            "💖", "💘", "💝", "💟", "♥", "💌", "💋",
        ],
    ),
    (
        "Animals",
        &[
            "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸",
            "🐵", "🐔", "🐧", "🐦", "🐤", "🦆", "🦅", "🦉", "🐺", "🐗", "🐴", "🦄", "🐝", "🐛",
            "🦋", "🐌", "🐞", "🐢", "🐍", "🐙", "🦑", "🦀", "🐠", "🐟", "🐬", "🐳", "🐋", "🦈",
        ],
    ),
    (
        "Food",
        &[
            "🍎", "🍐", "🍊", "🍋", "🍌", "🍉", "🍇", "🍓", "🫐", "🍈", "🍒", "🍑", "🥭", "🍍",
            "🥥", "🥝", "🍅", "🍆", "🥑", "🥦", "🌽", "🥕", "🍔", "🍟", "🍕", "🌭", "🥪", "🌮",
            "🌯", "🍜", "🍣", "🍩", "🍪", "🎂", "🍰", "🍫", "🍬", "🍭", "🍿", "☕", "🍺", "🍻",
            "🥂", "🍷", "🥤",
        ],
    ),
    (
        "Activity",
        &[
            "⚽", "🏀", "🏈", "⚾", "🥎", "🎾", "🏐", "🏉", "🎱", "🏓", "🏸", "🥅", "🏒", "🏑",
            "🏏", "⛳", "🏹", "🎣", "🥊", "🥋", "🎽", "🛹", "🛼", "🎮", "🕹", "🎲", "🎯", "🎳",
            "🎸", "🎹", "🎺", "🎻", "🥁", "🎬", "🎤", "🏆", "🥇", "🥈", "🥉", "🏅",
        ],
    ),
    (
        "Symbols",
        &[
            "✨", "⭐", "🌟", "💫", "⚡", "🔥", "💥", "☀", "🌈", "☁", "❄", "💧", "🎉", "🎊", "🎈",
            "🎁", "✅", "❌", "❗", "❓", "💯", "✔", "➕", "➖", "💤", "💢", "💬", "👀", "🚀",
            "🎵", "🎶", "🔔", "🔒", "🔑", "💡", "📌", "⏰", "💰", "💎", "🏳", "🏴",
        ],
    ),
];
