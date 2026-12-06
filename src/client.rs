//! The UI-independent Discord client: owns the cache, reacts to gateway
//! events and runs REST requests in the background.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::{mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel}, watch};

use crate::http::{FavoriteGif, Http};
use crate::model::{Message, User};

/// A small avatar image URL for a user (their avatar, or Discord's default).
pub fn avatar_cdn(u: &User) -> String {
    match &u.avatar {
        Some(hash) => format!("https://cdn.discordapp.com/avatars/{}/{}.png?size=64", u.id, hash),
        None => {
            let idx = (crate::model::sf(&u.id) >> 22) % 6;
            format!("https://cdn.discordapp.com/embed/avatars/{idx}.png")
        }
    }
}
use crate::store::{DM_ID, MEMBER_PAGE_SIZE, Store};

/// Discord's upload limit for accounts without Nitro.
pub const MAX_UPLOAD: u64 = 10 * 1024 * 1024;

pub enum Upload {
    File(PathBuf),
    ClipboardImage(Vec<u8>),
}

impl Upload {
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Self::File(path) => path.file_name().map(|name| name.to_string_lossy()).unwrap_or(Cow::Borrowed("file")),
            Self::ClipboardImage(_) => Cow::Borrowed("clipboard-image.png"),
        }
    }

    fn into_payload(self) -> Result<(String, Vec<u8>), String> {
        let name = self.name().into_owned();
        match self {
            Self::File(path) => {
                let bytes = std::fs::read(path).map_err(|error| format!("couldn't read {name}: {error}"))?;
                Ok((name, bytes))
            }
            Self::ClipboardImage(bytes) => Ok((name, bytes)),
        }
    }
}

pub enum AppEvent {
    Dispatch { t: String, d: Value },
    Conn(String),
    Fatal(String),
    History { channel_id: String, older: bool, result: Result<Vec<Message>, String> },
    Sent { content: String, result: Result<Message, String> },
    Gifs(Result<Vec<FavoriteGif>, String>),
    /// A fetched user profile: the /profile JSON plus the saved note.
    Profile { user_id: String, result: Result<(Value, Option<String>), String> },
    /// A background action (edit, delete, react) failed; show the reason.
    ActionFailed(String),
}

/// A message the UI should notify about (DM or mention while unfocused).
#[derive(Clone)]
pub struct Notification {
    pub author: String,
    pub body: String,
    pub channel_id: String,
    pub is_dm: bool,
    /// The sender's avatar image URL (so each toast shows the right person).
    pub avatar_url: String,
    /// For a server message: "#channel · Server"; None for a DM.
    pub context: Option<String>,
}

/// How loud a new message is: `Ping` is a DM, an @mention or @everyone/@here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Message,
    Ping,
}

/// Where a message came from, for per-server/per-person sound rules and cooldowns.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Server(String),
    /// A one-to-one DM, keyed by the other person.
    User(String),
    /// A group DM, keyed by its channel.
    Group(String),
}

impl Source {
    /// A stable settings key such as `server:123`.
    pub fn key(&self) -> String {
        match self {
            Source::Server(id) => format!("server:{id}"),
            Source::User(id) => format!("user:{id}"),
            Source::Group(id) => format!("group:{id}"),
        }
    }
}

