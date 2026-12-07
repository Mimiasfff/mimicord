//! The UI-independent Discord client: owns the cache, reacts to gateway
//! events and runs REST requests in the background.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::{mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel}, watch};

use crate::bot_form::BotForm;
use crate::http::{FavoriteGif, Http};
use crate::group_dm::{GroupAction, GroupUpdate};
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

struct ButtonContext {
    channel: String,
    message: String,
    application: String,
    interaction_id: Option<String>,
    created: Instant,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct ChannelLink {
    pub guild: Option<String>,
    pub channel: String,
    pub message: Option<String>,
}

pub enum AppEvent {
    LinkedChannel { link: ChannelLink, result: Result<Value, String> },
    LinkedHistory { channel: String, message: String, result: Result<Vec<Message>, String> },
    Dispatch { t: String, d: Value },
    Conn(String),
    Fatal(String),
    History { channel_id: String, older: bool, result: Result<Vec<Message>, String> },
    Sent { channel_id: String, content: String, result: Result<Message, String> },
    Gifs(Result<Vec<FavoriteGif>, String>),
    /// A fetched user profile: the /profile JSON plus the saved note.
    Profile { user_id: String, result: Result<(Value, Option<String>), String> },
    /// A background action (edit, delete, react) failed; show the reason.
    ActionFailed(String),
    PollCreated { channel: String, result: Result<Message, String>, draft: crate::model::PollDraft },
    PollVoted { channel: String, message: String, result: Result<(), String>, snapshot: Option<Message> },
    MessageButton { message_id: String, custom_id: String, error: Option<String> },
    BotFormSubmitted { retry: Option<Box<BotForm>>, error: Option<String> },
    AccountStatusLoaded(String),
    ServerTagChoices(Result<Vec<crate::model::ServerTagChoice>, String>),
    ServerTagChanged(Result<Value, String>),
    GroupChanged(Result<GroupUpdate, String>),
    AccountStatusSaved { revision: u64, status: String, result: Result<(), String> },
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
    /// Channel and text of a message that failed to send.
    pub restore_input: Option<(String, String)>,
    /// Outgoing gateway payloads (status, member list subscriptions).
    cmds: UnboundedSender<Value>,
    presence: watch::Sender<Value>,
    pub bot: bool,
    /// Our own status: "online", "idle", "dnd" or "invisible".
    pub my_status: String,
    status_revision: Arc<std::sync::atomic::AtomicU64>,
    status_write: Arc<tokio::sync::Mutex<()>>,
    /// Our own custom status text (None = cleared).
    pub my_custom_status: Option<String>,
    /// Game / Spotify activities synced from this PC (broadcast in our presence).
    my_activities: Vec<Value>,
    linked_spotify: Option<Value>,
    /// Saved GIFs, once loaded.
    pub gifs: Option<Vec<FavoriteGif>>,
    pub gifs_loading: bool,
    pub gif_error: Option<String>,
    /// When we last told Discord we're typing (rate-limited to ~once/8s).
    last_typing: Option<Instant>,
    /// Notifications raised this frame, drained by the UI.
    pub notifications: Vec<Notification>,
    pub alerts: Vec<Alert>,
    /// True while the app window has focus (suppresses notifications and unread).
    pub focused: bool,
    pending_buttons: HashSet<(String, String)>,
    button_contexts: HashMap<String, ButtonContext>,
    pub bot_form: Option<BotForm>,
    pub resolved_link: Option<ChannelLink>,
    pub failed_message_link: Option<(String, String)>,
    pub server_tag_choices: Option<Result<Vec<crate::model::ServerTagChoice>, String>>,
    pub server_tags_loading: bool,
    pub server_tag_saving: bool,
    pub server_tag_feedback: Option<String>,
    pub group_busy: bool,
    pub poll_create_busy: bool,
    pub failed_poll: Option<(String, crate::model::PollDraft)>,
    poll_votes: HashSet<(String, String)>,
    pub group_feedback: Option<String>,
    pub created_group: Option<String>,
    pub left_group: Option<String>,
}

fn interaction_event_nonce(event: &Value) -> Option<String> {
    event["nonce"].as_str().map(str::to_owned)
        .or_else(|| event["nonce"].as_u64().map(|nonce| nonce.to_string()))
}

fn interaction_nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static PREVIOUS: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let clock = millis.saturating_sub(1_420_070_400_000) << 22;
    let previous = PREVIOUS.fetch_max(clock, Ordering::Relaxed);
    let nonce = if previous < clock { clock } else { PREVIOUS.fetch_add(1, Ordering::Relaxed) + 1 };
    nonce.to_string()
}

