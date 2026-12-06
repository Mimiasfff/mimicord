//! In-memory cache of servers, channels and messages.
//!
//! Kept deliberately small: messages are only held for channels you have
//! opened, and each channel keeps at most `MAX_LIVE` live messages.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::http::PAGE;
use crate::model::{Channel, Emoji, Message, Presence, Reaction, User, kind, sf};

const MAX_LIVE: usize = 300;
pub const DM_ID: &str = "@me";
pub const MEMBER_PAGE_SIZE: usize = 100;
const MEMBER_LIST_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Guild {
    pub id: String,
    pub name: String,
    /// Server icon hash.
    pub icon: Option<String>,
    pub boosts: crate::boosts::BoostStatus,
    /// Text channels only, in Discord's display order.
    pub channels: Vec<Channel>,
    /// Voice channels are separate from text history and the composer.
    voice_channels: Vec<Channel>,
    /// Channel category records, keyed by ID.
    categories: HashMap<String, Channel>,
}

impl Guild {
    pub fn category_name(&self, id: &str) -> Option<&str> {
        self.categories.get(id)?.name.as_deref()
    }

    pub fn component_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().chain(&self.voice_channels).chain(self.categories.values())
    }

    pub fn sidebar_channels(&self) -> Vec<&Channel> {
        let mut channels: Vec<_> = self.channels.iter().chain(&self.voice_channels).collect();
        if !self.voice_channels.is_empty() {
            channels.sort_by_cached_key(|channel| server_channel_order(channel, &self.categories));
        }
        channels
    }

    fn sort(&mut self) {
        if self.id == DM_ID {
            self.channels.sort_by_cached_key(|c| {
                std::cmp::Reverse(c.last_message_id.as_deref().map(sf).unwrap_or_else(|| sf(&c.id)))
            });
            return;
        }
        let cats = &self.categories;
        self.channels.sort_by_cached_key(|channel| server_channel_order(channel, cats));
    }

    fn upsert(&mut self, ch: Channel) {
        if ch.is_obfuscated() {
            self.channels.retain(|channel| channel.id != ch.id);
            self.voice_channels.retain(|channel| channel.id != ch.id);
            self.categories.remove(&ch.id);
        } else if ch.kind == kind::CATEGORY {
            self.categories.insert(ch.id.clone(), ch);
        } else {
            let channels = if ch.is_voice() {
                self.channels.retain(|channel| channel.id != ch.id);
                &mut self.voice_channels
            } else {
                self.voice_channels.retain(|channel| channel.id != ch.id);
                &mut self.channels
            };
            if let Some(existing) = channels.iter_mut().find(|channel| channel.id == ch.id) {
                *existing = ch;
            } else {
                channels.push(ch);
            }
        }
    }
}

fn server_channel_order(channel: &Channel, categories: &HashMap<String, Channel>) -> (bool, i64, Option<String>, bool, i64, u64) {
    let category = channel.parent_id.as_ref().and_then(|id| categories.get(id));
    (
        category.is_some(),
        category.and_then(|record| record.position).unwrap_or(0),
        channel.parent_id.clone(),
        channel.is_voice(),
        channel.position.unwrap_or(0),
        sf(&channel.id),
    )
}

#[derive(Default)]
pub struct ServerLayout {
    pub order: Vec<String>,
    pub folders: Vec<(String, Vec<String>)>,
}

impl ServerLayout {
    fn from_settings(settings: &Value) -> Self {
        let mut layout = Self::default();
        for folder in settings["guild_folders"].as_array().into_iter().flatten() {
            let servers: Vec<_> = folder["guild_ids"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).map(str::to_owned).collect();
            layout.order.extend(servers.iter().cloned());
            if !servers.is_empty() && (folder["id"].is_u64() || folder["id"].is_string()) {
                let name = folder["name"].as_str().filter(|name| !name.trim().is_empty())
                    .map(str::to_owned).unwrap_or_else(|| format!("Folder {}", layout.folders.len() + 1));
                layout.folders.push((name, servers));
            }
        }
        if layout.order.is_empty() {
            layout.order = settings["guild_positions"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).map(str::to_owned).collect();
        }
        layout
    }
}

/// A server the viewer and the profiled user are both in.
#[derive(Clone)]
pub struct MutualGuild {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
}

/// A friend the viewer and the profiled user have in common.
#[derive(Clone)]
pub struct MutualFriend {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
}

/// A profile badge (Nitro, HypeSquad, Active Developer, …) from the profile API.
#[derive(Clone)]
pub struct ProfileBadge {
    /// Badge icon hash, served from the badge-icons CDN.
    pub icon: String,
    pub description: String,
}

/// Rich profile data from /users/{id}/profile plus the viewer's private note.
#[derive(Clone, Default)]
pub struct FullProfile {
    pub bio: Option<String>,
    pub pronouns: Option<String>,
    pub banner: Option<String>,
    pub accent_color: Option<u32>,
    pub mutual_guilds: Vec<MutualGuild>,
    pub mutual_friends: Vec<MutualFriend>,
    pub mutual_friends_count: u32,
    pub badges: Vec<ProfileBadge>,
    pub note: Option<String>,
    /// True once the profile fetch has completed (success or not).
    pub loaded: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Store {
    pub me: Option<User>,
    pub session_id: Option<String>,
    premium_type: Option<u64>,
    pub profiles: HashMap<String, User>,
    server_identities: HashMap<String, crate::model::ServerIdentity>,
    /// Richer profile data fetched from /users/{id}/profile (+ saved note).
    pub full_profiles: HashMap<String, FullProfile>,
    pub friends: HashSet<String>,
    pub guilds: Vec<Guild>,
    pub server_layout: ServerLayout,
    /// Guild ID -> user ID -> current voice or Stage channel.
    voice_states: HashMap<String, HashMap<String, String>>,
    pub messages: HashMap<String, VecDeque<Message>>,
    /// user id -> display name (for rendering mentions)
    pub users: HashMap<String, String>,
    /// user id -> avatar hash
    pub avatars: HashMap<String, String>,
    /// channel id -> name (for rendering #channel mentions)
    pub channel_names: HashMap<String, String>,
    pub unread: HashSet<String>,
    pub mentioned: HashSet<String>,
    /// Channels whose full history is already loaded.
    pub exhausted: HashSet<String>,
    /// user id -> online status and activity
    pub presences: HashMap<String, Presence>,
    /// guild id -> (role id -> role name), for member list group names
    pub roles: HashMap<String, HashMap<String, String>>,
    /// Member list of the server channel being viewed (user accounts only).
    pub member_list: Option<MemberList>,
    /// channel id -> (user id -> when they last started typing)
    pub typing: HashMap<String, HashMap<String, std::time::Instant>>,
    /// guild id -> its custom emojis (id, name, animated)
    pub guild_emojis: HashMap<String, Vec<CustomEmoji>>,
    /// guild id -> its custom stickers
    pub guild_stickers: HashMap<String, Vec<GuildSticker>>,
}

#[derive(Clone)]
pub struct CustomEmoji {
    pub id: String,
    pub name: String,
    pub animated: bool,
    pub available: bool,
    managed: bool,
}

impl CustomEmoji {
    pub fn message_code(&self) -> String {
        let animated = if self.animated { "a" } else { "" };
        format!("<{animated}:{}:{}>", self.name, self.id)
    }
}

#[derive(Clone)]
pub struct GuildSticker {
    pub id: String,
    pub name: String,
    /// 1 = PNG, 2 = APNG, 3 = Lottie, 4 = GIF.
    pub format_type: u8,
    pub available: bool,
}

pub enum ListItem {
    Group { name: String, count: u64 },
    Member { id: String, name: String, avatar: Option<String> },
}

pub struct MemberList {
    guild_id: String,
    list_id: Option<String>,
    requested: Instant,
    // Keep unfilled positions so later updates address their original indices.
    items: Vec<Option<ListItem>>,
}

impl MemberList {
    pub fn items(&self) -> impl Iterator<Item = &ListItem> {
        self.items.iter().flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.items().next().is_none()
    }