/// A new message from someone else in a chat you aren't looking at, so the UI
/// can play a sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub kind: AlertKind,
    pub source: Source,
    pub author_id: String,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Event sender that can also wake the UI thread (needed by the GUI, which
/// sleeps until something happens).
#[derive(Clone)]
pub struct EventTx {
    tx: UnboundedSender<AppEvent>,
    wake: Option<Wake>,
}

impl EventTx {
    /// Returns false if the UI has gone away.
    pub fn send(&self, ev: AppEvent) -> bool {
        let ok = self.tx.send(ev).is_ok();
        if let Some(wake) = &self.wake {
            wake();
        }
        ok
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

pub fn channel(wake: Option<Wake>) -> (EventTx, UnboundedReceiver<AppEvent>) {
    let (tx, rx) = unbounded_channel();
    (EventTx { tx, wake }, rx)
}

pub struct Client {
    pub store: Store,
    http: Http,
    tx: EventTx,
    rt: Handle,
    /// The channel currently being viewed.
    pub open: Option<String>,
    pub loading: HashSet<String>,
    /// User ids whose profile fetch is in flight.
    loading_profiles: HashSet<String>,
    /// Last error / info message for the user.
    pub status: String,
    /// Connection state text, e.g. "Connected".
    pub conn: String,
    /// Text of a message that failed to send, for the UI to put back.
    pub restore_input: Option<String>,
    /// Outgoing gateway payloads (status, member list subscriptions).
    cmds: UnboundedSender<Value>,
    presence: watch::Sender<Value>,
    pub bot: bool,
    /// Our own status: "online", "idle", "dnd" or "invisible".
    pub my_status: String,
    /// Our own custom status text (None = cleared).
    pub my_custom_status: Option<String>,
    /// Saved GIFs, once loaded.
    pub gifs: Option<Vec<FavoriteGif>>,
    pub gifs_loading: bool,
    pub gif_error: Option<String>,
    /// When we last told Discord we're typing (rate-limited to ~once/8s).
    last_typing: Option<Instant>,
    /// Notifications raised this frame, drained by the UI.
    pub notifications: Vec<Notification>,
    /// Sound alerts raised this frame, drained by the UI.
    pub alerts: Vec<Alert>,
    /// True while the app window has focus (suppresses notifications and unread).
    pub focused: bool,
}

fn presence_payload(status: &str, custom: Option<&str>) -> Value {
    let activities = match custom {
        Some(text) => json!([{ "type": 4, "name": "Custom Status", "state": text }]),
        None => json!([]),
    };
    json!({ "status": status, "since": 0, "activities": activities, "afk": false })
}

impl Client {
    /// Starts the gateway connection on `rt` and returns the client.
    pub fn start(token: String, bot: bool, tx: EventTx, rt: Handle) -> anyhow::Result<Self> {
        let http = Http::new(&token, bot)?;
        let (cmds, cmd_rx) = unbounded_channel();
        let (presence, presence_rx) = watch::channel(presence_payload("online", None));
        rt.spawn(crate::gateway::run(token, bot, tx.clone(), cmd_rx, presence_rx));
        Ok(Self {
            store: Store::default(),
            http,
            tx,
            rt,
            open: None,
            loading: HashSet::new(),
            loading_profiles: HashSet::new(),
            status: String::new(),
            conn: "Connecting…".into(),
            restore_input: None,
            cmds,
            presence,
            bot,
            my_status: "online".into(),
            my_custom_status: None,
            gifs: None,
            gifs_loading: false,
            gif_error: None,
            last_typing: None,
            notifications: Vec::new(),
            alerts: Vec::new(),
            focused: true,
        })
    }

    /// Sets our online status for everyone else (online / idle / dnd / invisible).
    pub fn set_status(&mut self, status: &str) {
        self.my_status = status.to_string();
        self.send_presence();
    }

    /// Sets (or clears, with an empty string) our custom status text.
    pub fn set_custom_status(&mut self, text: &str) {
        let text = text.trim();
        let previous = self.my_custom_status.take();
        if let Some(presence) = self.store.me.as_ref().and_then(|me| self.store.presences.get_mut(&me.id)) {
            if let Some(previous) = previous.as_ref() {
                if presence.activities.first() == Some(previous) {
                    presence.activities.remove(0);
                }
                if presence.activity.as_ref() == Some(previous) {
                    presence.activity = presence.activities.first().cloned();
                }
            }
            presence.custom_emoji = None;
        }
        self.my_custom_status = (!text.is_empty()).then(|| text.chars().take(128).collect());
        self.send_presence();
    }

    /// Sends our current status + custom status to the gateway (op 3).
    fn send_presence(&mut self) {
        self.presence.send_replace(presence_payload(
            &self.my_status,
            self.my_custom_status.as_deref(),
        ));
        self.set_own_presence();
    }

    /// Fetches a user's full profile (bio, pronouns, mutuals) and note, once.
    /// No-op for bots (the endpoint is user-account only).
    pub fn fetch_profile(&mut self, user_id: &str) {
        if self.bot || user_id.is_empty() || !user_id.bytes().all(|b| b.is_ascii_digit()) {
            return;
        }
        if self.loading_profiles.contains(user_id) || self.store.full_profiles.get(user_id).is_some_and(|p| p.loaded) {
            return;
        }
        self.loading_profiles.insert(user_id.to_string());
        let (http, tx, id) = (self.http.clone(), self.tx.clone(), user_id.to_string());
        self.rt.spawn(async move {
            let result = async {
                let profile = http.profile(&id).await.map_err(|e| e.to_string())?;
                // A missing note isn't an error.
                let note = http.note(&id).await.unwrap_or(None);
                Ok::<_, String>((profile, note))
            }
            .await;
            tx.send(AppEvent::Profile { user_id: id, result });
        });
    }

    /// Saves (or clears) the private note on a user; updates the cache optimistically.
    pub fn save_note(&mut self, user_id: &str, text: &str) {
        if self.bot {
            return;
        }
        let trimmed = text.trim();
        let note = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self.store.set_cached_note(user_id, note.clone());
        let (http, tx, id, body) = (self.http.clone(), self.tx.clone(), user_id.to_string(), trimmed.to_string());
        self.rt.spawn(async move {
            if let Err(e) = http.set_note(&id, &body).await {
                tx.send(AppEvent::ActionFailed(format!("Couldn't save note: {e}")));
            }
        });
    }

    fn set_own_presence(&mut self) {
        if let Some(me) = self.store.my_id().map(str::to_string) {
            let shown = if self.my_status == "invisible" { "offline" } else { self.my_status.as_str() };
            let presence = self.store.presences.entry(me).or_default();
            presence.status = shown.to_string();
            if let Some(text) = &self.my_custom_status {
                presence.activity = Some(text.clone());
            }
        }
    }

    /// Asks Discord for the member list (with online status) of the server
    /// channel being viewed. This is what the official client does; bots
    /// don't support it.
    fn subscribe_members(&mut self) {
        let guild = self.open.as_deref().and_then(|cid| {
            self.store.guilds.iter().find(|g| g.id != DM_ID && g.channels.iter().any(|c| c.id == cid))
        });
        let Some(gid) = guild.map(|g| g.id.clone()).filter(|_| !self.bot) else {
            self.store.reset_member_list(None);
            return;
        };
        let cid = self.open.clone().unwrap_or_default();
        self.store.reset_member_list(Some(&gid));
        let mut channels = serde_json::Map::new();
        channels.insert(cid, json!([[0, MEMBER_PAGE_SIZE - 1]]));
        let _ = self.cmds.send(json!({ "op": 14, "d": {
            "guild_id": gid, "typing": true, "activities": true, "threads": false, "channels": channels,
        }}));
    }

    /// Loads the saved GIFs (once; call again to refresh).
    pub fn fetch_gifs(&mut self) {
        if self.gifs_loading {
            return;
        }
        if self.bot {
            self.gif_error = Some("Bots don't have saved GIFs.".into());
            self.gifs = Some(Vec::new());
            return;
        }
        self.gifs_loading = true;
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.favorite_gifs().await.map_err(|e| e.to_string());
            tx.send(AppEvent::Gifs(result));
        });
    }

    /// Sends a message with files attached. Files are read in the background.
    pub fn send_with_files(&mut self, content: &str, files: Vec<Upload>, reply_to: Option<String>) -> bool {
        let Some(cid) = self.open.clone() else {
            self.status = "Open a channel first.".into();
            return false;
        };
        let content = content.trim().to_string();
        self.status = format!("Uploading {} file{}…", files.len(), if files.len() == 1 { "" } else { "s" });
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let loaded: Result<Vec<_>, _> = files.into_iter().map(Upload::into_payload).collect();
            let result = match loaded {
                Ok(loaded) => http.send_files(&cid, &content, &loaded, reply_to.as_deref()).await.map_err(|e| e.to_string()),
                Err(error) => Err(error),
            };
            tx.send(AppEvent::Sent { content, result });
        });
        true
    }

    pub fn is_connected(&self) -> bool {
        self.conn.starts_with("Connected")
    }

    /// Applies one event. Returns true if anything visible changed.
    pub fn on_event(&mut self, ev: AppEvent) -> bool {
        match ev {
            AppEvent::Dispatch { t, d } => self.on_dispatch(&t, d),
            AppEvent::Conn(s) => {
                self.conn = s;
                true
            }
            AppEvent::Fatal(s) => {
                self.conn = "Offline".into();
                self.status = s;
                true
            }
            AppEvent::History { channel_id, older, result } => {
                self.loading.remove(&channel_id);
                match result {
                    Ok(msgs) => self.store.add_history(&channel_id, msgs, older),
                    Err(e) => self.status = format!("Couldn't load messages: {e}"),
                }
                true
            }
            AppEvent::Sent { content, result } => {
                match result {
                    Ok(m) => {
                        self.status.clear();
                        self.store.insert_message(m);
                    }
                    Err(e) => {
                        self.status = format!("Send failed: {e}");
                        self.restore_input = Some(content);
                    }
                }
                true
            }
            AppEvent::Gifs(result) => {
                self.gifs_loading = false;
                match result {
                    Ok(g) => {
                        self.gif_error = None;
                        self.gifs = Some(g);
                    }
                    Err(e) => {
                        self.gif_error = Some(format!("Couldn't load saved GIFs: {e}"));
                        self.gifs.get_or_insert_with(Vec::new);
                    }
                }
                true
            }
            AppEvent::Profile { user_id, result } => {
                self.loading_profiles.remove(&user_id);
                match result {
                    Ok((profile, note)) => self.store.set_full_profile(&user_id, &profile, note),
                    Err(e) => self.store.set_profile_error(&user_id, e),
                }
                true
            }
            AppEvent::ActionFailed(msg) => {
                self.status = msg;
                true
            }
        }
    }

    /// "#channel · Server" for a server channel, so notifications say where a
    /// message came from. None for a channel we can't place.
    fn channel_context(&self, cid: &str) -> Option<String> {
        let name = self.store.channel_names.get(cid)?;
        let guild = self.store.guilds.iter().find(|g| g.id != DM_ID && g.channels.iter().any(|c| c.id == cid));
        Some(match guild {
            Some(g) => format!("#{name} · {}", g.name),
            None => format!("#{name}"),
        })
    }

    /// The server a channel belongs to, or the DM person/group it is.
    fn source_of(&self, cid: &str, author_id: &str) -> Source {
        if let Some(dm) = self.store.guilds.first().filter(|g| g.id == DM_ID).and_then(|g| g.channels.iter().find(|c| c.id == cid)) {
            return if dm.recipients.len() + dm.recipient_ids.len() > 1 {
                Source::Group(cid.to_string())
            } else {
                Source::User(self.store.dm_user(dm).unwrap_or(author_id).to_string())
            };
        }
        match self.store.guilds.iter().find(|g| g.channels.iter().any(|c| c.id == cid)) {
            Some(g) => Source::Server(g.id.clone()),
            // Unknown channel (e.g. a thread we haven't loaded): treat as the author.
            None => Source::User(author_id.to_string()),
        }
    }

    /// A human-readable preview of a message for notifications and replies.
    fn preview(&self, m: &Message) -> String {
        let text = crate::format::render_content(m, &self.store);
        let text = text.trim();
        if !text.is_empty() {
            text.chars().take(140).collect()
        } else if !m.attachments.is_empty() {
            format!("Sent {} attachment(s)", m.attachments.len())
        } else if !m.sticker_items.is_empty() {
            "Sent a sticker".into()
        } else {
            "Sent a message".into()
        }
    }

    fn on_dispatch(&mut self, t: &str, d: Value) -> bool {
        match t {
            "READY" => {
                self.store.on_ready(&d);
                let name = self.store.me.as_ref().map(|u| u.display().to_string()).unwrap_or_default();
                self.status = format!("Logged in as {name}");
                if let Some(c) = self.open.clone() {
                    self.fetch_history(&c, false);
                }
                self.set_own_presence();
                self.subscribe_members();
                true
            }
            "PRESENCE_UPDATE" => self.store.on_presence(&d),
            "USER_SETTINGS_UPDATE" => self.store.on_server_layout_settings(&d),
            "RELATIONSHIP_ADD" => self.store.on_relationship(&d, false),
            "RELATIONSHIP_REMOVE" => self.store.on_relationship(&d, true),
            "VOICE_STATE_UPDATE" => self.store.on_voice_state(&d),
            "TYPING_START" => self.store.on_typing(&d),
            "GUILD_MEMBER_LIST_UPDATE" => self.store.on_member_list_update(&d),
            "MESSAGE_REACTION_ADD" => self.store.on_reaction(&d, true),
            "MESSAGE_REACTION_REMOVE" => self.store.on_reaction(&d, false),
            "MESSAGE_REACTION_REMOVE_ALL" | "MESSAGE_REACTION_REMOVE_EMOJI" => self.store.clear_reactions(&d),
            "GUILD_CREATE" => self.store.on_guild_create(&d),
            "GUILD_UPDATE" => self.store.on_guild_update(&d),
            "GUILD_EMOJIS_UPDATE" | "GUILD_STICKERS_UPDATE" => self.store.on_guild_expressions(&d),
            "USER_UPDATE" => self.store.on_current_user_update(&d),
            "GUILD_DELETE" => self.store.on_guild_delete(&d),
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.store.upsert_channel(&d),
            "CHANNEL_DELETE" => self.store.remove_channel(&d),
            "MESSAGE_CREATE" => {
                let Ok(m) = Message::deserialize(&d) else { return false };
                let cid = m.channel_id.clone();
                let me = self.store.my_id().map(str::to_string);
                let from_me = me.as_deref() == Some(m.author.id.as_str());
                // Direct @mention or @everyone/@here both count as a ping.
                let mentions_me = me.as_deref().is_some_and(|id| m.mentions.iter().any(|u| u.id == id));
                let everyone = d["mention_everyone"].as_bool().unwrap_or(false);
                let pinged = mentions_me || everyone;
                let is_dm = self.store.is_dm(&cid);
                let author = m.author.display().to_string();
                let avatar_url = avatar_cdn(&m.author);
                let preview = self.preview(&m);
                let context = if is_dm { None } else { self.channel_context(&cid) };
                let author_id = m.author.id.clone();
                let source = self.source_of(&cid, &author_id);
                let looking_here = self.focused && self.open.as_deref() == Some(cid.as_str());
                let is_new = self.store.insert_message(m);
                if is_new && !from_me && !looking_here {
                    if self.open.as_deref() != Some(cid.as_str()) {
                        self.store.unread.insert(cid.clone());
                        if pinged || is_dm {
                            self.store.mentioned.insert(cid.clone());
                        }
                    }
                    self.alerts.push(Alert {
                        kind: if pinged || is_dm { AlertKind::Ping } else { AlertKind::Message },
                        source: source.clone(),
                        author_id: author_id.clone(),
                    });
                    // Notify on DMs and mentions (including server mentions),
                    // like Discord's default.
                    if pinged || is_dm {
                        self.notifications.push(Notification { author, body: preview, channel_id: cid, is_dm, avatar_url, context });
                    }
                }
                true
            }
            "MESSAGE_UPDATE" => self.store.update_message(&d),
            "MESSAGE_DELETE" => match (d["channel_id"].as_str(), d["id"].as_str()) {
                (Some(c), Some(id)) => self.store.delete_messages(c, &[id]),
                _ => false,
            },
            "MESSAGE_DELETE_BULK" => {
                let ids: Vec<&str> = d["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
                match d["channel_id"].as_str() {
                    Some(c) => self.store.delete_messages(c, &ids),
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// Loads the latest page (`older = false`) or the page before the oldest
    /// loaded message (`older = true`).
    pub fn fetch_history(&mut self, channel_id: &str, older: bool) {
        if self.loading.contains(channel_id) {
            return;
        }
        let before = if older {
            if self.store.exhausted.contains(channel_id) {
                return;
            }
            match self.store.messages.get(channel_id).and_then(|q| q.front()) {
                Some(m) => Some(m.id.clone()),
                None => return,
            }
        } else {
            None
        };
        self.loading.insert(channel_id.to_string());
        let (http, tx, cid) = (self.http.clone(), self.tx.clone(), channel_id.to_string());
        self.rt.spawn(async move {
            let result = http.messages(&cid, before.as_deref()).await.map_err(|e| e.to_string());
            tx.send(AppEvent::History { channel_id: cid, older, result });
        });
    }

    pub fn fetch_older(&mut self) {
        if let Some(c) = self.open.clone() {
            self.fetch_history(&c, true);
        }
    }

    pub fn open_channel(&mut self, id: &str) {
        self.store.unread.remove(id);
        self.store.mentioned.remove(id);
        self.status.clear();
        if !self.store.messages.contains_key(id) {
            self.fetch_history(id, false);
        }
        let was = self.open.replace(id.to_string());
        if was.as_deref() != Some(id) {
            self.subscribe_members();
        }
    }

    /// Sends `content` to the open channel. Returns false (and sets `status`)
    /// if it couldn't be sent.
    pub fn send(&mut self, content: &str) -> bool {
        self.send_reply(content, None)
    }

    /// Sends `content`, optionally as a reply to the message id `reply_to`.
    pub fn send_reply(&mut self, content: &str, reply_to: Option<String>) -> bool {
        let content = content.trim().to_string();
        if content.is_empty() {
            return false;
        }
        let Some(cid) = self.open.clone() else {
            self.status = "Open a channel first.".into();
            return false;
        };
        if content.chars().count() > 2000 {
            self.status = "Message is longer than Discord's 2000 character limit.".into();
            return false;
        }
        self.status = "Sending…".into();
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.send_message(&cid, &content, reply_to.as_deref()).await.map_err(|e| e.to_string());
            tx.send(AppEvent::Sent { content, result });
        });
        true
    }

    /// Sends a sticker to the open channel.
    pub fn send_sticker(&mut self, sticker_id: String) -> bool {
        let Some(cid) = self.open.clone() else {
            self.status = "Open a channel first.".into();
            return false;
        };
        self.status = "Sending sticker…".into();
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.send_sticker(&cid, &sticker_id).await.map_err(|e| e.to_string());
            tx.send(AppEvent::Sent { content: String::new(), result });
        });
        true
    }

    /// Edits one of our own messages in the open channel.
    pub fn edit(&mut self, message_id: String, content: String) {
        let Some(cid) = self.open.clone() else { return };
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            if let Err(e) = http.edit_message(&cid, &message_id, &content).await {
                tx.send(AppEvent::ActionFailed(format!("Edit failed: {e}")));
            }
        });
    }

    pub fn delete(&mut self, channel_id: String, message_id: String) {
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            if let Err(e) = http.delete_message(&channel_id, &message_id).await {
                tx.send(AppEvent::ActionFailed(format!("Delete failed: {e}")));
            }
        });
    }

    /// Toggles our reaction. `emoji` is a unicode emoji, or `name:id` for custom.
    pub fn react(&mut self, channel_id: String, message_id: String, emoji: String, add: bool) {
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            if let Err(e) = http.react(&channel_id, &message_id, &emoji, add).await {
                tx.send(AppEvent::ActionFailed(format!("Reaction failed: {e}")));
            }
        });
    }

    /// Tells Discord we're typing, at most once every 8 seconds.
    pub fn typing(&mut self) {
        if self.last_typing.is_some_and(|t| t.elapsed() < Duration::from_secs(8)) {
            return;
        }
        let Some(cid) = self.open.clone() else { return };
        self.last_typing = Some(Instant::now());
        let http = self.http.clone();
        self.rt.spawn(async move {
            let _ = http.typing(&cid).await;
        });
    }
}