fn presence_payload(status: &str, custom: Option<&str>, extra: &[Value]) -> Value {
    // Custom status first (Discord shows it as the status line), then any
    // synced game / Spotify activities.
    let mut activities: Vec<Value> = Vec::new();
    if let Some(text) = custom {
        activities.push(json!({ "type": 4, "name": "Custom Status", "state": text }));
    }
    activities.extend(extra.iter().cloned());
    json!({ "status": status, "since": 0, "activities": activities, "afk": false })
}

impl Client {
    /// Starts the gateway connection on `rt` and returns the client.
    pub fn start(token: String, bot: bool, tx: EventTx, rt: Handle) -> anyhow::Result<Self> {
        let http = Http::new(&token, bot)?;
        let (cmds, cmd_rx) = unbounded_channel();
        let (presence, presence_rx) = watch::channel(presence_payload("online", None, &[]));
        let status_revision = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (startup_status, startup_revision, startup_http, startup_tx) =
            (presence.clone(), status_revision.clone(), http.clone(), tx.clone());
        rt.spawn(async move {
            if !bot
                && let Ok(Ok(Some(status))) = tokio::time::timeout(Duration::from_secs(3), startup_http.read_account_status()).await
                && startup_revision.load(std::sync::atomic::Ordering::Relaxed) == 0
            {
                startup_status.send_replace(presence_payload(&status, None, &[]));
                startup_tx.send(AppEvent::AccountStatusLoaded(status));
            }
            crate::gateway::run(token, bot, startup_tx, cmd_rx, presence_rx).await;
        });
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
            status_revision,
            status_write: Arc::new(tokio::sync::Mutex::new(())),
            my_custom_status: None,
            my_activities: Vec::new(),
            linked_spotify: None,
            gifs: None,
            gifs_loading: false,
            gif_error: None,
            last_typing: None,
            notifications: Vec::new(),
            alerts: Vec::new(),
            focused: true,
            pending_buttons: HashSet::new(),
            button_contexts: HashMap::new(),
            bot_form: None,
            resolved_link: None,
            failed_message_link: None,
            server_tag_choices: None,
            server_tags_loading: false,
            server_tag_saving: false,
            server_tag_feedback: None,
            group_busy: false,
            poll_create_busy: false,
            failed_poll: None,
            poll_votes: HashSet::new(),
            group_feedback: None,
            created_group: None,
            left_group: None,
        })
    }

    /// Gives the server manager access to the current client's REST session and runtime.
    pub fn server_transport(&self) -> (Http, Handle) {
        (self.http.clone(), self.rt.clone())
    }

    /// Sets our online status for everyone else (online / idle / dnd / invisible).
    pub fn set_status(&mut self, status: &str) {
        use std::sync::atomic::Ordering;
        if !crate::http::valid_status(status) { return; }
        self.my_status = status.to_owned();
        self.send_presence();
        if self.bot { return; }

        let revision = self.status_revision.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, serial, http, tx, status) =
            (self.status_revision.clone(), self.status_write.clone(), self.http.clone(), self.tx.clone(), status.to_owned());
        self.status = "Syncing status with Discord…".into();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let _lock = serial.lock().await;
            if latest.load(Ordering::Relaxed) != revision || tx.is_closed() { return; }
            let result = http.write_account_status(&status).await.map_err(|error| error.to_string());
            tx.send(AppEvent::AccountStatusSaved { revision, status, result });
        });
    }

    /// Sets (or clears, with an empty string) our custom status text.
    pub fn fetch_server_tag_choices(&mut self) {
        if self.bot || self.server_tags_loading { return; }
        self.server_tags_loading = true;
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.server_tag_choices().await.map_err(|error| error.to_string());
            tx.send(AppEvent::ServerTagChoices(result));
        });
    }

    pub fn change_server_tag(&mut self, guild: Option<String>) {
        if self.bot || self.server_tag_saving { return; }
        if let Some(guild) = guild.as_deref() {
            let allowed = self.server_tag_choices.as_ref().and_then(|result| result.as_ref().ok())
                .is_some_and(|choices| choices.iter().any(|choice| choice.id == guild));
            if !allowed { return; }
        }
        self.server_tag_saving = true;
        self.server_tag_feedback = None;
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.set_server_identity(guild.as_deref()).await.map_err(|error| error.to_string());
            tx.send(AppEvent::ServerTagChanged(result));
        });
    }

    pub fn change_group(&mut self, action: GroupAction) -> bool {
        if self.bot || self.group_busy { return false; }
        if let Err(error) = self.validate_group_action(&action) {
            self.group_feedback = Some(error.to_owned());
            return false;
        }
        self.group_feedback = None;
        self.group_busy = true;
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.group_dm(action).await.map_err(|error| error.to_string());
            tx.send(AppEvent::GroupChanged(result));
        });
        true
    }

    fn validate_group_action(&self, action: &GroupAction) -> Result<(), &'static str> {
        let me = self.store.my_id().ok_or("Connect to Discord before changing a group.")?;
        if let GroupAction::Create(recipients) = action {
            let unique = recipients.iter().collect::<HashSet<_>>();
            if !(2..=9).contains(&unique.len()) || unique.len() != recipients.len()
                || recipients.iter().any(|id| crate::model::sf(id) == 0 || id == me || !self.store.friends.contains(id))
            {
                return Err("Choose 2 to 9 different friends.");
            }
            return Ok(());
        }
        let group = action.channel().filter(|id| crate::model::sf(id) != 0)
            .and_then(|id| self.store.group_dm(id)).ok_or("That group is no longer available.")?;
        if matches!(action, GroupAction::Leave(_)) { return Ok(()); }
        if group.managed || group.application_id.is_some() {
            return Err("This group is managed by a Discord application.");
        }
        let has_recipient = |user: &str| {
            group.recipient_ids.iter().any(|id| id == user) || group.recipients.iter().any(|entry| entry.id == user)
        };
        match action {
            GroupAction::Rename { name, .. } if name.trim().is_empty()
                || name.chars().count() > 100 || name.chars().any(char::is_control) =>
                Err("Enter a group name with 1 to 100 characters."),
            GroupAction::Add { user, .. } => {
                if crate::model::sf(user) == 0 || user == me || has_recipient(user) || !self.store.friends.contains(user) {
                    return Err("Choose a friend who isn't already in the group.");
                }
                let count = group.recipient_ids.iter().map(String::as_str)
                    .chain(group.recipients.iter().map(|recipient| recipient.id.as_str()))
                    .filter(|id| *id != me).collect::<HashSet<_>>().len();
                if count >= 9 { return Err("This group already has 10 participants."); }
                Ok(())
            }
            GroupAction::Remove { user, .. } if group.owner_id.as_deref() != Some(me)
                || crate::model::sf(user) == 0 || user == me || !has_recipient(user) =>
                Err("Only the group owner can remove another participant."),
            _ => Ok(()),
        }
    }

    fn apply_group_update(&mut self, result: GroupUpdate) -> &'static str {
        match result {
            GroupUpdate::Created(channel) => {
                if channel["type"].as_u64() == Some(u64::from(crate::model::kind::GROUP_DM)) && self.store.upsert_channel(&channel) {
                    self.created_group = channel["id"].as_str().map(str::to_owned);
                    "Group created."
                } else {
                    "Discord did not return a group conversation."
                }
            }
            GroupUpdate::Edited(channel) => {
                self.store.upsert_channel(&channel);
                "Group settings saved."
            }
            GroupUpdate::Recipient { channel, user, added } => {
                let profile = self.store.profiles.get(&user).cloned();
                self.store.update_group_recipient(&channel, &user, profile, added);
                if added { "Friend added to the group." } else { "Participant removed." }
            }
            GroupUpdate::Left(channel) => {
                self.store.remove_channel(&json!({ "id": channel }));
                if self.open.as_deref() == Some(channel.as_str()) { self.open = None; }
                self.left_group = Some(channel);
                "You left the group."
            }
        }
    }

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

    /// Sends our current status + custom status + synced activities (op 3).
    fn send_presence(&mut self) {
        self.presence.send_replace(presence_payload(
            &self.my_status,
            self.my_custom_status.as_deref(),
            &self.my_activities,
        ));
        self.set_own_presence();
    }

    /// Replaces the game/Spotify activities synced from this PC and rebroadcasts
    /// presence. A no-op if nothing changed (avoids spamming the gateway).
    pub fn set_activities(&mut self, activities: Vec<Value>) {
        if self.bot || activities == self.my_activities {
            return;
        }
        self.my_activities = activities;
        self.send_presence();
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
            let mut payload = presence_payload(shown, self.my_custom_status.as_deref(), &self.my_activities);
            if let Some(spotify) = &self.linked_spotify
                && let Some(activities) = payload["activities"].as_array_mut()
            {
                activities.retain(|activity| activity["type"] != 2 || activity["name"] != "Spotify");
                activities.push(spotify.clone());
            }
            self.store.presences.insert(me, crate::model::Presence::from_json(&payload));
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
            tx.send(AppEvent::Sent { channel_id: cid, content, result });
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
            AppEvent::Sent { channel_id, content, result } => {
                match result {
                    Ok(m) => {
                        self.status.clear();
                        self.store.insert_message(m);
                    }
                    Err(e) => {
                        self.status = format!("Send failed: {e}");
                        self.restore_input = Some((channel_id, content));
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
            AppEvent::MessageButton { message_id, custom_id, error } => {
                self.pending_buttons.remove(&(message_id, custom_id));
                if error.is_none() && self.status != "Sending bot action…" {
                    return true;
                }
                self.status = error.map_or_else(
                    || "Sent bot action.".to_owned(),
                    |error| format!("Bot action failed: {error}"),
                );
                true
            }
            AppEvent::BotFormSubmitted { retry, error } => {
                if let Some(form) = retry && self.open.as_deref() == Some(form.channel.as_str()) {
                    self.bot_form = Some(*form);
                }
                self.status = error.map_or_else(
                    || "Sent bot form.".to_owned(),
                    |error| format!("Bot form failed to submit. {error}"),
                );
                true
            }
            AppEvent::LinkedChannel { link, result } => {
                match result {
                    Ok(data) => {
                        let id = data["id"].as_str();
                        let guild = data["guild_id"].as_str().unwrap_or(DM_ID);
                        if id == Some(link.channel.as_str())
                            && link.guild.as_deref().is_none_or(|expected| expected == guild)
                            && self.store.upsert_channel(&data)
                            && self.linked_guild(&link).is_some()
                        {
                            self.resolved_link = Some(link);
                        } else {
                            self.status = "This link does not point to an available chat channel.".into();
                        }
                    }
                    Err(error) => self.status = format!("Could not open linked channel: {error}"),
                }
                true
            }
            AppEvent::LinkedHistory { channel, message, result } => {
                self.loading.remove(&channel);
                match result {
                    Ok(messages) if messages.iter().any(|item| item.id == message) => {
                        self.store.add_history(&channel, messages, false);
                        self.status.clear();
                    }
                    Ok(_) => {
                        self.status = "This linked message is unavailable.".into();
                        self.failed_message_link = Some((channel, message));
                    }
                    Err(error) => {
                        self.status = format!("Could not load the linked message: {error}");
                        self.failed_message_link = Some((channel, message));
                    }
                }
                true
            }
            AppEvent::GroupChanged(result) => {
                self.group_busy = false;
                self.group_feedback = Some(match result {
                    Ok(update) => self.apply_group_update(update).into(),
                    Err(error) => format!("Couldn't update the group: {error}"),
                });
                true
            }
            AppEvent::ServerTagChoices(result) => {
                self.server_tags_loading = false;
                self.server_tag_choices = Some(result);
                true
            }
            AppEvent::ServerTagChanged(result) => {
                self.server_tag_saving = false;
                self.server_tag_feedback = Some(match result {
                    Ok(user) => {
                        self.store.on_current_user_update(&user);
                        "Server tag saved.".into()
                    }
                    Err(error) => format!("Couldn't save server tag: {error}"),
                });
                true
            }
            AppEvent::AccountStatusLoaded(value) => {
                if self.status_revision.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                    self.my_status = value;
                    self.send_presence();
                }
                true
            }
            AppEvent::AccountStatusSaved { revision, status, result } => {
                if self.status_revision.load(std::sync::atomic::Ordering::Relaxed) != revision {
                    return false;
                }
                let label = match status.as_str() {
                    "online" => "Online", "idle" => "Idle", "dnd" => "Do Not Disturb", _ => "Invisible",
                };
                self.status = match result {
                    Ok(()) => format!("{label} saved to your Discord account."),
                    Err(error) => format!("Couldn't save {label} to your Discord account: {error}"),
                };
                true
            }
            AppEvent::PollCreated { channel, result, draft } => {
                self.poll_create_busy = false;
                match result {
                    Ok(poll) => {
                        self.store.insert_message(poll);
                        self.status.clear();
                    }
                    Err(error) => {
                        self.status = format!("Couldn't create poll: {error}");
                        self.failed_poll = Some((channel, draft));
                    }
                }
                true
            }
            AppEvent::PollVoted { channel, message, result, snapshot } => {
                self.poll_votes.remove(&(channel, message));
                match result {
                    Ok(()) => {
                        if let Some(snapshot) = snapshot { self.store.insert_message(snapshot); }
                        self.status = "Vote saved.".into();
                    }
                    Err(error) => self.status = format!("Couldn't vote: {error}"),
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
            return if dm.kind == crate::model::kind::GROUP_DM {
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
                self.button_contexts.clear();
                self.bot_form = None;
                let name = self.store.me.as_ref().map(|u| u.display().to_string()).unwrap_or_default();
                self.status = format!("Logged in as {name}");
                if let Some(c) = self.open.clone() {
                    self.fetch_history(&c, false);
                }
                self.set_own_presence();
                self.subscribe_members();
                true
            }
            "SESSIONS_REPLACE" => {
                self.linked_spotify = d.as_array().into_iter().flatten()
                    .flat_map(|session| session["activities"].as_array().into_iter().flatten())
                    .find(|activity| activity["type"] == 2 && activity["name"] == "Spotify"
                        && activity["sync_id"].as_str().is_some_and(|id| !id.is_empty()))
                    .cloned();
                self.set_own_presence();
                true
            }
            "INTERACTION_CREATE" => {
                if let Some(nonce) = interaction_event_nonce(&d)
                    && let Some(context) = self.button_contexts.get_mut(&nonce)
                {
                    context.interaction_id = d["id"].as_str().map(str::to_owned);
                }
                false
            }
            "INTERACTION_MODAL_CREATE" | "INTERACTION_IFRAME_MODAL_CREATE" => {
                self.receive_bot_form(&d, t == "INTERACTION_IFRAME_MODAL_CREATE")
            }
            "INTERACTION_FAILURE" => {
                if self.match_interaction(&d).is_none() {
                    return false;
                }
                self.status = "The bot could not complete this action. Use Open message in Discord to retry there.".into();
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
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => self.store.upsert_channel(&d),
            "CHANNEL_RECIPIENT_ADD" | "CHANNEL_RECIPIENT_REMOVE" => {
                let Some(channel) = d["channel_id"].as_str() else { return false };
                let Some(user) = d["user"]["id"].as_str().or_else(|| d["user_id"].as_str()) else { return false };
                let profile = serde_json::from_value(d["user"].clone()).ok();
                self.store.update_group_recipient(channel, user, profile, t == "CHANNEL_RECIPIENT_ADD")
            }
            "THREAD_DELETE" => self.store.remove_channel(&d),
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
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_REMOVE" => {
                self.store.on_poll_vote(&d, t == "MESSAGE_POLL_VOTE_ADD")
            }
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

    pub fn linked_guild(&self, link: &ChannelLink) -> Option<&str> {
        self.store.guilds.iter().find(|guild| {
            link.guild.as_deref().is_none_or(|expected| expected == guild.id)
                && guild.channels.iter().any(|channel| channel.id == link.channel && !channel.is_obfuscated())
        }).map(|guild| guild.id.as_str())
    }

    pub fn fetch_linked_channel(&mut self, link: ChannelLink) {
        if crate::model::sf(&link.channel) == 0 { return; }
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status = "Opening linked channel…".into();
        self.rt.spawn(async move {
            let result = http.linked_channel(&link.channel).await.map_err(|error| error.to_string());
            tx.send(AppEvent::LinkedChannel { link, result });
        });
    }

    pub fn fetch_linked_message(&mut self, channel: String, message: String) {
        if crate::model::sf(&channel) == 0 || crate::model::sf(&message) == 0
            || !self.loading.insert(channel.clone()) { return; }
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status = "Finding linked message…".into();
        self.rt.spawn(async move {
            let result = http.messages_around(&channel, &message).await.map_err(|error| error.to_string());
            tx.send(AppEvent::LinkedHistory { channel, message, result });
        });
    }

    pub fn fetch_older(&mut self) {
        if let Some(c) = self.open.clone() {
            self.fetch_history(&c, true);
        }
    }

    pub fn open_channel(&mut self, id: &str) {
        if self.open.as_deref() != Some(id) {
            self.bot_form = None;
        }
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
            tx.send(AppEvent::Sent { channel_id: cid, content, result });
        });
        true
    }

    /// Sends a sticker to the open channel.
    pub fn create_poll(&mut self, channel: String, draft: crate::model::PollDraft) -> bool {
        if self.poll_create_busy || self.open.as_deref() != Some(&channel) || crate::model::sf(&channel) == 0
            || draft.payload().is_none()
        { return false; }
        self.poll_create_busy = true;
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.create_poll(&channel, &draft).await.map_err(|error| error.to_string());
            tx.send(AppEvent::PollCreated { channel, result, draft });
        });
        true
    }

    pub fn vote_poll(&mut self, channel: String, message: String, answers: Vec<u32>) {
        if self.bot || self.open.as_deref() != Some(&channel)
            || [channel.as_str(), message.as_str()].into_iter().any(|id| crate::model::sf(id) == 0)
            || !self.store.messages.get(&channel).and_then(|messages| messages.iter().find(|entry| entry.id == message))
                .and_then(|entry| entry.poll.as_ref()).is_some_and(|poll| poll.accepts_votes(&answers))
            || !self.poll_votes.insert((channel.clone(), message.clone()))
        { return; }
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.vote_poll(&channel, &message, &answers).await.map_err(|error| error.to_string());
            let snapshot = if result.is_ok() { http.messages_around(&channel, &message).await.ok()
                .and_then(|messages| messages.into_iter().find(|entry| entry.id == message)) } else { None };
            tx.send(AppEvent::PollVoted { channel, message, result, snapshot });
        });
    }

    pub fn send_sticker(&mut self, sticker_id: String) -> bool {
        let Some(cid) = self.open.clone() else {
            self.status = "Open a channel first.".into();
            return false;
        };
        self.status = "Sending sticker…".into();
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let result = http.send_sticker(&cid, &sticker_id).await.map_err(|e| e.to_string());
            tx.send(AppEvent::Sent { channel_id: cid, content: String::new(), result });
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

    /// Sends an enabled action button belonging to a message currently open in the client.
    pub fn press_message_button(&mut self, channel_id: &str, message_id: &str, custom_id: &str) {
        self.use_message_component(channel_id, message_id, 2, custom_id, Vec::new());
    }

    pub fn use_message_component(&mut self, channel_id: &str, message_id: &str, kind: u8, custom_id: &str, values: Vec<String>) {
        if self.bot {
            self.status = "Sign in with a personal account to use message actions.".into();
            return;
        }
        let Some(session) = self.store.session_id.as_deref().filter(|_| !self.bot && self.is_connected()) else {
            self.status = "Reconnect to Discord before using bot actions.".into();
            return;
        };
        if self.open.as_deref() != Some(channel_id) {
            return;
        }
        let Some(message) = self.store.messages.get(channel_id)
            .and_then(|messages| messages.iter().find(|message| message.id == message_id))
                        .filter(|message| message.action_component(kind, custom_id)
                .is_some_and(|component| component.accepts_values(&values)))
        else {
            self.status = "This bot action is no longer available.".into();
            return;
        };
        let Some(application) = message.button_application_id() else {
            self.status = "Discord did not include an application or author for this action.".into();
            return;
        };
        let active = (message_id.to_owned(), custom_id.to_owned());
        if !self.pending_buttons.insert(active.clone()) {
            return;
        }
        let guild = message.guild_id.as_deref().or_else(|| self.store.guilds.iter().find(|guild| {
            guild.id != DM_ID && guild.channels.iter().any(|channel| channel.id == channel_id)
        }).map(|guild| guild.id.as_str()));
        self.button_contexts.retain(|_, context| context.created.elapsed() < Duration::from_secs(120));
        if self.button_contexts.len() >= 64
            && let Some(oldest) = self.button_contexts.iter().min_by_key(|(_, context)| context.created)
                .map(|(nonce, _)| nonce.clone())
        {
            self.button_contexts.remove(&oldest);
        }
        let nonce = interaction_nonce();
        self.button_contexts.insert(nonce.clone(), ButtonContext {
            channel: channel_id.to_owned(),
            message: message_id.to_owned(),
            application: application.to_owned(),
            interaction_id: None,
            created: Instant::now(),
        });
        let mut payload = json!({
            "type": 3,
            "application_id": application,
            "channel_id": channel_id,
            "message_id": message_id,
            "message_flags": message.flags,
            "session_id": session,
            "nonce": nonce,
            "data": { "component_type": kind, "custom_id": custom_id }
        });
        if kind != 2 {
            payload["data"]["values"] = json!(values);
        }
        if let Some(guild) = guild {
            payload["guild_id"] = json!(guild);
        }
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status = "Sending bot action…".into();
        self.rt.spawn(async move {
            let error = http.send_interaction(&payload).await.err().map(|error| error.to_string());
            tx.send(AppEvent::MessageButton { message_id: active.0, custom_id: active.1, error });
        });
    }

    fn match_interaction(&self, event: &Value) -> Option<&ButtonContext> {
        interaction_event_nonce(event).and_then(|nonce| self.button_contexts.get(&nonce))
            .or_else(|| {
                let id = event["id"].as_str()?;
                self.button_contexts.values().find(|context| context.interaction_id.as_deref() == Some(id))
            })
            .filter(|context| context.created.elapsed() < Duration::from_secs(120))
    }

    fn receive_bot_form(&mut self, event: &Value, web_form: bool) -> bool {
        let Some(context) = self.match_interaction(event) else { return false };
        if self.open.as_deref() != Some(context.channel.as_str())
            || event["application"]["id"].as_str() != Some(context.application.as_str())
        {
            return false;
        }
        let form = (!web_form).then(|| {
            BotForm::from_event(event, &context.channel, &context.application, &context.message)
        }).flatten();
        if form.is_none() {
            self.status = "This bot form needs Discord. Use Open message in Discord on the original message.".into();
        }
        self.bot_form = form;
        true
    }

    pub fn submit_bot_form(&mut self) {
        let Some(session) = self.store.session_id.as_deref().filter(|_| self.is_connected()) else {
            self.status = "Reconnect to Discord before submitting the form.".into();
            return;
        };
        if !self.bot_form.as_ref().is_some_and(BotForm::is_valid) {
            return;
        }
        let form = Box::new(self.bot_form.take().expect("validated above"));
        let mut payload = json!({
            "type": 5,
            "application_id": form.application,
            "channel_id": form.channel,
            "session_id": session,
            "nonce": interaction_nonce(),
            "data": form.response(),
        });
        if let Some(guild) = self.store.guilds.iter().find(|guild| {
            guild.id != DM_ID && guild.channels.iter().any(|channel| channel.id == form.channel)
        }) {
            payload["guild_id"] = json!(guild.id);
        }
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status = "Submitting bot form…".into();
        self.rt.spawn(async move {
            let error = http.send_interaction(&payload).await.err().map(|error| error.to_string());
            let retry = error.as_ref().map(|_| form);
            tx.send(AppEvent::BotFormSubmitted { retry, error });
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

#[cfg(test)]
mod interaction_tests {
    use super::*;

    #[test]
    fn ticket_created_as_a_private_thread_can_be_resolved_from_a_link() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (tx, _rx) = channel(None);
        let mut client = Client::start("test-token".into(), false, tx, runtime.handle().clone()).unwrap();
        client.store.on_ready(&json!({"guilds":[{"id":"100","name":"Support","channels":[]}]}));
        let link = ChannelLink { guild: Some("100".into()), channel: "304".into(), message: None };
        assert!(client.linked_guild(&link).is_none());
        client.on_event(AppEvent::LinkedChannel {
            link: link.clone(),
            result: Ok(json!({"id":"304","guild_id":"100","type":12,"name":"ticket-304"})),
        });
        assert_eq!(client.linked_guild(&link), Some("100"));
        assert!(client.resolved_link.take().is_some_and(|target| target == link));
    }

    #[test]
    fn only_a_form_from_the_clicked_app_in_the_current_channel_opens() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (tx, _) = channel(None);
        // The test drives gateway events directly without polling the runtime.
        let mut client = Client::start("test-token".into(), false, tx, runtime.handle().clone()).unwrap();
        client.conn = "Connected".into();
        client.store.on_ready(&json!({
            "session_id":"session",
            "user":{"id":"100","username":"Tester"},
            "private_channels":[{"id":"200","type":1,"recipients":[{"id":"300","username":"Bot"}]}]
        }));
        client.open = Some("200".into());
        let message = serde_json::from_value(json!({
            "id":"400","channel_id":"200","author":{"id":"300","bot":true},
            "components":[{"type":1,"components":[{"type":2,"style":1,"custom_id":"start"}]}]
        })).unwrap();
        client.store.add_history("200", vec![message], false);

        let mut form = json!({
            "id":"500","application":{"id":"300"},"title":"Test form","custom_id":"form",
            "components":[{"type":18,"label":"Name","component":{"type":4,"custom_id":"name"}}]
        });
        assert!(!client.on_dispatch("INTERACTION_MODAL_CREATE", form.clone()));
        client.press_message_button("200", "400", "start");
        let nonce = client.button_contexts.keys().next().unwrap().to_owned();
        client.on_dispatch("INTERACTION_CREATE", json!({"id":"500", "nonce":nonce}));
        form["application"]["id"] = json!("999");
        assert!(!client.on_dispatch("INTERACTION_MODAL_CREATE", form.clone()));
        form["application"]["id"] = json!("300");
        assert!(client.on_dispatch("INTERACTION_MODAL_CREATE", form));
        let current = client.bot_form.as_ref().unwrap();
        assert_eq!(current.title, "Test form");
        assert_eq!(current.channel, "200");
        assert_eq!(current.message, "400");
    }
}