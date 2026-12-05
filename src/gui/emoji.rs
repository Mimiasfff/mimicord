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
    Some(format!("https://cdn.jsdelivr.net/gh/twitter/twemoji@14.0.2/assets/72x72/{code}.png"))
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

/// An emoji-only message can display large custom emoji without disturbing text wrapping.
pub fn custom_emoji_message(mut text: &str) -> Option<Vec<CustomEmojiTag<'_>>> {
    let mut emojis = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return (!emojis.is_empty()).then_some(emojis);
        }
        let end = text.find('>')?;
        let tag = text[..end].strip_prefix('<')?;
        let (kind, qualified) = tag.split_once(':')?;
        let (name, id) = qualified.split_once(':')?;
        if !matches!(kind, "" | "a")
            || name.is_empty()
            || !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
            || id.is_empty()
            || id.len() > 20
            || !id.bytes().all(|ch| ch.is_ascii_digit())
        {
            return None;
        }
        emojis.push(CustomEmojiTag { id, name, animated: kind == "a" });
        text = &text[end + 1..];
    }
}

#[cfg(test)]
mod shortcode_tests {
    use super::*;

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
