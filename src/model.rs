//! Minimal Discord data types. Only the fields the client actually uses are
//! deserialized, which keeps parsing fast and memory use low.

use serde::Deserialize;

/// Parse a snowflake ID for ordering (snowflakes grow over time).
pub fn sf(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub bot: bool,
    /// Avatar image hash (None = default avatar).
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub bio: Option<String>,
    #[serde(default)]
    pub pronouns: Option<String>,
    #[serde(default)]
    pub primary_guild: Option<ServerIdentity>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerIdentity {
    #[serde(default)]
    pub identity_guild_id: Option<String>,
    #[serde(default)]
    pub identity_enabled: Option<bool>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub badge: Option<String>,
}

impl ServerIdentity {
    pub fn active_tag(&self) -> Option<&str> {
        self.tag.as_deref().filter(|tag| {
            self.identity_enabled == Some(true) && !tag.trim().is_empty()
                && tag.chars().count() <= 4 && !tag.chars().any(char::is_control)
        })
    }
}

#[derive(Debug, Clone)]
pub struct ServerTagChoice {
    pub id: String,
    pub name: String,
    pub tag: Option<String>,
}

impl User {
    pub fn display(&self) -> &str {
        self.global_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.username)
    }
}

pub mod kind {
    pub const GUILD_TEXT: u8 = 0;
    pub const DM: u8 = 1;
    pub const GUILD_VOICE: u8 = 2;
    pub const GROUP_DM: u8 = 3;
    pub const CATEGORY: u8 = 4;
    pub const ANNOUNCEMENT: u8 = 5;
    pub const STAGE_VOICE: u8 = 13;
}

#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: u8,
    #[serde(default)]
    pub flags: u64,
    /// Effective permissions for the current user, when supplied by Discord.
    #[serde(default)]
    pub permissions: Option<String>,
    #[serde(default)]
    pub permission_overwrites: Vec<crate::server_admin::Overwrite>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub recipients: Vec<User>,
    #[serde(default)]
    pub recipient_ids: Vec<String>,
    #[serde(default)]
    pub last_message_id: Option<String>,
    /// Group DM icon hash.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub managed: bool,
    #[serde(default)]
    pub application_id: Option<String>,
    #[serde(skip)]
    pub generated_name: bool,
}

impl Channel {
    pub fn is_text(&self) -> bool {
        matches!(self.kind, kind::GUILD_TEXT | kind::ANNOUNCEMENT | 10..=12)
    }
    pub fn is_obfuscated(&self) -> bool {
        self.flags & (1 << 17) != 0
    }

    pub fn is_stage(&self) -> bool {
        self.kind == kind::STAGE_VOICE
    }

    pub fn is_voice(&self) -> bool {
        matches!(self.kind, kind::GUILD_VOICE | kind::STAGE_VOICE)
    }

    pub fn is_dm(&self) -> bool {
        matches!(self.kind, kind::DM | kind::GROUP_DM)
    }
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("unknown")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Attachment {
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub waveform: Option<String>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        let by_type = self.content_type.as_deref().is_some_and(|t| t.starts_with("image/"));
        let lower = self.filename.to_ascii_lowercase();
        let by_ext = [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| lower.ends_with(e));
        (by_type || by_ext) && self.width.is_some()
    }

