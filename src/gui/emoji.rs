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
    Some(format!("https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.3/assets/72x72/{code}.png"))
}

/// A canonical URL shared by chat, reactions, and the picker.
pub fn custom_url(id: &str, animated: bool) -> String {
    let extension = if animated { "gif" } else { "png" };
    format!("https://cdn.discordapp.com/emojis/{id}.{extension}?size=48")
}

pub const SHORTCODES: &[(&str, &str)] = &[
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

/// Returns the byte offset and name of the emoji shortcode at the end of a draft.
pub fn trailing_shortcode(draft: &str) -> Option<(usize, &str)> {
    let name_end = draft.strip_suffix(':').map_or(draft.len(), str::len);
    let name_start = draft[..name_end].rfind(':')?;
    let name = &draft[name_start + 1..name_end];
    let boundary = draft[..name_start].chars().next_back().is_none_or(char::is_whitespace);
    (boundary && !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .then_some((name_start, name))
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
    if !matches!(kind, "" | "a") || name.is_empty() || name.len() > 32
        || !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        || mimicord::model::sf(id) == 0
    {
        return None;
    }
    Some((end + 1, CustomEmojiTag { id, name, animated: kind == "a" }))
}

enum NamePart<'a> {
    Text(&'a str),
    Custom(CustomEmojiTag<'a>),
}

fn name_parts<'a>(text: &'a str, custom: &'a [mimicord::store::CustomEmoji]) -> Vec<NamePart<'a>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut cursor = 0;
    while let Some((index, marker)) = text[cursor..].char_indices().find(|(_, c)| matches!(c, '<' | ':')) {
        let index = cursor + index;
        let rest = &text[index..];
        let matched = if marker == '<' {
            custom_tag(rest)
        } else {
            rest[1..].find(':').filter(|end| (1..=32).contains(end)).and_then(|end| {
                let name = &rest[1..end + 1];
                custom.iter().find(|item| item.available && item.name == name)
                    .map(|item| (end + 2, CustomEmojiTag { id: &item.id, name, animated: item.animated }))
            })
        };
        if let Some((length, emoji)) = matched {
            if start < index { parts.push(NamePart::Text(&text[start..index])); }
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
            NamePart::Custom(CustomEmojiTag { name: "dance", id: "123", animated: true }),
            NamePart::Text("-"),
            NamePart::Custom(CustomEmojiTag { name: "welcome", id: "456", animated: false }),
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
    use eframe::egui::{Image, Rect, pos2, vec2};
    use unicode_segmentation::UnicodeSegmentation;

    let painter = ui.painter().with_clip_rect(bounds);
    let size = (font.size * 1.1).min(bounds.height());
    let cy = bounds.center().y;
    let mut x = bounds.left();
    let paint_text = |text: &str, x: &mut f32| {
        if text.is_empty() { return; }
        let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
        let width = galley.size().x;
        painter.galley(pos2(*x, cy - galley.size().y / 2.0), galley, color);
        *x += width;
    };
    let paint_emoji = |uri: String, x: &mut f32| {
        let region = Rect::from_center_size(pos2(*x + size / 2.0, cy), vec2(size, size));
        Image::from_uri(uri).show_loading_spinner(false).paint_at(ui, region.intersect(bounds));
        *x += size + 1.0;
    };
    let mut load = |url: &str, animated| {
        if !look.images { return None; }
        let uri = images.media(url, animated && look.animate)?;
        matches!(Image::from_uri(&uri).load_for_size(ui.ctx(), vec2(size, size)),
            Ok(eframe::egui::load::TexturePoll::Ready { .. })).then_some(uri)
    };
    for part in name_parts(name, custom) {
        if x >= bounds.right() { break; }
        match part {
            NamePart::Custom(emoji) => {
                if let Some(uri) = load(&custom_url(emoji.id, emoji.animated), emoji.animated) {
                    paint_emoji(uri, &mut x);
                } else {
                    paint_text(&format!(":{}:", emoji.name), &mut x);
                }
            }
            NamePart::Text(text) => {
                let mut start = 0;
                if look.images {
                    for (offset, grapheme) in text.grapheme_indices(true) {
                        if !grapheme.is_ascii() && !grapheme.contains('\u{fe0e}')
                            && let Some(emoji) = emojis::get(grapheme)
                            && let Some(url) = twemoji_url(emoji.as_str())
                            && let Some(uri) = load(&url, false)
                        {
                            paint_text(&text[start..offset], &mut x);
                            if x < bounds.right() { paint_emoji(uri, &mut x); }
                            start = offset + grapheme.len();
                            if x >= bounds.right() { break; }
                        }
                    }
                }
                if x < bounds.right() { paint_text(&text[start..], &mut x); }
            }
        }
    }
}

/// An emoji-only message can display large custom emoji without disturbing text wrapping.
pub fn custom_emoji_message(mut text: &str) -> Option<Vec<CustomEmojiTag<'_>>> {
    let mut emojis = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return (!emojis.is_empty()).then_some(emojis);
        }
        let (length, emoji) = custom_tag(text)?;
        emojis.push(emoji);
        text = &text[length..];
    }
}

#[cfg(test)]
mod shortcode_tests {
    use super::*;

    #[test]
    fn current_emoji_assets_keep_joiners_and_normalize_selectors() {
        assert!(twemoji_url("🫩").unwrap().ends_with("/1fae9.png"));
        assert!(twemoji_url("1️⃣").unwrap().ends_with("/31-20e3.png"));
        assert!(twemoji_url("👩🏽‍💻").unwrap().ends_with("/1f469-1f3fd-200d-1f4bb.png"));
        assert!(custom_url("123", true).ends_with("/123.gif?size=48"));
        assert!(custom_url("123", false).ends_with("/123.png?size=48"));
    }


    #[test]
    fn recognizes_custom_emoji_only_when_no_message_text_would_be_lost() {
        let tags = custom_emoji_message(" <:hello:123><a:party:456> ").unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!((tags[0].name, tags[0].id, tags[0].animated), ("hello", "123", false));
        assert_eq!((tags[1].name, tags[1].id, tags[1].animated), ("party", "456", true));
        assert!(custom_emoji_message("Hello <:hello:123>").is_none());
        assert!(custom_emoji_message("<:hello:../../>").is_none());
    }

    #[test]
    fn recognizes_a_trailing_shortcode_after_unicode_text() {
        assert_eq!(trailing_shortcode("😄 :so"), Some((5, "so")));
        assert_eq!(trailing_shortcode(":sob:"), Some((0, "sob")));
        assert!(SHORTCODES.contains(&("sob", "😭")));
        assert_eq!(trailing_shortcode("https://example.org"), None);
        assert_eq!(trailing_shortcode("12:34"), None);
        assert_eq!(trailing_shortcode("<:sob:123>"), None);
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
            "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩", "😘", "😗",
            "😚", "😙", "😋", "😛", "😜", "🤪", "😝", "🤑", "🤗", "🤭", "🤫", "🤔", "🤐", "😐", "😑", "😶", "😏", "😒",
            "🙄", "😬", "🤥", "😌", "😔", "😪", "🤤", "😴", "😷", "🤒", "🤕", "🤢", "🤮", "🥵", "🥶", "🥴", "😵",
            "🤯", "🤠", "🥳", "😎", "🤓", "🧐", "😕", "😟", "🙁", "😮", "😯", "😲", "😳", "🥺", "😦", "😧", "😨",
            "😰", "😥", "😢", "😭", "😱", "😖", "😣", "😞", "😓", "😩", "😫", "🥱", "😤", "😡", "😠", "🤬", "😈",
            "👿", "💀", "💩", "🤡", "👻", "👽", "🤖",
        ],
    ),
    (
        "Gestures",
        &[
            "👋", "🤚", "🖐", "✋", "🖖", "👌", "🤌", "🤏", "✌", "🤞", "🤟", "🤘", "🤙", "👈", "👉", "👆", "👇", "☝",
            "👍", "👎", "✊", "👊", "🤛", "🤜", "👏", "🙌", "👐", "🤲", "🙏", "✍", "💪", "🦾", "🖕",
        ],
    ),
    (
        "Hearts",
        &[
            "❤", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "🤎", "💔", "❣", "💕", "💞", "💓", "💗", "💖", "💘", "💝",
            "💟", "♥", "💌", "💋",
        ],
    ),
    (
        "Animals",
        &[
            "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔", "🐧", "🐦",
            "🐤", "🦆", "🦅", "🦉", "🐺", "🐗", "🐴", "🦄", "🐝", "🐛", "🦋", "🐌", "🐞", "🐢", "🐍", "🐙", "🦑",
            "🦀", "🐠", "🐟", "🐬", "🐳", "🐋", "🦈",
        ],
    ),
    (
        "Food",
        &[
            "🍎", "🍐", "🍊", "🍋", "🍌", "🍉", "🍇", "🍓", "🫐", "🍈", "🍒", "🍑", "🥭", "🍍", "🥥", "🥝", "🍅", "🍆",
            "🥑", "🥦", "🌽", "🥕", "🍔", "🍟", "🍕", "🌭", "🥪", "🌮", "🌯", "🍜", "🍣", "🍩", "🍪", "🎂", "🍰",
            "🍫", "🍬", "🍭", "🍿", "☕", "🍺", "🍻", "🥂", "🍷", "🥤",
        ],
    ),
    (
        "Activity",
        &[
            "⚽", "🏀", "🏈", "⚾", "🥎", "🎾", "🏐", "🏉", "🎱", "🏓", "🏸", "🥅", "🏒", "🏑", "🏏", "⛳", "🏹", "🎣",
            "🥊", "🥋", "🎽", "🛹", "🛼", "🎮", "🕹", "🎲", "🎯", "🎳", "🎸", "🎹", "🎺", "🎻", "🥁", "🎬", "🎤",
            "🏆", "🥇", "🥈", "🥉", "🏅",
        ],
    ),
    (
        "Symbols",
        &[
            "✨", "⭐", "🌟", "💫", "⚡", "🔥", "💥", "☀", "🌈", "☁", "❄", "💧", "🎉", "🎊", "🎈", "🎁", "✅", "❌",
            "❗", "❓", "💯", "✔", "➕", "➖", "💤", "💢", "💬", "👀", "🚀", "🎵", "🎶", "🔔", "🔒", "🔑", "💡",
            "📌", "⏰", "💰", "💎", "🏳", "🏴",
        ],
    ),
];