    /// A zero duration indicates that the server has not supplied an initial snapshot.
    pub fn loading_remaining(&self) -> Option<Duration> {
        self.list_id.is_none().then(|| MEMBER_LIST_TIMEOUT.saturating_sub(self.requested.elapsed()))
    }
}

fn member_range(op: &Value) -> Option<(usize, usize)> {
    let start = usize::try_from(op["range"][0].as_u64()?).ok()?;
    let end = usize::try_from(op["range"][1].as_u64()?).ok()?;
    (start <= end && start < MEMBER_PAGE_SIZE)
        .then(|| (start, end.min(MEMBER_PAGE_SIZE - 1) + 1))
}

impl Store {
    pub fn my_id(&self) -> Option<&str> {
        self.me.as_ref().map(|u| u.id.as_str())
    }

    fn remember_user(&mut self, u: &User) {
        self.users.insert(u.id.clone(), u.display().to_string());
        let profile = self.profiles.entry(u.id.clone()).or_insert_with(|| u.clone());
        if !u.username.is_empty() { profile.username.clone_from(&u.username); }
        if u.bio.is_some() { profile.bio.clone_from(&u.bio); }
        if u.pronouns.is_some() { profile.pronouns.clone_from(&u.pronouns); }
        if let Some(identity) = &u.primary_guild {
            self.server_identities.insert(u.id.clone(), identity.clone());
            profile.primary_guild = Some(identity.clone());
        }
        if let Some(hash) = &u.avatar {
            self.avatars.insert(u.id.clone(), hash.clone());
        }
    }