    pub fn is_gif(&self) -> bool {
        self.content_type.as_deref() == Some("image/gif") || self.filename.to_ascii_lowercase().ends_with(".gif")
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EmbedMedia {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EmbedName {
    #[serde(default)]
    pub name: String,
}

/// A name/value field in a rich (bot) embed.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct EmbedField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub inline: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EmbedFooter {
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Embed {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub color: Option<u32>,
    #[serde(default)]
    pub provider: Option<EmbedName>,
    #[serde(default)]
    pub author: Option<EmbedName>,
    #[serde(default)]
    pub image: Option<EmbedMedia>,
    #[serde(default)]
    pub thumbnail: Option<EmbedMedia>,
    #[serde(default)]
    pub video: Option<EmbedMedia>,
    #[serde(default)]
    pub fields: Vec<EmbedField>,
    #[serde(default)]
    pub footer: Option<EmbedFooter>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StickerItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 1 = PNG, 2 = APNG, 3 = Lottie, 4 = GIF
    #[serde(default)]
    pub format_type: u8,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Emoji {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub animated: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Reaction {
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub me: bool,
    #[serde(default)]
    pub emoji: Emoji,
}

/// The message a reply points to (only the parts we show).
#[derive(Debug, Clone, Deserialize)]
pub struct ReplyTo {
    pub author: User,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ComponentOption {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessageApplication {
    pub id: String,
}

/// A message action row, button, select menu, or nested layout component.
#[derive(Debug, Clone, Deserialize)]
pub struct MessageComponent {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub style: u8,
    #[serde(default)]
    pub custom_id: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub options: Vec<ComponentOption>,
    #[serde(default)]
    pub min_values: Option<usize>,
    #[serde(default)]
    pub max_values: Option<usize>,
    #[serde(default)]
    pub channel_types: Vec<u8>,
    #[serde(default)]
    pub sku_id: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub components: Vec<MessageComponent>,
    #[serde(default)]
    pub accessory: Option<Box<MessageComponent>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Poll {
    pub question: PollMedia,
    #[serde(default)]
    pub answers: Vec<PollAnswer>,
    pub expiry: Option<String>,
    #[serde(default)]
    pub allow_multiselect: bool,
    pub results: Option<PollResults>,
}

#[derive(Debug, Clone)]
pub struct PollDraft {
    pub question: String,
    pub answers: Vec<String>,
    pub hours: u32,
    pub multiple: bool,
}

impl PollDraft {
    pub fn payload(&self) -> Option<serde_json::Value> {
        use serde_json::json;
        let question = self.question.trim();
        let answers: Vec<_> = self.answers.iter().map(|value| value.trim()).collect();
        if !(1..=300).contains(&question.chars().count())
            || !(2..=10).contains(&answers.len())
            || !answers.iter().all(|answer| (1..=55).contains(&answer.chars().count()))
            || !(1..=768).contains(&self.hours)
        { return None; }
        let answers: Vec<_> = answers.into_iter().map(|text| json!({"poll_media":{"text":text}})).collect();
        Some(json!({"question":{"text":question},"answers":answers,"duration":self.hours,
            "allow_multiselect":self.multiple,"layout_type":1}))
    }
}

impl Poll {
    pub fn is_open(&self) -> bool {
        !self.results.as_ref().is_some_and(|results| results.is_finalized)
            && self.expiry.as_deref().is_none_or(|raw| {
                chrono::DateTime::parse_from_rfc3339(raw).is_ok_and(|end| end > chrono::Utc::now())
            })
    }

    pub fn accepts_votes(&self, answers: &[u32]) -> bool {
        self.is_open() && (self.allow_multiselect || answers.len() <= 1)
            && answers.iter().enumerate().all(|(index, id)| !answers[..index].contains(id)
                && self.answers.iter().any(|answer| answer.answer_id == *id))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PollMedia {
    pub text: Option<String>,
    pub emoji: Option<Emoji>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PollAnswer {
    pub answer_id: u32,
    pub poll_media: PollMedia,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PollResults {
    #[serde(default)]
    pub is_finalized: bool,
    #[serde(default)]
    pub answer_counts: Vec<PollAnswerCount>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PollAnswerCount {
    pub id: u32,
    pub count: u64,
    #[serde(default)]
    pub me_voted: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: u8,
    pub channel_id: String,
    pub author: User,
    #[serde(default)]
    pub application_id: Option<String>,
    #[serde(default)]
    pub application: Option<MessageApplication>,
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub flags: u64,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
    #[serde(default)]
    pub components: Vec<MessageComponent>,
    #[serde(default)]
    pub poll: Option<Poll>,
    #[serde(default)]
    pub sticker_items: Vec<StickerItem>,
    #[serde(default)]
    pub mentions: Vec<User>,
    #[serde(default)]
    pub mention_everyone: bool,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub referenced_message: Option<Box<ReplyTo>>,
}

impl Message {
    pub fn button_application_id(&self) -> Option<&str> {
        [
            self.application_id.as_deref(),
            self.application.as_ref().map(|app| app.id.as_str()),
            Some(self.author.id.as_str()),
        ]
        .into_iter()
        .flatten()
        .find(|id| sf(id) != 0)
    }

    pub fn action_component(&self, kind: u8, custom_id: &str) -> Option<&MessageComponent> {
        MessageComponent::find_action(&self.components, kind, custom_id)
    }
}

impl MessageComponent {
    pub fn action_id(&self) -> Option<&str> {
        self.custom_id.as_deref().filter(|id| {
            !self.disabled && (self.kind == 2 && self.url.is_none() && self.sku_id.is_none()
                && !matches!(self.style, 5 | 6) || matches!(self.kind, 3 | 5..=8))
                && !id.is_empty() && id.chars().count() <= 100
        })
    }

    pub fn selection_limits(&self) -> (usize, usize) {
        let max = self.max_values.unwrap_or(1).min(25);
        (self.min_values.unwrap_or(1).min(25), max)
    }

    pub fn accepts_values(&self, values: &[String]) -> bool {
        if self.kind == 2 {
            return values.is_empty();
        }
        let (min, max) = self.selection_limits();
        (min..=max).contains(&values.len())
            && values.iter().enumerate().all(|(index, value)| {
                !values[..index].contains(value)
                    && if self.kind == 3 {
                        self.options.iter().any(|option| &option.value == value)
                    } else {
                        sf(value) != 0
                    }
            })
    }

    fn find_action<'a>(components: &'a [Self], kind: u8, custom_id: &str) -> Option<&'a Self> {
        components.iter().find_map(|component| {
            if component.kind == kind && component.action_id() == Some(custom_id) {
                return Some(component);
            }
            Self::find_action(&component.components, kind, custom_id).or_else(|| {
                component.accessory.as_deref()
                    .and_then(|child| Self::find_action(std::slice::from_ref(child), kind, custom_id))
            })
        })
    }
}

/// A custom server emoji used in someone's custom status (rendered as an image).
#[derive(Debug, Clone)]
pub struct StatusEmoji {
    pub name: String,
    pub id: String,
    pub animated: bool,
}

/// Online status and what someone is doing, from presence updates.
#[derive(Debug, Clone, Default)]
pub struct Presence {
    /// "online", "idle", "dnd" or "offline"
    pub status: String,
    /// e.g. "Playing Minecraft", "Listening to Spotify", or a custom status.
    pub activity: Option<String>,
    pub activities: Vec<String>,
    pub spotify: Option<SpotifyTrack>,
    /// A custom (image) emoji on the custom status, shown before the text.
    /// Unicode status emoji are kept inline in the text instead.
    pub custom_emoji: Option<StatusEmoji>,
}

#[derive(Debug, Clone)]
pub struct SpotifyTrack {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
}

impl Presence {
    pub fn from_json(v: &serde_json::Value) -> Self {
        let status = v["status"].as_str().unwrap_or("offline").to_string();
        let mut custom = None;
        let mut custom_emoji = None;
        let mut activities = Vec::new();
        let mut spotify = None;
        for a in v["activities"].as_array().into_iter().flatten() {
            let name = a["name"].as_str().unwrap_or_default();
            let kind = a["type"].as_u64().unwrap_or(0);
            if kind == 2 && name == "Spotify" && spotify.is_none()
                && let Some(title) = a["details"].as_str().filter(|title| !title.trim().is_empty())
            {
                spotify = Some(SpotifyTrack {
                    title: title.to_owned(),
                    artist: a["state"].as_str().map(str::to_owned),
                    album: a["assets"]["large_text"].as_str().map(str::to_owned),
                });
            }
            match kind {
                4 => {
                    let ej = &a["emoji"];
                    let text = a["state"].as_str().unwrap_or_default();
                    // Custom (image) emoji have an id; unicode ones just a name.
                    let emoji = ej["id"].as_str().map(|id| StatusEmoji {
                        name: ej["name"].as_str().unwrap_or_default().to_string(),
                        id: id.to_string(),
                        animated: ej["animated"].as_bool().unwrap_or(false),
                    });
                    let prefix = if emoji.is_none() {
                        ej["name"].as_str().map(|n| format!("{n} ")).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let s = format!("{prefix}{text}").trim().to_string();
                    if !s.is_empty() || emoji.is_some() {
                        custom = Some(s);
                        custom_emoji = emoji;
                    }
                }
                kind if !name.is_empty() => {
                    activities.push(match kind {
                        1 => format!("Streaming {name}"),
                        2 => match a["details"].as_str() {
                            Some(song) if name == "Spotify" => format!("Listening to {song}"),
                            _ => format!("Listening to {name}"),
                        },
                        3 => format!("Watching {name}"),
                        5 => format!("Competing in {name}"),
                        _ => format!("Playing {name}"),
                    });
                }
                _ => {}
            }
        }
        let activity = custom.clone().or_else(|| activities.first().cloned());
        if let Some(custom) = custom { activities.insert(0, custom); }
        Self { status, activity, activities, spotify, custom_emoji }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn poll_drafts_validate_text_duration_and_answer_count() {
        let mut draft = PollDraft {
            question: "  Pick a day  ".into(),
            answers: vec!["Monday".into(), " Friday ".into()],
            hours: 24,
            multiple: true,
        };
        let payload = draft.payload().unwrap();
        assert_eq!(payload["question"]["text"], "Pick a day");
        assert_eq!(payload["answers"][1]["poll_media"]["text"], "Friday");
        draft.answers.push("  ".into());
        assert!(draft.payload().is_none());
        draft.answers.pop();
        draft.hours = 769;
        assert!(draft.payload().is_none());
    }

    #[test]
    fn presence_prefers_custom_status_then_activity() {
        let p = Presence::from_json(&json!({
            "status": "dnd",
            "activities": [
                { "type": 2, "name": "Spotify", "details": "Song Title", "state": "Artist", "assets": {"large_text": "Album"} },
                { "type": 4, "name": "Custom Status", "state": "busy coding", "emoji": { "name": "💻" } }
            ]
        }));
        assert_eq!(p.status, "dnd");
        let spotify = p.spotify.as_ref().unwrap();
        assert_eq!(spotify.title, "Song Title");
        assert_eq!(spotify.artist.as_deref(), Some("Artist"));
        assert_eq!(spotify.album.as_deref(), Some("Album"));
        assert!(p.activities.iter().any(|activity| activity == "Listening to Song Title"));
        assert_eq!(p.activity.as_deref(), Some("💻 busy coding"));

        let p = Presence::from_json(&json!({ "status": "online", "activities": [{ "type": 0, "name": "Minecraft" }] }));
        assert_eq!(p.activity.as_deref(), Some("Playing Minecraft"));

        let p = Presence::from_json(&json!({ "status": "idle", "activities": [{ "type": 2, "name": "Spotify", "details": "Song" }] }));
        assert_eq!(p.activity.as_deref(), Some("Listening to Song"));
    }
}
