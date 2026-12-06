//! Turning raw Discord data into display text (shared by both front-ends).

use chrono::{DateTime, Local, TimeZone};
use std::borrow::Cow;

use crate::model::Message;
use crate::store::Store;

pub fn fmt_time(ts: &str) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(ts) else {
        return String::new();
    };
    format_local(t.with_timezone(&Local))
}

fn format_local(t: DateTime<Local>) -> String {
    if t.date_naive() == Local::now().date_naive() {
        t.format("Today %H:%M").to_string()
    } else {
        t.format("%Y-%m-%d %H:%M").to_string()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MessagePart<'a> {
    Text(Cow<'a, str>),
    Mention(String),
    ChannelMention { id: &'a str, label: String },
    CustomEmoji {
        name: &'a str,
        id: &'a str,
        animated: bool,
    },
}

pub fn content_parts<'a>(content: &'a str, store: &Store) -> Vec<MessagePart<'a>> {
    let mut parts = Vec::new();
    let mut plain_start = 0;
    let mut cursor = 0;
    while let Some(relative) = content[cursor..].find('<') {
        let start = cursor + relative;
        cursor = start + 1;
        let Some(end) = content[cursor..].find('>').map(|end| cursor + end) else {
            break;
        };
        let inner = &content[cursor..end];
        let part = if let Some((name, id, animated)) = custom_emoji(inner) {
            Some(MessagePart::CustomEmoji { name, id, animated })
        } else {
            replace_token(inner, store).map(|value| {
                if let Some(id) = inner.strip_prefix('#') {
                    MessagePart::ChannelMention { id, label: value }
                } else if inner.starts_with('@') {
                    MessagePart::Mention(value)
                } else {
                    MessagePart::Text(Cow::Owned(value))
                }
            })
        };
        if let Some(part) = part {
            if plain_start < start {
                parts.push(MessagePart::Text(clean_text(&content[plain_start..start])));
            }
            parts.push(part);
            cursor = end + 1;
            plain_start = cursor;
        }
    }
    if plain_start < content.len() {
        parts.push(MessagePart::Text(clean_text(&content[plain_start..])));
    }
    parts
}

pub fn message_parts<'a>(m: &'a Message, store: &Store) -> Vec<MessagePart<'a>> {
    let mut parts = content_parts(&m.content, store);
    if m.edited_timestamp.is_some() {
        parts.push(MessagePart::Text(Cow::Borrowed(" (edited)")));
    }
    parts
}

fn clean_text(text: &str) -> Cow<'_, str> {
    if text.chars().any(|c| c != '\n' && c.is_control()) {
        Cow::Owned(
            text.replace('\t', "    ")
                .chars()
                .filter(|c| *c == '\n' || !c.is_control())
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

/// Plain-text rendering shared by the terminal and the desktop copy action.
pub fn boost_announcement(m: &Message) -> Option<String> {
    if !matches!(m.kind, 8..=11) {
        return None;
    }
    let count = m.content.trim().parse::<u32>().unwrap_or_default();
    let name = m.author.display();
    let mut text = if count > 1 {
        format!("{name} boosted the server {count} times!")
    } else {
        format!("{name} boosted the server!")
    };
    if m.kind > 8 {
        text.push_str(&format!(" The server reached Boost Level {}.", m.kind - 8));
    }
    Some(text)
}

pub fn render_content(m: &Message, store: &Store) -> String {
    if let Some(boost) = boost_announcement(m) {
        return boost;
    }
    let mut output = String::with_capacity(m.content.len());
    for part in message_parts(m, store) {
        match part {
            MessagePart::Text(text) => output.push_str(&text),
            MessagePart::Mention(text) | MessagePart::ChannelMention { label: text, .. } => {
                output.push_str(&clean_text(&text));
            }
            MessagePart::CustomEmoji { name, .. } => {
                output.push(':');
                output.push_str(name);
                output.push(':');
            }
        }
    }
    output
}

fn custom_emoji(inner: &str) -> Option<(&str, &str, bool)> {
    let (kind, rest) = inner.split_once(':')?;
    let (name, id) = rest.split_once(':')?;
    (matches!(kind, "" | "a")
        && is_id(id)
        && !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    .then_some((name, id, kind == "a"))
}

fn is_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn replace_token(inner: &str, store: &Store) -> Option<String> {
    if let Some(id) = inner.strip_prefix("@&") {
        return is_id(id).then(|| "@role".to_string());
    }
    if let Some(id) = inner.strip_prefix("@!").or_else(|| inner.strip_prefix('@')) {
        if !is_id(id) {
            return None;
        }
        return Some(format!(
            "@{}",
            store
                .users
                .get(id)
                .map(String::as_str)
                .unwrap_or("unknown-user")
        ));
    }
    if let Some(id) = inner.strip_prefix('#') {
        if !is_id(id) {
            return None;
        }
        return Some(format!(
            "#{}",
            store
                .channel_names
                .get(id)
                .map(String::as_str)
                .unwrap_or("unknown-channel")
        ));
    }
    if let Some(rest) = inner.strip_prefix("t:") {
        let secs: i64 = rest.split(':').next()?.parse().ok()?;
        return Local.timestamp_opt(secs, 0).single().map(format_local);
    }
    custom_emoji(inner).map(|(name, _, _)| format!(":{name}:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_mention_and_custom_emoji_boundaries_in_mixed_text() {
        let mut store = Store::default();
        store.users.insert("123".into(), "alice".into());
        let message: Message = serde_json::from_value(serde_json::json!({
            "id": "200", "channel_id": "300", "author": {"id": "400"},
            "content": "hi <@123> 🧑‍💻 <a:wave:789>"
        }))
        .unwrap();
        assert_eq!(
            message_parts(&message, &store),
            [
                MessagePart::Text(Cow::Borrowed("hi ")),
                MessagePart::Mention("@alice".into()),
                MessagePart::Text(Cow::Borrowed(" 🧑‍💻 ")),
                MessagePart::CustomEmoji {
                    name: "wave",
                    id: "789",
                    animated: true
                },
            ]
        );
        assert_eq!(render_content(&message, &store), "hi @alice 🧑‍💻 :wave:");
    }

    #[test]
    fn renders_mentions_and_emoji() {
        let mut store = Store::default();
        store.users.insert("123".into(), "alice".into());
        store.channel_names.insert("456".into(), "general".into());
        assert_eq!(replace_token("@123", &store).as_deref(), Some("@alice"));
        assert_eq!(replace_token("@!123", &store).as_deref(), Some("@alice"));
        assert_eq!(replace_token("#456", &store).as_deref(), Some("#general"));
        assert_eq!(replace_token(":pog:789", &store).as_deref(), Some(":pog:"));
        assert_eq!(
            replace_token("a:dance:789", &store).as_deref(),
            Some(":dance:")
        );
        assert_eq!(replace_token("not a tag", &store), None);
    }
}