    /// The user a DM is with (first recipient), for showing their avatar.
    pub fn dm_user<'a>(&self, ch: &'a Channel) -> Option<&'a str> {
        ch.recipients.first().map(|u| u.id.as_str()).or_else(|| ch.recipient_ids.first().map(String::as_str))
    }

    fn dms(&mut self) -> &mut Guild {
        &mut self.guilds[0]
    }

    pub fn is_dm(&self, channel_id: &str) -> bool {
        self.guilds.first().is_some_and(|g| g.channels.iter().any(|c| c.id == channel_id))
    }

    pub fn guild_has_unread(&self, g: &Guild) -> (bool, bool) {
        let unread = g.channels.iter().any(|c| self.unread.contains(&c.id));
        let mention = g.channels.iter().any(|c| self.mentioned.contains(&c.id));
        (unread, mention)
    }

    /// Give DMs a readable name built from their recipients.
    fn name_dm(&self, ch: &mut Channel) {
        if !ch.generated_name && ch.name.as_deref().is_some_and(|n| !n.is_empty()) {
            return;
        }
        let mut names: Vec<String> = ch.recipients.iter().map(|u| u.display().to_string()).collect();
        for id in &ch.recipient_ids {
            if !ch.recipients.iter().any(|user| &user.id == id) {
                names.push(self.users.get(id).cloned().unwrap_or_else(|| id.clone()));
            }
        }
        ch.generated_name = true;
        ch.name = Some(if names.is_empty() {
            if ch.kind == kind::GROUP_DM { "Group DM".into() } else { "Unknown DM".into() }
        } else { names.join(", ") });
    }

    fn parse_guild(&mut self, v: &Value) -> Option<Guild> {
        if v["unavailable"].as_bool() == Some(true) {
            return None;
        }
        let id = v["id"].as_str()?.to_string();
        let name = v["name"]
            .as_str()
            .or_else(|| v["properties"]["name"].as_str())
            .unwrap_or("Unnamed server")
            .to_string();
        let icon = v["icon"].as_str().or_else(|| v["properties"]["icon"].as_str()).map(str::to_string);
        let mut boosts = crate::boosts::BoostStatus::default();
        boosts.update(v);
        let mut g = Guild { id, name, icon, boosts, channels: Vec::new(), voice_channels: Vec::new(), categories: HashMap::new() };
        let roles: HashMap<String, String> = v["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["id"].as_str()?.to_string(), r["name"].as_str()?.to_string())))
            .collect();
        if !roles.is_empty() {
            self.roles.insert(g.id.clone(), roles);
        }
        self.update_guild_expressions(&g.id, v);
        for pr in v["presences"].as_array().into_iter().flatten() {
            self.on_presence(pr);
        }
        if let Some(states) = v["voice_states"].as_array() {
            self.voice_states.remove(&g.id);
            for state in states {
                self.apply_voice_state(&g.id, state);
            }
        }
        for c in v["channels"].as_array().into_iter().flatten() {
            if let Ok(ch) = Channel::deserialize(c) {
                if ch.is_text() && !ch.is_obfuscated() {
                    self.channel_names.insert(ch.id.clone(), ch.label().to_string());
                }
                if ch.is_text() || ch.is_voice() || ch.kind == kind::CATEGORY {
                    g.upsert(ch);
                }
            }
        }
        g.sort();
        Some(g)
    }

    fn update_guild_expressions(&mut self, guild_id: &str, value: &Value) -> bool {
        let mut changed = false;
        if let Some(emojis) = value["emojis"].as_array() {
            self.guild_emojis.insert(guild_id.to_string(), emojis.iter().filter_map(|emoji| {
                Some(CustomEmoji {
                    id: emoji["id"].as_str()?.to_string(),
                    name: emoji["name"].as_str()?.to_string(),
                    animated: emoji["animated"].as_bool().unwrap_or(false),
                    available: emoji["available"].as_bool().unwrap_or(true),
                    managed: emoji["managed"].as_bool().unwrap_or(false),
                })
            }).collect());
            changed = true;
        }
        if let Some(stickers) = value["stickers"].as_array() {
            self.guild_stickers.insert(guild_id.to_string(), stickers.iter().filter_map(|sticker| {
                Some(GuildSticker {
                    id: sticker["id"].as_str()?.to_string(),
                    name: sticker["name"].as_str()?.to_string(),
                    format_type: sticker["format_type"].as_u64().unwrap_or(1) as u8,
                    available: sticker["available"].as_bool().unwrap_or(true),
                })
            }).collect());
            changed = true;
        }
        changed
    }

    pub fn on_guild_expressions(&mut self, value: &Value) -> bool {
        let Some(id) = value["guild_id"].as_str() else { return false };
        self.guilds.iter().any(|guild| guild.id == id) && self.update_guild_expressions(id, value)
    }

    pub fn server_identity(&self, user_id: &str) -> Option<&crate::model::ServerIdentity> {
        self.server_identities.get(user_id)
    }

    fn update_server_identity(&mut self, user_id: &str, fields: &Value) -> bool {
        let Some(value) = fields.get("primary_guild").or_else(|| fields.get("clan")) else { return false };
        let identity: Option<crate::model::ServerIdentity> = serde_json::from_value(value.clone()).ok();
        if let Some(identity) = &identity {
            self.server_identities.insert(user_id.to_owned(), identity.clone());
        } else {
            self.server_identities.remove(user_id);
        }
        if let Some(profile) = self.profiles.get_mut(user_id) {
            profile.primary_guild.clone_from(&identity);
        }
        if let Some(me) = &mut self.me && me.id == user_id {
            me.primary_guild = identity;
        }
        true
    }

    pub fn on_current_user_update(&mut self, user: &Value) -> bool {
        let mut changed = false;
        if let Some(premium) = user.get("premium_type") {
            self.premium_type = premium.as_u64();
            changed = true;
        }
        if let Some(id) = self.my_id().map(str::to_owned) {
            changed |= self.update_server_identity(&id, user);
        }
        changed
    }

    fn expression_destination(&self, channel_id: &str) -> Option<(&Guild, &Channel)> {
        self.guilds.iter().find_map(|guild| {
            guild.channels.iter().find(|channel| channel.id == channel_id)
                .map(|channel| (guild, channel))
        })
    }

    pub fn emoji_catalog(&self, channel_id: &str) -> impl Iterator<Item = (&Guild, impl Iterator<Item = &CustomEmoji>)> {
        const USE_EXTERNAL_EMOJI: u64 = 1 << 18;
        let (current, external_allowed) = self.expression_context(channel_id, USE_EXTERNAL_EMOJI);
        self.expression_sources(current).filter_map(move |guild| {
            let local = Some(guild.id.as_str()) == current;
            let entries = self.guild_emojis.get(&guild.id)?.iter().filter(move |emoji| {
                emoji.available && (local || (external_allowed && (emoji.managed || self.premium_type != Some(0))))
            });
            Some((guild, entries))
        })
    }

    pub fn sticker_catalog(&self, channel_id: &str) -> impl Iterator<Item = (&Guild, impl Iterator<Item = &GuildSticker>)> {
        const USE_EXTERNAL_STICKERS: u64 = 1 << 37;
        let (current, external_allowed) = self.expression_context(channel_id, USE_EXTERNAL_STICKERS);
        self.expression_sources(current).filter_map(move |guild| {
            if Some(guild.id.as_str()) != current
                && (!external_allowed || matches!(self.premium_type, Some(0 | 1)))
            {
                return None;
            }
            let entries = self.guild_stickers.get(&guild.id)?.iter().filter(|sticker| sticker.available);
            Some((guild, entries))
        })
    }

    fn expression_context(&self, channel_id: &str, permission: u64) -> (Option<&str>, bool) {
        let Some((guild, channel)) = self.expression_destination(channel_id) else { return (None, false) };
        if guild.id == DM_ID {
            return (None, true);
        }
        // Discord validates permissions the gateway doesn't supply.
        let allowed = channel.permissions.as_deref().and_then(|bits| bits.parse::<u64>().ok())
            .is_none_or(|bits| bits & (permission | (1 << 3)) != 0);
        (Some(guild.id.as_str()), allowed)
    }

    fn expression_sources<'a>(&'a self, current: Option<&'a str>) -> impl Iterator<Item = &'a Guild> {
        self.guilds.iter().find(|guild| Some(guild.id.as_str()) == current).into_iter().chain(
            self.guilds.iter().filter(move |guild| guild.id != DM_ID && Some(guild.id.as_str()) != current),
        )
    }

    pub fn on_ready(&mut self, d: &Value) {
        self.session_id = d["session_id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
        self.guild_emojis.clear();
        self.guild_stickers.clear();
        self.premium_type = d["user"]["premium_type"].as_u64();
        self.profiles.clear();
        self.server_identities.clear();
        self.full_profiles.clear();
        self.presences.clear();
        self.friends.clear();
        self.server_layout = ServerLayout::from_settings(&d["user_settings"]);
        self.me = User::deserialize(&d["user"]).ok();
        if let Some(me) = self.me.clone() {
            self.remember_user(&me);
        }
        for u in d["users"].as_array().into_iter().flatten() {
            if let Ok(u) = User::deserialize(u) {
                self.remember_user(&u);
            }
        }

        for relationship in d["relationships"].as_array().into_iter().flatten() {
            self.on_relationship(relationship, false);
        }

        // A fresh session may have missed events: drop cached messages.
        self.messages.clear();
        self.exhausted.clear();
        self.guilds.clear();
        self.voice_states.clear();
        self.guilds.push(Guild {
            id: DM_ID.into(),
            name: "Direct Messages".into(),
            icon: None,
            boosts: crate::boosts::BoostStatus::default(),
            channels: Vec::new(),
            voice_channels: Vec::new(),
            categories: HashMap::new(),
        });

        let mut dms = Vec::new();
        for c in d["private_channels"].as_array().into_iter().flatten() {
            if let Ok(mut ch) = Channel::deserialize(c)
                && ch.is_dm() {
                    for u in &ch.recipients {
                        self.remember_user(u);
                    }
                    self.name_dm(&mut ch);
                    dms.push(ch);
                }
        }
        self.dms().channels = dms;
        self.dms().sort();

        for g in d["guilds"].as_array().into_iter().flatten() {
            if let Some(g) = self.parse_guild(g) {
                self.guilds.push(g);
            }
        }

        for pr in d["presences"].as_array().into_iter().flatten() {
            self.on_presence(pr);
        }
        for pr in d["merged_presences"]["friends"].as_array().into_iter().flatten() {
            self.on_presence(pr);
        }
    }

    pub fn on_server_layout_settings(&mut self, settings: &Value) -> bool {
        if settings["guild_folders"].is_array() {
            self.server_layout = ServerLayout::from_settings(settings);
            return true;
        }
        if settings["guild_positions"].is_array() {
            self.server_layout.order = ServerLayout::from_settings(settings).order;
            return true;
        }
        false
    }

    pub fn on_relationship(&mut self, relationship: &Value, removed: bool) -> bool {
        if let Ok(user) = User::deserialize(&relationship["user"]) {
            self.remember_user(&user);
        }
        let Some(id) = relationship["id"].as_str().or_else(|| relationship["user"]["id"].as_str()) else {
            return false;
        };
        if !removed && relationship["type"].as_u64() == Some(1) {
            self.friends.insert(id.to_owned())
        } else {
            self.friends.remove(id)
        }
    }

    pub fn voice_users(&self, guild: &str, channel: &str) -> Vec<&str> {
        let mut names: Vec<_> = self.voice_states.get(guild).into_iter().flatten()
            .filter(|(_, current)| current.as_str() == channel)
            .map(|(user, _)| self.users.get(user).map_or("Unknown member", String::as_str))
            .collect();
        names.sort_unstable();
        names
    }

    pub fn on_voice_state(&mut self, state: &Value) -> bool {
        let Some(guild) = state["guild_id"].as_str() else { return false };
        self.apply_voice_state(guild, state)
    }

    fn apply_voice_state(&mut self, guild: &str, state: &Value) -> bool {
        let Some(id) = state["user_id"].as_str() else { return false };
        if let Ok(user) = User::deserialize(&state["member"]["user"]) {
            self.remember_user(&user);
        }
        match state.get("channel_id") {
            Some(Value::String(channel)) => {
                self.voice_states.entry(guild.to_owned()).or_default()
                    .insert(id.to_owned(), channel.clone());
                true
            }
            Some(Value::Null) => self.voice_states.get_mut(guild).is_some_and(|states| states.remove(id).is_some()),
            _ => false,
        }
    }

    /// PRESENCE_UPDATE, and presence objects inside other payloads.
    pub fn on_presence(&mut self, d: &Value) -> bool {
        let Some(id) = d["user"]["id"].as_str().or_else(|| d["user_id"].as_str()) else { return false };
        let id = id.to_string();
        if let Ok(u) = User::deserialize(&d["user"])
            && !u.username.is_empty()
        {
            self.remember_user(&u);
        }
        self.presences.insert(id, Presence::from_json(d));
        true
    }

    /// Stores a fetched profile (JSON from /users/{id}/profile) plus its note,
    /// resolving mutual-guild names/icons from the servers we're in.
    pub fn set_full_profile(&mut self, user_id: &str, profile: &Value, note: Option<String>) {
        let up = &profile["user_profile"];
        let user = &profile["user"];
        self.update_server_identity(user_id, user);
        let bio = up["bio"].as_str().or_else(|| user["bio"].as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string);
        let pronouns = up["pronouns"]
            .as_str()
            .or_else(|| user["pronouns"].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let banner = up["banner"].as_str().or_else(|| user["banner"].as_str()).map(str::to_string);
        let accent_color = up["accent_color"].as_u64().or_else(|| user["accent_color"].as_u64()).map(|c| c as u32);

        let mutual_guilds = profile["mutual_guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|mg| {
                let id = mg["id"].as_str()?;
                let g = self.guilds.iter().find(|g| g.id == id);
                Some(MutualGuild {
                    id: id.to_string(),
                    name: g.map(|g| g.name.clone()).unwrap_or_else(|| "Server".into()),
                    icon: g.and_then(|g| g.icon.clone()),
                })
            })
            .collect();
        let mutual_friends: Vec<MutualFriend> = profile["mutual_friends"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|mf| {
                let id = mf["id"].as_str()?;
                let name = mf["global_name"].as_str().filter(|s| !s.is_empty()).or_else(|| mf["username"].as_str())?;
                Some(MutualFriend { id: id.to_string(), name: name.to_string(), avatar: mf["avatar"].as_str().map(str::to_string) })
            })
            .collect();
        let mutual_friends_count = profile["mutual_friends_count"].as_u64().unwrap_or(mutual_friends.len() as u64) as u32;

        let badges = profile["badges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                let icon = b["icon"].as_str().filter(|icon| {
                    (1..=64).contains(&icon.len()) && icon.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                })?;
                Some(ProfileBadge { icon: icon.to_string(), description: b["description"].as_str().unwrap_or_default().to_string() })
            })
            .collect();

        self.full_profiles.insert(
            user_id.to_string(),
            FullProfile {
                bio,
                pronouns,
                banner,
                accent_color,
                mutual_guilds,
                mutual_friends,
                mutual_friends_count,
                badges,
                note,
                loaded: true,
                error: None,
            },
        );
    }

    /// Marks a profile fetch as failed (so the UI stops showing a spinner).
    pub fn set_profile_error(&mut self, user_id: &str, error: String) {
        let entry = self.full_profiles.entry(user_id.to_string()).or_default();
        entry.loaded = true;
        entry.error = Some(error);
    }

    /// Updates the cached note after a successful save.
    pub fn set_cached_note(&mut self, user_id: &str, note: Option<String>) {
        self.full_profiles.entry(user_id.to_string()).or_default().note = note;
    }

    /// Starts tracking the member list for a server (see GUILD_MEMBER_LIST_UPDATE).
    pub fn reset_member_list(&mut self, guild_id: Option<&str>) {
        self.member_list = guild_id.map(|guild_id| MemberList {
            guild_id: guild_id.to_string(),
            list_id: None,
            requested: Instant::now(),
            items: Vec::new(),
        });
    }

    fn list_item(&mut self, guild_id: &str, v: &Value) -> Option<ListItem> {
        if let Some(g) = v.get("group") {
            let id = g["id"].as_str().unwrap_or_default();
            let name = match id {
                "online" => "Online".to_string(),
                "offline" => "Offline".to_string(),
                rid => self.roles.get(guild_id).and_then(|r| r.get(rid)).cloned().unwrap_or_else(|| "Members".into()),
            };
            return Some(ListItem::Group { name, count: g["count"].as_u64().unwrap_or(0) });
        }
        let m = v.get("member")?;
        let user = User::deserialize(&m["user"]).ok()?;
        self.remember_user(&user);
        if m["presence"].is_object() {
            self.presences.insert(user.id.clone(), Presence::from_json(&m["presence"]));
        }
        let name = m["nick"].as_str().filter(|n| !n.is_empty()).unwrap_or(user.display()).to_string();
        Some(ListItem::Member { id: user.id.clone(), name, avatar: user.avatar.clone() })
    }

    /// Applies the list operations Discord sends for the member sidebar.
    pub fn on_member_list_update(&mut self, d: &Value) -> bool {
        let (Some(gid), Some(list_id), Some(ops)) =
            (d["guild_id"].as_str(), d["id"].as_str(), d["ops"].as_array())
        else { return false };
        let Some(active) = self.member_list.as_ref().filter(|list| list.guild_id == gid) else {
            return false;
        };
        match active.list_id.as_deref() {
            Some(active_id) if active_id != list_id => return false,
            None if !ops.iter().any(|op| {
                op["op"].as_str() == Some("SYNC") && op["items"].is_array() && member_range(op).is_some()
            }) => {
                return false;
            }
            _ => {}
        }
        let mut list = self.member_list.take().expect("active member list");
        list.list_id.get_or_insert_with(|| list_id.to_string());

        for op in ops {
            let index = op["index"].as_u64().and_then(|i| usize::try_from(i).ok());
            match op["op"].as_str().unwrap_or_default() {
                "SYNC" => {
                    if let (Some((start, end)), Some(items)) = (member_range(op), op["items"].as_array()) {
                        list.items.resize_with(list.items.len().max(end), || None);
                        let mut items = items.iter();
                        for slot in &mut list.items[start..end] {
                            *slot = items.next().and_then(|item| self.list_item(gid, item));
                        }
                    }
                }
                "INSERT" => {
                    if let Some(i) = index.filter(|&i| i < MEMBER_PAGE_SIZE) {
                        list.items.resize_with(list.items.len().max(i), || None);
                        list.items.insert(i, self.list_item(gid, &op["item"]));
                        list.items.truncate(MEMBER_PAGE_SIZE);
                    }
                }
                "UPDATE" => {
                    if let Some(slot) = index.and_then(|i| list.items.get_mut(i)) {
                        *slot = self.list_item(gid, &op["item"]);
                    }
                }
                "DELETE" => {
                    if let Some(i) = index.filter(|&i| i < list.items.len()) {
                        list.items.remove(i);
                    }
                }
                "INVALIDATE" => {
                    if let Some((start, end)) = member_range(op) {
                        let end = end.min(list.items.len());
                        if start < end {
                            list.items[start..end].fill_with(|| None);
                        }
                    }
                }
                _ => {}
            }
        }
        self.member_list = Some(list);
        true
    }

    fn find_message(&mut self, d: &Value) -> Option<&mut Message> {
        let (cid, mid) = (d["channel_id"].as_str()?, d["message_id"].as_str()?);
        self.messages.get_mut(cid)?.iter_mut().rev().find(|m| m.id == mid)
    }

    /// MESSAGE_REACTION_ADD / MESSAGE_REACTION_REMOVE
    pub fn on_reaction(&mut self, d: &Value, added: bool) -> bool {
        let from_me = self.my_id().is_some_and(|me| d["user_id"].as_str() == Some(me));
        let Ok(emoji) = Emoji::deserialize(&d["emoji"]) else { return false };
        let Some(m) = self.find_message(d) else { return false };
        let same = |e: &Emoji| match (&e.id, &emoji.id) {
            (Some(a), Some(b)) => a == b,
            (None, None) => e.name == emoji.name,
            _ => false,
        };
        match m.reactions.iter().position(|r| same(&r.emoji)) {
            Some(i) if added => {
                m.reactions[i].count += 1;
                m.reactions[i].me |= from_me;
            }
            Some(i) => {
                let r = &mut m.reactions[i];
                r.count = r.count.saturating_sub(1);
                if from_me {
                    r.me = false;
                }
                if r.count == 0 {
                    m.reactions.remove(i);
                }
            }
            None if added => m.reactions.push(Reaction { count: 1, me: from_me, emoji }),
            None => {}
        }
        true
    }

    /// TYPING_START: records that a user is typing in a channel.
    pub fn on_typing(&mut self, d: &Value) -> bool {
        let (Some(cid), Some(uid)) = (d["channel_id"].as_str(), d["user_id"].as_str()) else { return false };
        if self.my_id() == Some(uid) {
            return false;
        }
        if let Ok(member) = User::deserialize(&d["member"]["user"]) {
            self.remember_user(&member);
        }
        self.typing.entry(cid.to_string()).or_default().insert(uid.to_string(), std::time::Instant::now());
        true
    }

    /// Names of people typing in a channel right now (typing lasts ~9s).
    pub fn typing_names(&self, channel_id: &str) -> Vec<String> {
        let Some(users) = self.typing.get(channel_id) else { return Vec::new() };
        let mut names: Vec<String> = users
            .iter()
            .filter(|(_, t)| t.elapsed() < std::time::Duration::from_secs(9))
            .map(|(id, _)| self.users.get(id).cloned().unwrap_or_else(|| "Someone".into()))
            .collect();
        names.sort();
        names
    }

    /// Clears a user's typing state once they send (called from insert_message).
    fn stop_typing(&mut self, channel_id: &str, user_id: &str) {
        if let Some(u) = self.typing.get_mut(channel_id) {
            u.remove(user_id);
        }
    }

    pub fn clear_reactions(&mut self, d: &Value) -> bool {
        match self.find_message(d) {
            Some(m) => {
                m.reactions.clear();
                true
            }
            None => false,
        }
    }

    pub fn on_guild_create(&mut self, d: &Value) -> bool {
        let Some(g) = self.parse_guild(d) else { return false };
        match self.guilds.iter_mut().find(|x| x.id == g.id) {
            Some(existing) if !d["channels"].is_array() => {
                return existing.boosts.update(d) || d["emojis"].is_array() || d["stickers"].is_array();
            }
            Some(existing) => *existing = g,
            None => self.guilds.push(g),
        }
        true
    }

    pub fn on_guild_update(&mut self, d: &Value) -> bool {
        let Some(id) = d["id"].as_str() else { return false };
        let Some(guild) = self.guilds.iter_mut().find(|guild| guild.id == id) else { return false };
        if let Some(name) = d["name"].as_str() {
            guild.name = name.to_string();
        }
        let icon_changed = d.get("icon").is_some_and(|icon| {
            let previous = guild.icon.clone();
            guild.icon = icon.as_str().map(str::to_owned);
            previous != guild.icon
        });
        let boosts_changed = guild.boosts.update(d);
        let expressions_changed = self.update_guild_expressions(id, d);
        expressions_changed || d["name"].is_string() || icon_changed || boosts_changed
    }

    pub fn on_guild_delete(&mut self, d: &Value) -> bool {
        if d["unavailable"].as_bool() == Some(true) {
            return false; // outage, not a leave
        }
        let Some(id) = d["id"].as_str() else { return false };
        let before = self.guilds.len();
        self.guilds.retain(|g| g.id == DM_ID || g.id != id);
        self.guild_emojis.remove(id);
        self.guild_stickers.remove(id);
        before != self.guilds.len()
    }

    pub fn group_dm(&self, id: &str) -> Option<&Channel> {
        self.guilds.first()?.channels.iter().find(|channel| channel.kind == kind::GROUP_DM && channel.id == id)
    }

    pub fn update_group_recipient(&mut self, channel: &str, user: &str, profile: Option<User>, added: bool) -> bool {
        let Some(mut group) = self.group_dm(channel).cloned() else { return false };
        if let Some(profile) = &profile { self.remember_user(profile); }
        if added {
            if let Some(profile) = profile
                && !group.recipients.iter().any(|entry| entry.id == user)
            {
                group.recipients.push(profile);
            }
            if !group.recipient_ids.iter().any(|id| id == user) && !group.recipients.iter().any(|entry| entry.id == user) {
                group.recipient_ids.push(user.to_owned());
            }
        } else {
            group.recipient_ids.retain(|id| id != user);
            group.recipients.retain(|entry| entry.id != user);
        }
        self.name_dm(&mut group);
        let dms = self.dms();
        dms.upsert(group);
        dms.sort();
        true
    }

    pub fn upsert_channel(&mut self, d: &Value) -> bool {
        let previous = d["id"].as_str()
            .and_then(|id| self.guilds.first()?.channels.iter().find(|channel| channel.id == id));
        let Ok(mut ch) = Channel::deserialize(d) else { return false };
        if let Some(previous) = previous {
            if d.get("type").is_none() { ch.kind = previous.kind; }
            if d.get("name").is_none() {
                ch.name.clone_from(&previous.name);
                ch.generated_name = previous.generated_name;
            }
            if d.get("icon").is_none() { ch.icon.clone_from(&previous.icon); }
            if d.get("owner_id").is_none() { ch.owner_id.clone_from(&previous.owner_id); }
            if d.get("application_id").is_none() { ch.application_id.clone_from(&previous.application_id); }
            if d.get("managed").is_none() { ch.managed = previous.managed; }
            if d.get("recipients").is_none() && d.get("recipient_ids").is_none() {
                ch.recipients.clone_from(&previous.recipients);
                ch.recipient_ids.clone_from(&previous.recipient_ids);
            }
            if d.get("last_message_id").is_none() { ch.last_message_id.clone_from(&previous.last_message_id); }
        }
        if ch.is_dm() {
            for user in &ch.recipients { self.remember_user(user); }
            self.name_dm(&mut ch);
            let dms = self.dms();
            dms.upsert(ch);
            dms.sort();
            return true;
        }
        if !(ch.is_text() || ch.is_voice() || ch.kind == kind::CATEGORY) {
            return false;
        }
        if ch.is_obfuscated() {
            self.channel_names.remove(&ch.id);
        } else if ch.is_text() {
            self.channel_names.insert(ch.id.clone(), ch.label().to_string());
        }
        let Some(gid) = ch.guild_id.clone() else { return false };
        let Some(g) = self.guilds.iter_mut().find(|g| g.id == gid) else { return false };
        g.upsert(ch);
        g.sort();
        true
    }

    pub fn remove_channel(&mut self, d: &Value) -> bool {
        let Some(id) = d["id"].as_str() else { return false };
        for g in &mut self.guilds {
            g.channels.retain(|c| c.id != id);
            g.voice_channels.retain(|c| c.id != id);
            if g.categories.remove(id).is_some() {
                g.sort();
            }
        }
        for states in self.voice_states.values_mut() {
            states.retain(|_, channel| channel != id);
        }
        self.messages.remove(id);
        true
    }

    /// Adds a fetched page of history (newest-first, as the API returns it).
    pub fn add_history(&mut self, channel_id: &str, msgs: Vec<Message>, older: bool) {
        for m in &msgs {
            self.remember_user(&m.author);
        }
        if msgs.len() < PAGE {
            self.exhausted.insert(channel_id.to_string());
        } else if !older {
            self.exhausted.remove(channel_id);
        }
        let q = self.messages.entry(channel_id.to_string()).or_default();
        if older {
            for m in msgs {
                q.push_front(m);
            }
        } else {
            let mut fresh: VecDeque<Message> = msgs.into_iter().rev().collect();
            // Keep live messages that arrived while the request was in flight.
            let newest = fresh.back().map(|m| sf(&m.id)).unwrap_or(0);
            fresh.extend(q.drain(..).filter(|m| sf(&m.id) > newest));
            *q = fresh;
        }
    }

    /// Inserts (or replaces) a live message. Returns true if it's new.
    pub fn insert_message(&mut self, m: Message) -> bool {
        self.remember_user(&m.author);
        for u in &m.mentions {
            self.remember_user(u);
        }
        let cid = m.channel_id.clone();
        self.stop_typing(&cid, &m.author.id);

        if let Some(dm) = self.guilds.first_mut().and_then(|g| g.channels.iter_mut().find(|c| c.id == cid)) {
            dm.last_message_id = Some(m.id.clone());
            self.guilds[0].sort();
        }

        let Some(q) = self.messages.get_mut(&cid) else { return true };
        if let Some(existing) = q.iter_mut().rev().find(|x| x.id == m.id) {
            *existing = m;
            return false;
        }
        q.push_back(m);
        if q.len() > MAX_LIVE {
            q.pop_front();
            self.exhausted.remove(&cid);
        }
        true
    }

    pub fn update_message(&mut self, d: &Value) -> bool {
        let (Some(cid), Some(id)) = (d["channel_id"].as_str(), d["id"].as_str()) else { return false };
        let Some(q) = self.messages.get_mut(cid) else { return false };
        let Some(m) = q.iter_mut().rev().find(|m| m.id == id) else { return false };
        if let Some(c) = d["content"].as_str() {
            m.content = c.to_string();
        }
        if let Some(e) = d["edited_timestamp"].as_str() {
            m.edited_timestamp = Some(e.to_string());
        }
        if let Some(attachments) = d.get("attachments").and_then(|value| Deserialize::deserialize(value).ok()) {
            m.attachments = attachments;
        }
        if let Some(embeds) = d.get("embeds").and_then(|value| Deserialize::deserialize(value).ok()) {
            m.embeds = embeds;
        }
        if let Some(flags) = d["flags"].as_u64() {
            m.flags = flags;
        }
        if let Some(application) = d.get("application_id").and_then(|value| Deserialize::deserialize(value).ok()) {
            m.application_id = application;
        }
        if let Some(application) = d.get("application").and_then(|value| Deserialize::deserialize(value).ok()) {
            m.application = application;
        }
        if let Some(components) = d.get("components").and_then(|value| Deserialize::deserialize(value).ok()) {
            m.components = components;
        }
        if let Some(poll) = d.get("poll") {
            if let Ok(full) = Deserialize::deserialize(poll) {
                m.poll = full;
            } else if let Some(cached) = m.poll.as_mut()
                && let Some(results) = poll.get("results").and_then(|value| Deserialize::deserialize(value).ok())
            {
                cached.results = results;
            }
        }
        true
    }

    pub fn on_poll_vote(&mut self, d: &Value, added: bool) -> bool {
        let (Some(channel), Some(message), Some(user), Some(answer)) = (
            d["channel_id"].as_str(), d["message_id"].as_str(), d["user_id"].as_str(),
            d["answer_id"].as_u64().and_then(|id| u32::try_from(id).ok()),
        ) else { return false };
        let own = self.my_id() == Some(user);
        let Some(poll) = self.messages.get_mut(channel)
            .and_then(|messages| messages.iter_mut().find(|entry| entry.id == message))
            .and_then(|message| message.poll.as_mut())
        else { return false };
        if !poll.answers.iter().any(|entry| entry.answer_id == answer) { return false; }
        let Some(results) = poll.results.as_mut().filter(|results| !results.is_finalized) else { return false };
        if let Some(count) = results.answer_counts.iter_mut().find(|entry| entry.id == answer) {
            if own && count.me_voted == added { return false; }
            count.count = if added { count.count.saturating_add(1) } else { count.count.saturating_sub(1) };
            if own { count.me_voted = added; }
        } else if added {
            results.answer_counts.push(crate::model::PollAnswerCount { id: answer, count: 1, me_voted: own });
        } else {
            return false;
        }
        true
    }

    pub fn delete_messages(&mut self, cid: &str, ids: &[&str]) -> bool {
        let Some(q) = self.messages.get_mut(cid) else { return false };
        let before = q.len();
        q.retain(|m| !ids.contains(&m.id.as_str()));
        before != q.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "id": id, "channel_id": "c", "content": id,
            "author": { "id": "u", "username": "u" }
        }))
        .unwrap()
    }

    #[test]
    fn partial_group_edit_preserves_owner_and_members() {
        use serde_json::json;
        let mut store = Store::default();
        store.on_ready(&json!({"user":{"id":"1","username":"Tester"}}));
        assert!(store.upsert_channel(&json!({
            "id": "123", "type": 3, "owner_id": "1", "name": "Before", "icon": "image",
            "recipients": [{"id":"2","username":"Alice"},{"id":"3","username":"Bob"}]
        })));
        assert!(store.upsert_channel(&json!({"id":"123", "name":"After"})));
        let group = &store.guilds[0].channels[0];
        assert_eq!(group.name.as_deref(), Some("After"));
        assert_eq!(group.owner_id.as_deref(), Some("1"));
        assert_eq!(group.icon.as_deref(), Some("image"));
        assert_eq!(group.recipients.len(), 2);
        assert!(store.upsert_channel(&json!({"id":"123", "name":null, "icon":null})));
        let group = &store.guilds[0].channels[0];
        assert!(group.generated_name);
        assert!(group.icon.is_none());
        assert_eq!(group.recipients.len(), 2);
    }

    #[test]
    fn poll_keeps_its_question_when_discord_updates_only_the_results() {
        use serde_json::json;
        let mut store = Store::default();
        store.on_ready(&json!({"user":{"id":"1","username":"Tester"}}));
        store.add_history("20", Vec::new(), false);
        store.insert_message(serde_json::from_value(json!({
            "id":"50", "channel_id":"20", "author":{"id":"2","username":"Friend"},
            "poll":{
                "question":{"text":"What should we play?"},
                "answers":[{"answer_id":1,"poll_media":{"text":"Co-op"}}],
                "results":{"is_finalized":false,"answer_counts":[]}
            }
        })).unwrap());
        let vote = json!({"channel_id":"20","message_id":"50","user_id":"1","answer_id":1});
        assert!(store.on_poll_vote(&vote, true));
        assert!(!store.on_poll_vote(&vote, true));
        let poll = store.messages["20"][0].poll.as_ref().unwrap();
        assert!(poll.results.as_ref().unwrap().answer_counts[0].me_voted);
        assert!(store.update_message(&json!({"channel_id":"20","id":"50","poll":{
            "results":{"is_finalized":true,"answer_counts":[{"id":1,"count":4,"me_voted":true}]}
        }})));
        assert!(!store.on_poll_vote(&vote, false));
        let poll = store.messages["20"][0].poll.as_ref().unwrap();
        assert_eq!(poll.question.text.as_deref(), Some("What should we play?"));
        assert_eq!(poll.results.as_ref().unwrap().answer_counts[0].count, 4);
    }

    #[test]
    fn server_tag_can_be_hidden_and_cleared() {
        use serde_json::json;
        let mut store = Store::default();
        assert!(store.update_server_identity("1", &json!({"primary_guild":{
            "identity_guild_id":"10", "identity_enabled":true, "tag":"TAG"
        }})));
        assert!(store.server_identity("1").unwrap().identity_enabled.unwrap());
        assert!(store.update_server_identity("1", &json!({"primary_guild":{
            "identity_guild_id":"10", "identity_enabled":false, "tag":"TAG"
        }})));
        assert!(!store.server_identity("1").unwrap().identity_enabled.unwrap());
        assert!(store.update_server_identity("1", &json!({"primary_guild":null})));
        assert!(store.server_identity("1").is_none());
    }

    #[test]
    fn history_pages_and_live_messages_stay_ordered() {
        let mut s = Store::default();
        // API returns newest first.
        s.add_history("c", vec![msg("5"), msg("4")], false);
        s.insert_message(msg("6"));
        s.insert_message(msg("6")); // duplicate from gateway echo
        s.add_history("c", vec![msg("3"), msg("2")], true);
        let ids: Vec<&str> = s.messages["c"].iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "4", "5", "6"]);
        assert!(s.exhausted.contains("c"));
    }

    #[test]
    fn member_snapshots_accept_scoped_lists_without_mixing_streams() {
        use serde_json::json;

        let mut store = Store::default();
        store.reset_member_list(Some("g"));
        assert!(store.member_list.as_ref().unwrap().loading_remaining().is_some());

        assert!(!store.on_member_list_update(&json!({
            "guild_id": "g", "id": "everyone",
            "ops": [{"op": "UPDATE", "index": 0, "item": {"group": {"id": "online", "count": 10}}}]
        })));
        assert!(store.on_member_list_update(&json!({
            "guild_id": "g", "id": "scoped-list",
            "ops": [{"op": "SYNC", "range": [5, 99], "items": [
                {"member": {"user": {"id": "one", "username": "First"}}},
                {},
                {"member": {"user": {"id": "two", "username": "Second"}}}
            ]}]
        })));
        assert!(!store.on_member_list_update(&json!({
            "guild_id": "g", "id": "everyone",
            "ops": [{"op": "SYNC", "range": [0, 99], "items": []}]
        })));
        assert!(store.on_member_list_update(&json!({
            "guild_id": "g", "id": "scoped-list",
            "ops": [
                {"op": "INVALIDATE", "range": [5, 6]},
                {"op": "UPDATE", "index": 7, "item": {"member": {"user": {"id": "two", "username": "Updated"}}}}
            ]
        })));

        let list = store.member_list.as_ref().unwrap();
        assert!(list.loading_remaining().is_none());
        let mut items = list.items();
        assert!(matches!(items.next(), Some(ListItem::Member { id, name, .. }) if id == "two" && name == "Updated"));
        assert!(items.next().is_none());
    }

    #[test]
    fn voice_and_stage_channels_appear_in_sidebar_without_entering_text_history() {
        use serde_json::json;

        let mut store = Store::default();
        assert!(store.on_guild_create(&json!({
            "id": "1", "channels": [
                {"id": "10", "type": 4, "name": "General"},
                {"id": "20", "type": 0, "name": "Chat", "parent_id": "10"},
                {"id": "30", "type": 2, "name": "Voice", "parent_id": "10"},
                {"id": "40", "type": 13, "name": "Stage", "parent_id": "10"}
            ]
        })));
        let guild = &store.guilds[0];
        assert_eq!(guild.channels.len(), 1);
        assert_eq!(guild.sidebar_channels().iter().map(|channel| channel.id.as_str()).collect::<Vec<_>>(), ["20", "30", "40"]);

        assert!(store.upsert_channel(&json!({
            "id": "30", "guild_id": "1", "type": 2, "name": "Voice renamed", "parent_id": "10"
        })));
        assert_eq!(store.guilds[0].sidebar_channels()[1].label(), "Voice renamed");
        assert!(!store.on_guild_create(&json!({"id": "1", "unavailable": true})));
        assert_eq!(store.guilds[0].sidebar_channels().len(), 3);
        assert!(store.remove_channel(&json!({"id": "30"})));
        assert_eq!(store.guilds[0].sidebar_channels().len(), 2);
    }

    #[test]
    fn voice_sidebar_respects_visibility_and_tracks_participant_moves() {
        use serde_json::json;

        let mut store = Store::default();
        assert!(store.on_guild_create(&json!({
            "id": "1", "channels": [
                {"id": "10", "type": 2, "name": "Talk"},
                {"id": "20", "type": 2, "name": "Private", "flags": 131072},
                {"id": "30", "type": 13, "name": "Stage"}
            ],
            "voice_states": [
                {"user_id": "100", "channel_id": "10", "member": {"user": {"id": "100", "username": "Alex"}}}
            ]
        })));
        assert_eq!(store.guilds[0].sidebar_channels().len(), 2);
        assert_eq!(store.voice_users("1", "10"), ["Alex"]);
        assert!(store.on_voice_state(&json!({"guild_id":"1", "user_id":"100", "channel_id":"30"})));
        assert!(store.voice_users("1", "10").is_empty());
        assert_eq!(store.voice_users("1", "30"), ["Alex"]);
        assert!(store.on_voice_state(&json!({"guild_id":"1", "user_id":"100", "channel_id":null})));
        assert!(store.voice_users("1", "30").is_empty());
        assert!(store.upsert_channel(&json!({"guild_id":"1", "id":"30", "type":13, "flags":131072})));
        assert_eq!(store.guilds[0].sidebar_channels().len(), 1);
        assert!(store.upsert_channel(&json!({"guild_id":"1", "id":"30", "type":13, "name":"Stage"})));
        assert_eq!(store.guilds[0].sidebar_channels().len(), 2);
    }

    #[test]
    fn expression_catalog_follows_destination_permissions_and_account_plan() {
        use serde_json::json;

        let mut store = Store::default();
        store.on_ready(&json!({
            "user": {"id":"1","username":"me","premium_type":3},
            "private_channels": [
                {"id":"dm","type":1,"recipients":[{"id":"2","username":"friend"}]},
                {"id":"group","type":3,"name":"Group"}
            ],
            "guilds": [
                {"id":"source","channels":[{"id":"local","type":0}],
                 "emojis":[{"id":"wave","name":"wave","animated":true},
                           {"id":"disabled","name":"disabled","available":false}],
                 "stickers":[{"id":"happy","name":"happy"},
                             {"id":"disabled","name":"disabled","available":false}]},
                {"id":"destination","channels":[{"id":"allowed","type":0,"permissions":"137439215616"},
                                                 {"id":"blocked","type":0,"permissions":"0"}],
                 "emojis":[{"id":"local_wave","name":"wave"}],
                 "stickers":[{"id":"local_happy","name":"happy"}]}
            ]
        }));
        let emojis = |store: &Store, channel| store.emoji_catalog(channel).flat_map(|(_, entries)| entries)
            .map(CustomEmoji::message_code).collect::<Vec<_>>();
        let stickers = |store: &Store, channel| store.sticker_catalog(channel).flat_map(|(_, entries)| entries)
            .map(|sticker| sticker.id.clone()).collect::<Vec<_>>();

        assert_eq!(emojis(&store, "allowed"), ["<:wave:local_wave>", "<a:wave:wave>"]);
        assert_eq!(stickers(&store, "allowed"), ["local_happy", "happy"]);
        assert_eq!(emojis(&store, "blocked"), ["<:wave:local_wave>"]);
        assert_eq!(stickers(&store, "blocked"), ["local_happy"]);
        assert_eq!(emojis(&store, "dm"), ["<a:wave:wave>", "<:wave:local_wave>"]);
        assert_eq!(stickers(&store, "group"), ["happy", "local_happy"]);

        assert!(store.on_current_user_update(&json!({"premium_type":1})));
        assert!(!emojis(&store, "dm").is_empty());
        assert!(stickers(&store, "dm").is_empty());
        assert!(store.on_current_user_update(&json!({"premium_type":0})));
        assert!(emojis(&store, "dm").is_empty());
        assert_eq!(stickers(&store, "local"), ["happy"]);
        assert_eq!(emojis(&store, "local"), ["<a:wave:wave>"]);

        assert!(store.on_guild_expressions(&json!({"guild_id":"source","emojis":[]})));
        assert!(emojis(&store, "local").is_empty());
        assert_eq!(stickers(&store, "local"), ["happy"]);
        assert!(store.on_guild_delete(&json!({"id":"source"})));
        assert!(!store.guild_stickers.contains_key("source"));
    }

    #[test]
    fn ready_data_retains_profile_friends_and_server_order() {
        use serde_json::json;

        let mut store = Store::default();
        store.on_ready(&json!({
            "user": {"id":"1","username":"me"},
            "users": [{"id":"2","username":"alex","bio":"Hello","pronouns":"they/them"}],
            "relationships": [{"id":"2","type":1,"user":{"id":"2","username":"alex"}}],
            "user_settings": {"guild_folders":[{"id":null,"guild_ids":["40"]},{"id":"99","name":"Games","guild_ids":["20","30"]}]}
        }));
        assert_eq!(store.profiles["2"].bio.as_deref(), Some("Hello"));
        assert_eq!(store.profiles["2"].pronouns.as_deref(), Some("they/them"));
        assert!(store.friends.contains("2"));
        assert_eq!(store.server_layout.order, ["40", "20", "30"]);
        assert_eq!(store.server_layout.folders[0].1, ["20", "30"]);
        assert!(store.on_relationship(&json!({"id":"2"}), true));
        assert!(!store.friends.contains("2"));
    }

    #[test]
    fn category_metadata_tracks_renames_and_deletion() {
        use serde_json::json;

        let mut store = Store::default();
        assert!(store.on_guild_create(&json!({
            "id": "g", "name": "Server", "channels": [
                {"id": "10", "type": 4, "name": "General", "position": 5},
                {"id": "20", "type": 0, "name": "Chat", "parent_id": "10"}
            ]
        })));
        assert_eq!(store.guilds[0].category_name("10"), Some("General"));
        assert!(store.upsert_channel(&json!({
            "id": "10", "guild_id": "g", "type": 4, "name": "Renamed", "position": 5
        })));
        assert_eq!(store.guilds[0].category_name("10"), Some("Renamed"));
        assert!(store.remove_channel(&json!({"id": "10"})));
        assert_eq!(store.guilds[0].category_name("10"), None);
        assert_eq!(store.guilds[0].channels[0].id, "20");
    }
}
