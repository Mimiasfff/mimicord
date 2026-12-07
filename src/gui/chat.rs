//! The main chat screen: server rail, channel sidebar, messages, composer,
//! member list, GIF picker, status menu and the settings window.

use std::{borrow::Cow, collections::{HashMap, HashSet}};
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::mpsc;

use chrono::{DateTime, Local, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, KeyboardShortcut, Label, LayerId,
    Layout, Margin, Modifiers, Order, Painter, Pos2, Rect, Response, RichText, ScrollArea, Sense, Shadow, Shape, Stroke,
    TextEdit, TextStyle, Ui, pos2,
    vec2,
};
use mimicord::client::{AppEvent, ChannelLink, Client, MAX_UPLOAD, Upload};
use mimicord::format::boost_announcement;
use mimicord::model::{Message, Presence, sf};
use mimicord::store::{DM_ID, ListItem, Store};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::images::Images;
use crate::keybinds::{self, Action as KeyAction};
use crate::media::{self, Look, paint_status};
use crate::{paste, sound};
use mimicord::client::Source;
use crate::account_controls::{AccountControls, server_tag};
use crate::settings::{MessageLayout, Settings, settings_ui};
use crate::theme::{self, LOGO_URI, mix, semibold};

/// Consecutive messages from the same author within this many seconds are
/// shown as one group (one avatar + name).
const GROUP_SECS: i64 = 7 * 60;
const ANIM: f32 = 0.075;
const MAX_FILES: usize = 10;
const CHANNEL_HISTORY_LIMIT: usize = 100;

#[derive(Default)]
struct ChannelDraft {
    text: String,
    attachments: Vec<(Upload, u64)>,
    reply: Option<(String, String)>,
}

#[derive(Clone, PartialEq, Eq)]
struct ChannelVisit {
    guild: Option<String>,
    channel: String,
}

fn consume_plain_enter(ui: &Ui, focused: bool) -> bool {
    if !focused {
        return false;
    }
    ui.input_mut(|input| {
        let mut send = false;
        input.events.retain(|event| {
            if let egui::Event::Key { key: Key::Enter, pressed: true, modifiers, repeat, .. } = event
                && modifiers.is_none()
            {
                send |= !repeat;
                return false;
            }
            true
        });
        send
    })
}

pub struct Chat {
    pub client: Client,
    rx: UnboundedReceiver<AppEvent>,
    /// Selected server id (`DM_ID` for direct messages).
    guild: Option<String>,
    last_channels: HashMap<String, String>,
    channel_history: Vec<ChannelVisit>,
    history_index: Option<usize>,
    following_link: Option<ChannelLink>,
    jump_to_message: Option<(String, bool)>,
    component_menu: Option<ComponentMenu>,
    account_controls: AccountControls,
    my_boosts: crate::boost_ui::MyBoosts,
    spotify: crate::activity::SpotifyConnection,
    rich_presence: crate::rich_presence::Editor,
    server_manager: crate::server_manager::ServerManager,
    drafts: HashMap<String, ChannelDraft>,
    new_folder: Option<(String, String)>,
    friends_open: bool,
    friend_search: String,
    collapsed_categories: HashSet<String>,
    auto_scroll: Option<(String, Pos2)>,
    history_anchor: Option<HistoryAnchor>,
    hovered_message: Option<String>,
    input: String,
    scroll_to_bottom: bool,
    scroll_page: f32,
    focus_input: bool,
    focus_edit: bool,
    settings_open: bool,
    call_lab_requested: bool,
    /// Files waiting to be sent with the next message.
    pending: Vec<(Upload, u64)>,
    poll_composer: Option<crate::poll::Composer>,
    pick_rx: Option<mpsc::Receiver<Vec<PathBuf>>>,
    gif_open: bool,
    gif_search: String,
    gif_button: Rect,
    sticker_open: bool,
    sticker_search: String,
    sticker_button: Rect,
    composer_rect: Rect,
    status_menu: bool,
    /// Draft text for the custom-status editor in the status menu.
    status_draft: String,
    /// Full-size image overlay (the clicked image URL), Discord-style.
    lightbox: Option<String>,
    logout: bool,
    /// Message we're replying to: (id, author name).
    replying: Option<(String, String)>,
    /// Message we're editing: (id, draft text).
    editing: Option<(String, String)>,
    /// An empty target opens the composer picker. None means closed.
    emoji_for: Option<String>,
    emoji_anchor: Rect,
    emoji_search: String,
    emoji_focus: bool,
    /// Quick switcher (Ctrl+K).
    switcher_open: bool,
    switcher_query: String,
    switcher_sel: usize,
}

#[derive(Clone, Default)]
struct PressedMessageButton {
    channel: String,
    message: String,
    component: Option<mimicord::model::MessageComponent>,
}

struct ComponentMenu {
    request: PressedMessageButton,
    options: Vec<mimicord::model::ComponentOption>,
    selected: Vec<String>,
    search: String,
}

fn message_button_id() -> egui::Id {
    egui::Id::NULL.with("message_button")
}


struct HistoryAnchor {
    channel: String,
    oldest: String,
    message: String,
    from_viewport_top: f32,
}

impl HistoryAnchor {
    fn needs_restore(&self, channel: &str, oldest: &str) -> bool {
        let oldest = sf(oldest);
        self.channel == channel && oldest != 0 && oldest < sf(&self.oldest)
    }
}

/// A target for a jump in the quick switcher.
struct JumpTarget {
    guild: String,
    channel: String,
    label: String,
    is_dm: bool,
}

/// An action chosen on a message row, applied after the message list is drawn
/// (so it doesn't clash with the borrow of the store during drawing).
enum RowAction {
    React { message_id: String, emoji: String, add: bool },
    Reply { message_id: String, author: String },
    Edit { message_id: String, content: String },
    Delete { message_id: String },
    Moderate { guild: String, target: crate::server_manager::Target },
    OpenEmoji { message_id: String, anchor: Rect },
    StartEdit { message_id: String, content: String },
}

/// What the upload button's left-click or right-click menu chose.
enum UploadMenu {
    AnyFile,
    Media,
    Gif,
    Sticker,
    Poll,
}

struct ChannelRow {
    id: String,
    voice: bool,
    stage: bool,
    voice_users: Vec<String>,
    label: String,
    unread: bool,
    mention: bool,
    open: bool,
    /// For DMs: whose avatar to show.
    dm_user: Option<(String, Option<String>)>,
    presence: Option<Presence>,
    group_icon: Option<String>,
    category: Option<(String, String)>,
    sound_key: Option<String>,
}

impl Chat {
    pub fn new(client: Client, rx: UnboundedReceiver<AppEvent>) -> Self {
        Self {
            client,
            rx,
            guild: None,
            last_channels: HashMap::new(),
            channel_history: Vec::new(),
            history_index: None,
            following_link: None,
            jump_to_message: None,
            component_menu: None,
            account_controls: AccountControls::default(),
            my_boosts: crate::boost_ui::MyBoosts::default(),
            spotify: crate::activity::SpotifyConnection::default(),
            rich_presence: crate::rich_presence::Editor::default(),
            server_manager: crate::server_manager::ServerManager::default(),
            drafts: HashMap::new(),
            new_folder: None,
            friends_open: false,
            friend_search: String::new(),
            collapsed_categories: HashSet::new(),
            auto_scroll: None,
            history_anchor: None,
            hovered_message: None,
            input: String::new(),
            scroll_to_bottom: false,
            scroll_page: 0.0,
            focus_input: false,
            focus_edit: false,
            settings_open: false,
            call_lab_requested: false,
            pending: Vec::new(),
            poll_composer: None,
            pick_rx: None,
            gif_open: false,
            gif_search: String::new(),
            gif_button: Rect::NOTHING,
            sticker_open: false,
            sticker_search: String::new(),
            sticker_button: Rect::NOTHING,
            composer_rect: Rect::NOTHING,
            status_menu: false,
            status_draft: String::new(),
            lightbox: None,
            logout: false,
            replying: None,
            editing: None,
            emoji_for: None,
            emoji_anchor: Rect::NOTHING,
            emoji_search: String::new(),
            emoji_focus: false,
            switcher_open: false,
            switcher_query: String::new(),
            switcher_sel: 0,
        }
    }

    pub fn call_lab_requested(&mut self) -> bool {
        std::mem::take(&mut self.call_lab_requested)
    }

    #[cfg(windows)]
    pub fn call_lab_obscured(&self) -> bool {
        self.settings_open || self.switcher_open || self.friends_open || self.new_folder.is_some()
            || self.account_controls.is_open() || self.gif_open || self.sticker_open || self.emoji_for.is_some() || self.status_menu || self.lightbox.is_some()
    }

    pub fn logout_requested(&mut self) -> bool {
        std::mem::take(&mut self.logout)
    }

    /// Applies everything that arrived from the network since the last frame.
    pub fn pump(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.client.on_event(ev);
            if let Some((channel, text)) = self.client.restore_input.take()
                && !text.is_empty()
            {
                let draft = if self.client.open.as_deref() == Some(channel.as_str()) {
                    &mut self.input
                } else {
                    &mut self.drafts.entry(channel).or_default().text
                };
                if draft.is_empty() {
                    *draft = text;
                } else {
                    draft.push('\n');
                    draft.push_str(&text);
                }
            }
        }
        if let Some(group) = self.client.created_group.take() {
            self.account_controls.close_group();
            self.guild = Some(DM_ID.to_owned());
            self.open_channel(&group);
        }
        if let Some(group) = self.client.left_group.take() {
            self.account_controls.close_group();
            self.drafts.remove(&group);
            if self.client.open.is_none() {
                self.input.clear();
                self.pending.clear();
                self.replying = None;
                self.editing = None;
            }
        }
        if let Some(link) = self.client.resolved_link.take()
            && self.following_link.as_ref() == Some(&link)
        {
            self.follow_channel_link(link);
        }
        self.update_message_jump();
        if let Some(rx) = &self.pick_rx
            && let Ok(files) = rx.try_recv()
        {
            self.pick_rx = None;
            self.add_files(files);
        }
        let guilds = &self.client.store.guilds;
        let valid = self.guild.as_ref().is_some_and(|g| guilds.iter().any(|x| &x.id == g));
        if !valid {
            self.guild = guilds.first().map(|g| g.id.clone());
        }
    }

    fn add_files(&mut self, files: Vec<PathBuf>) {
        for path in files {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !path.is_file() {
                continue;
            }
            if size > MAX_UPLOAD {
                self.client.status = format!("{name} is over Discord's 10 MB upload limit.");
                continue;
            }
            if self.pending.len() >= MAX_FILES {
                self.client.status = format!("You can attach up to {MAX_FILES} files per message.");
                break;
            }
            if !self.pending.iter().any(|(file, _)| matches!(file, Upload::File(existing) if existing == &path)) {
                self.pending.push((Upload::File(path), size));
            }
        }
        self.focus_input = true;
    }

    /// Attach clipboard images or copied file lists; preserve plain text paste.
    fn take_pasted_files(&mut self, ctx: &egui::Context) {
        let mut files = Vec::new();
        let mut images = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| match event {
                egui::Event::PasteImage(image) => {
                    images.push(image.clone());
                    false
                }
                egui::Event::Paste(text) => {
                    if let Some(copied) = paste::copied_files(text) {
                        files.extend(copied);
                        false
                    } else {
                        true
                    }
                }
                _ => true,
            });
        });
        if !files.is_empty() {
            self.add_files(files);
        }
        for image in images {
            self.attach_clipboard_image(&image);
        }
    }

    fn attach_clipboard_image(&mut self, image: &egui::ColorImage) {
        if self.pending.len() >= MAX_FILES {
            self.client.status = format!("You can attach up to {MAX_FILES} files per message.");
            return;
        }
        let [width, height] = image.resolution();
        if image.pixels().is_empty() || image.pixels().len() > 24_000_000 {
            self.client.status = "Clipboard image is empty or too large.".into();
            return;
        }
        let pixels: Vec<u8> = image.pixels().iter().flat_map(|pixel| pixel.to_srgba_unmultiplied()).collect();
        let mut bytes = Vec::new();
        use image::ImageEncoder as _;
        let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        if encoder.write_image(&pixels, width as u32, height as u32, image::ExtendedColorType::Rgba8).is_err() {
            self.client.status = "Could not read the clipboard image.".into();
        } else if bytes.len() as u64 > MAX_UPLOAD {
            self.client.status = "Clipboard image is over Discord's 10 MB upload limit.".into();
        } else {
            let size = bytes.len() as u64;
            self.pending.push((Upload::ClipboardImage(bytes), size));
        }
    }

    /// Opens the OS file picker. `media_only` filters to images and videos.
    fn open_file_picker(&mut self, ctx: &egui::Context, media_only: bool) {
        if self.pick_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Upload to Discord");
            if media_only {
                dialog = dialog
                    .add_filter("Images & video", &["png", "jpg", "jpeg", "gif", "webp", "mp4", "mov", "webm", "mkv"])
                    .add_filter("All files", &["*"]);
            }
            let files = dialog.pick_files().unwrap_or_default();
            let _ = tx.send(files);
            ctx.request_repaint();
        });
        self.pick_rx = Some(rx);
    }

    fn in_server_channel(&self) -> bool {
        self.client.store.member_list.is_some()
    }

    pub fn ui(&mut self, ui: &mut Ui, settings: &mut Settings, images: &mut Images) {
        images.set_audio_channel(self.client.open.as_deref());
        let p = theme::p();
        ui.painter().rect_filled(ui.max_rect(), 0, p.rail);
        let look = Look { images: settings.load_images, animate: settings.load_images && settings.animate_gifs };

        // Files dragged onto the window.
        let dropped: Vec<PathBuf> =
            ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && self.client.open.is_some() {
            self.add_files(dropped);
        }
        if !self.settings_open && ui.input(|i| i.key_pressed(Key::Escape) && i.modifiers == Modifiers::NONE) {
            if self.lightbox.is_some() {
                self.lightbox = None;
            } else if self.switcher_open {
                self.switcher_open = false;
            } else if self.emoji_for.is_some() {
                self.emoji_for = None;
            } else if self.gif_open || self.sticker_open || self.status_menu {
                self.gif_open = false;
                self.sticker_open = false;
                self.status_menu = false;
            } else if self.editing.is_some() {
                self.editing = None;
            } else if self.replying.is_some() {
                self.replying = None;
            }
        }
        if self.client.bot_form.is_none() && self.component_menu.is_none() && !self.account_controls.is_open() && !self.server_manager.is_open() && self.poll_composer.is_none() {
            self.handle_shortcuts(ui, settings);
        }
        if self.client.bot_form.is_none() && self.component_menu.is_none() && !self.account_controls.is_open() && !self.server_manager.is_open() && self.poll_composer.is_none() && !self.settings_open && !self.switcher_open && !self.friends_open
            && self.new_folder.is_none() && self.lightbox.is_none()
        {
            let direction = ui.input(|i| {
                if i.pointer.button_pressed(egui::PointerButton::Extra1) {
                    Some(false)
                } else if i.pointer.button_pressed(egui::PointerButton::Extra2) {
                    Some(true)
                } else {
                    None
                }
            });
            if let Some(forward) = direction {
                self.navigate_history(forward);
            }
        }

        if let Some(guild) = self.guild.as_deref().filter(|id| *id != DM_ID) {
            self.server_manager.ensure_access(ui.ctx(), &self.client, guild);
        }

        let sidebar_limit = (ui.available_width() * 0.38).clamp(180.0, 380.0);
        egui::Panel::left("servers")
            .exact_size(64.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new())
            .show(ui, |ui| self.server_rail(ui, settings, images));
        egui::Panel::left("channels")
            .default_size(236.0_f32.min(sidebar_limit))
            .size_range(180.0..=sidebar_limit)
            .show_separator_line(false)
            .frame(card_frame().outer_margin(Margin { left: 0, right: 6, top: 10, bottom: 10 }))
            .show(ui, |ui| self.sidebar(ui, settings, images));
        let members = settings.show_members && self.in_server_channel() && members_fit(ui);
        if members {
            egui::Panel::right("members")
                .exact_size(210.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(card_frame().outer_margin(Margin { left: 6, right: 10, top: 10, bottom: 10 }))
                .show(ui, |ui| self.members_panel(ui, settings, images));
        }
        let right = if members { 0 } else { 10 };
        egui::CentralPanel::default()
            .frame(
                card_frame().fill(p.bg).outer_margin(Margin { left: 0, right, top: 10, bottom: 10 }),
            )
            .show(ui, |ui| self.main_area(ui, settings, images, look));

        if self.gif_open {
            self.gif_picker(ui, images, look);
        }
        if self.sticker_open {
            self.sticker_picker(ui, images);
        }
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) && self.client.open.is_some() {
            let painter = ui.ctx().layer_painter(LayerId::new(Order::Foreground, ui.make_persistent_id("drop")));
            let r = ui.ctx().content_rect();
            painter.rect_filled(r, 0, Color32::from_black_alpha(150));
            let card = Rect::from_center_size(r.center(), vec2(360.0, 160.0));
            painter.rect_filled(card, 18, p.accent);
            painter.text(card.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "Drop to upload", FontId::new(22.0, semibold()), Color32::WHITE);
            painter.text(card.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Up to 10 files, 10 MB each", FontId::proportional(13.0), Color32::WHITE);
        }

        if self.settings_open {
            let account = match &self.client.store.me {
                Some(u) => format!("{} (@{})", u.display(), u.username),
                None => "Not signed in yet".into(),
            };
            let max_h = ui.ctx().content_rect().height() * 0.78;
            let resp = egui::Modal::new(ui.make_persistent_id("settings_modal"))
                .backdrop_color(Color32::from_black_alpha(if p.light { 75 } else { 110 }))
                .frame(
                    Frame::new()
                        .fill(p.glass_surface())
                        .corner_radius(22)
                        .inner_margin(20)
                        .stroke(Stroke::new(1.0, p.glass_border()))
                        .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(140) }),
                )
                .show(ui.ctx(), |ui| {
                    let sheen = ui.painter().add(Shape::Noop);
                    let logout = settings_ui(ui, settings, &account, max_h, &self.client, &mut self.my_boosts, &mut self.spotify, &mut self.rich_presence);
                    ui.add_space(16.0);
                    let done = crate::settings::action_row(ui, |ui| {
                            let done = egui::Button::new(RichText::new("Done").family(semibold()).color(p.accent_ink()))
                                .fill(p.accent)
                                .corner_radius(10)
                                .min_size(vec2(96.0, 38.0));
                            ui.add(done).clicked()
                        })
                        .inner;
                    let rect = ui.min_rect();
                    ui.painter().set(sheen, settings_sheen(rect, p));
                    (done, logout)
                });
            let (done, logout) = resp.inner;
            if logout {
                self.logout = true;
                self.settings_open = false;
            } else if done || resp.should_close() {
                self.settings_open = false;
            }
        }

        if self.emoji_for.is_some() {
            self.emoji_picker(ui, images);
        }
        if self.switcher_open {
            self.quick_switcher(ui, images);
        }

        // A profile popup may have stashed a fetch/save-note action.
        match crate::profile::take_pending(ui.ctx()) {
            Some(crate::profile::ProfileAction::Fetch(id)) => self.client.fetch_profile(&id),
            Some(crate::profile::ProfileAction::SaveNote(id, text)) => self.client.save_note(&id, &text),
            None => {}
        }

        if let Some(button) = ui.data_mut(|data| {
            data.remove_temp::<PressedMessageButton>(message_button_id())
        }) && let Some(component) = button.component.as_ref()
        {
            if component.kind == 2 {
                if let Some(id) = component.action_id() {
                    self.client.press_message_button(&button.channel, &button.message, id);
                }
            } else {
                let options = component_choices(&self.client.store, &button.channel, component);
                let selected = options.iter().filter(|option| option.default)
                    .take(component.selection_limits().1).map(|option| option.value.clone()).collect();
                self.component_menu = Some(ComponentMenu { request: button, options, selected, search: String::new() });
            }
        }
        if let Some(link) = media::take_channel_link(ui.ctx()) {
            self.follow_channel_link(link);
        }
        self.show_component_menu(ui);
        self.show_bot_form(ui);
        if let Some(vote) = crate::poll::take_vote(ui.ctx()) {
            self.client.vote_poll(vote.channel, vote.message, vote.answers);
        }
        if let Some((channel, draft)) = self.client.failed_poll.take()
            && self.client.open.as_deref() == Some(&channel)
        {
            self.poll_composer = Some(crate::poll::Composer { channel, draft });
        }
        if let Some(poll) = &mut self.poll_composer {
            let (post, close) = poll.show(ui.ctx());
            if close || (post && self.client.create_poll(poll.channel.clone(), poll.draft.clone())) {
                self.poll_composer = None;
            }
        }
        self.account_controls.show(ui.ctx(), &mut self.client);
        self.server_manager.show(ui.ctx(), &mut self.client, images);

        // A clicked image opens the in-app lightbox.
        if let Some(url) = crate::media::take_lightbox(ui.ctx()) {
            self.lightbox = Some(url);
        }
        if let Some(url) = self.lightbox.clone() {
            self.image_lightbox(ui, images, &url);
        }
    }


    fn follow_channel_link(&mut self, link: ChannelLink) {
        if let Some(guild) = self.client.linked_guild(&link).map(str::to_owned) {
            self.guild = Some(guild);
            self.open_channel(&link.channel);
            if let Some(message) = link.message {
                self.scroll_to_bottom = false;
                self.jump_to_message = Some((message, false));
                self.update_message_jump();
            }
        } else {
            self.following_link = Some(link.clone());
            self.client.fetch_linked_channel(link);
        }
    }

    fn update_message_jump(&mut self) {
        let Some(channel) = self.client.open.as_deref() else { return };
        if let Some((failed_channel, failed_message)) = self.client.failed_message_link.take()
            && failed_channel == channel
            && self.jump_to_message.as_ref().is_some_and(|(message, _)| *message == failed_message)
        {
            self.jump_to_message = None;
        }
        if let Some((message, requested)) = self.jump_to_message.as_mut()
            && !*requested
            && !self.client.loading.contains(channel)
            && !self.client.store.messages.get(channel).is_some_and(|items| items.iter().any(|item| item.id == *message))
        {
            *requested = true;
            self.client.fetch_linked_message(channel.to_owned(), message.clone());
        }
    }

    fn show_component_menu(&mut self, ui: &mut Ui) {
        let Some(menu) = self.component_menu.as_mut() else { return };
        let Some(component) = menu.request.component.as_ref() else { return };
        let Some(custom_id) = component.action_id() else { return };
        if self.client.open.as_deref() != Some(menu.request.channel.as_str()) {
            self.component_menu = None;
            return;
        }
        let (min, max) = component.selection_limits();
        let mut submitted = false;
        let mut cancelled = false;
        let response = egui::Modal::new(egui::Id::unique(("message_select", &menu.request.message, custom_id))).show(ui.ctx(), |ui| {
            ui.set_width(350.0);
            ui.heading(component.placeholder.as_deref().unwrap_or("Choose an option"));
            if menu.options.is_empty() {
                ui.label("Discord has not provided any choices available in this chat.");
            }
            ui.add(TextEdit::singleline(&mut menu.search).hint_text("Filter choices").desired_width(f32::INFINITY));
            let query = menu.search.trim().to_lowercase();
            ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for option in menu.options.iter().filter(|option| option.label.to_lowercase().contains(&query)) {
                    let selected = menu.selected.contains(&option.value);
                    let choice = ui.push_id(&option.value, |ui| ui.selectable_label(selected, &option.label)).inner;
                    let choice = if let Some(description) = &option.description { choice.on_hover_text(description) } else { choice };
                    if choice.clicked() {
                        if selected {
                            menu.selected.retain(|value| value != &option.value);
                        } else if max == 1 {
                            menu.selected.clear();
                            menu.selected.push(option.value.clone());
                        } else if menu.selected.len() < max {
                            menu.selected.push(option.value.clone());
                        }
                    }
                }
            });
            if max > 1 {
                ui.label(format!("{} selected · choose {min}–{max}", menu.selected.len()));
            }
            ui.horizontal(|ui| {
                submitted = ui.add_enabled(component.accepts_values(&menu.selected), egui::Button::new("Submit")).clicked();
                cancelled = ui.button("Cancel").clicked();
            });
        });
        if submitted {
            let values = std::mem::take(&mut menu.selected);
            self.client.use_message_component(&menu.request.channel, &menu.request.message, component.kind, custom_id, values);
            self.component_menu = None;
        } else if cancelled || response.should_close() {
            self.component_menu = None;
        }
    }


    fn show_bot_form(&mut self, ui: &mut Ui) {
        let Some(form) = self.client.bot_form.as_mut() else { return };
        let guild = self.client.store.guilds.iter()
            .find(|guild| guild.id != DM_ID && guild.channels.iter().any(|channel| channel.id == form.channel))
            .map_or("@me", |guild| guild.id.as_str());
        let original = format!("https://discord.com/channels/{guild}/{}/{}", form.channel, form.message);
        let mut submitted = false;
        let mut cancelled = false;
        let response = egui::Modal::new(egui::Id::unique(("bot_form", &form.id))).show(ui.ctx(), |ui| {
            ui.set_width(ui.available_width().clamp(240.0, 420.0));
            ui.heading(&form.title);
            egui::ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                for (index, field) in form.fields.iter_mut().enumerate() {
                    ui.label(&field.label);
                    let input = if field.multiline {
                        TextEdit::multiline(&mut field.value).desired_rows(3)
                    } else {
                        TextEdit::singleline(&mut field.value)
                    };
                    let response = ui.add(input.hint_text(&field.placeholder).char_limit(field.max).desired_width(f32::INFINITY));
                    let initial_focus = response.id.with("initial_focus");
                    if index == 0 && !ui.data(|data| data.get_temp::<bool>(initial_focus).unwrap_or(false)) {
                        response.request_focus();
                        ui.data_mut(|data| data.insert_temp(initial_focus, true));
                    }
                    ui.add_space(8.0);
                }
            });
            ui.horizontal_wrapped(|ui| {
                submitted = ui.add_enabled(form.is_valid(), egui::Button::new("Submit")).clicked();
                cancelled = ui.button("Cancel").clicked();
                if ui.link("Open message in Discord").clicked() {
                    media::open(ui, &original);
                }
            });
        });
        if submitted {
            self.client.submit_bot_form();
        } else if cancelled || response.should_close() {
            self.client.bot_form = None;
        }
    }

    /// Full-size image overlay with an interactive backdrop and keyboard dismissal.
    fn image_lightbox(&mut self, ui: &mut Ui, images: &mut Images, url: &str) {
        let available = (ui.ctx().content_rect().size() - vec2(80.0, 104.0)).max(vec2(1.0, 1.0));
        let uri = images.media(url, true);
        let response = egui::Modal::new(egui::Id::NULL.with("image_lightbox"))
            .backdrop_color(Color32::from_black_alpha(220))
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Open in browser").clicked() {
                        media::open(ui, url);
                    }
                    if ui.add_enabled(uri.is_some(), egui::Button::new("Copy image")).clicked() {
                        self.client.status = if images.copy_image(url) { "Image copied.".into() } else { "Could not copy the image.".into() };
                    }
                    if ui.button("Copy link").clicked() {
                        ui.ctx().copy_text(url.to_string());
                    }
                    if ui.button("Close").on_hover_text("Esc").clicked() {
                        ui.close();
                    }
                });
                ui.vertical_centered(|ui| match uri {
                    Some(uri) => {
                        ui.add(egui::Image::from_uri(uri).fit_to_exact_size(available).show_loading_spinner(true));
                    }
                    None => {
                        ui.label(if images.failed(url) { "Image unavailable" } else { "Loading image…" });
                    }
                });
            });
        if response.should_close() {
            self.lightbox = None;
        }
    }

    // --------------------------------------------------------- quick switcher

    fn jump_targets(&self) -> Vec<JumpTarget> {
        let mut out = Vec::new();
        for g in &self.client.store.guilds {
            let is_dm = g.id == DM_ID;
            for c in &g.channels {
                out.push(JumpTarget {
                    guild: g.id.clone(),
                    channel: c.id.clone(),
                    label: if is_dm { c.label().to_string() } else { format!("#{}  ·  {}", c.label(), g.name) },
                    is_dm,
                });
            }
        }
        out
    }

    fn quick_switcher(&mut self, ui: &mut Ui, images: &mut Images) {
        let p = theme::p();
        let query = self.switcher_query.to_lowercase();
        let all = self.jump_targets();
        let mut matches: Vec<&JumpTarget> =
            all.iter().filter(|t| query.is_empty() || t.label.to_lowercase().contains(&query)).collect();
        matches.truncate(50);
        if matches.is_empty() {
            self.switcher_sel = 0;
        } else {
            self.switcher_sel = self.switcher_sel.min(matches.len() - 1);
        }
        let down = ui.input(|i| i.key_pressed(Key::ArrowDown));
        let up = ui.input(|i| i.key_pressed(Key::ArrowUp));
        if down && !matches.is_empty() {
            self.switcher_sel = (self.switcher_sel + 1) % matches.len();
        }
        if up && !matches.is_empty() {
            self.switcher_sel = (self.switcher_sel + matches.len() - 1) % matches.len();
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter));

        let mut chosen = None;
        let resp = egui::Modal::new(ui.make_persistent_id("switcher"))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(
                Frame::new()
                    .fill(p.sidebar)
                    .corner_radius(14)
                    .inner_margin(12)
                    .shadow(Shadow { offset: [0, 12], blur: 36, spread: 0, color: Color32::from_black_alpha(130) }),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 44.0).clamp(220.0, 460.0));
                Frame::new().fill(p.input).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut self.switcher_query)
                            .hint_text(RichText::new("Jump to a channel or DM…").color(p.faint))
                            .desired_width(f32::INFINITY)
                            .frame(Frame::NONE),
                    );
                    r.request_focus();
                });
                ui.add_space(8.0);
                ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (i, t) in matches.iter().enumerate() {
                        let selected = i == self.switcher_sel;
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                        if selected || resp.hovered() {
                            ui.painter().rect_filled(rect, 8, if selected { p.selected } else { p.hover });
                        }
                        let icon = if t.is_dm { "@" } else { "#" };
                        let painter = ui.painter();
                        painter.text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, icon, FontId::proportional(16.0), p.faint);
                        let clip = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
                        painter.with_clip_rect(clip).text(
                            pos2(rect.left() + 30.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            if t.is_dm { &t.label } else { t.label.trim_start_matches('#') },
                            FontId::new(14.0, if selected { semibold() } else { egui::FontFamily::Proportional }),
                            if selected { p.strong } else { p.text },
                        );
                        if resp.clicked() || (enter && selected) {
                            chosen = Some((t.guild.clone(), t.channel.clone()));
                        }
                    }
                    if matches.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new("No matches").color(p.faint));
                    }
                });
            });
        let _ = images;
        if let Some((guild, channel)) = chosen {
            self.guild = Some(guild);
            self.open_channel(&channel);
            self.switcher_open = false;
        } else if resp.should_close() {
            self.switcher_open = false;
        }
    }

    // ------------------------------------------------------------ server rail

    fn mark_all_read(&mut self) {
        self.client.store.unread.clear();
        self.client.store.mentioned.clear();
        self.client.notifications.clear();
    }

    fn handle_shortcuts(&mut self, ui: &mut Ui, settings: &mut Settings) {
        if self.settings_open || self.switcher_open || self.friends_open || self.new_folder.is_some() {
            return;
        }
        let composer = egui::Id::unique("mimicord-composer");
        let composing = ui.memory(|memory| memory.has_focus(composer));
        let open = self.client.open.is_some();
        let Some(action) = keybinds::pressed(ui, &settings.keybinds, |action| match action {
            KeyAction::EditLast => open && composing && self.input.is_empty() && self.editing.is_none(),
            KeyAction::Bold | KeyAction::Italic | KeyAction::Underline | KeyAction::InlineCode => composing,
            KeyAction::Settings | KeyAction::Switcher | KeyAction::ReadAll |
            KeyAction::PreviousServer | KeyAction::NextServer | KeyAction::PreviousChannel | KeyAction::NextChannel => true,
            _ => open,
        }) else { return };
        if let Some(marker) = action.delimiter() {
            let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), composer) else { return };
            let Some(selection) = state.cursor.char_range() else { return };
            let start = selection.primary.index.min(selection.secondary.index);
            let end = selection.primary.index.max(selection.secondary.index);
            let byte = |index| self.input.char_indices().nth(index).map_or(self.input.len(), |(byte, _)| byte);
            let range = byte(start.0)..byte(end.0);
            let replacement = format!("{marker}{}{marker}", &self.input[range.clone()]);
            self.input.replace_range(range, &replacement);
            let cursor = egui::text::CCursor::new(end + marker.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ui.ctx(), composer);
            return;
        }
        match action {
            KeyAction::EditLast => {
                let Some(id) = self.client.open.as_deref() else { return };
                if let Some(me) = self.client.store.my_id()
                    && let Some(last) = self.client.store.messages.get(id).and_then(|messages| {
                        messages.iter().rev().find(|message| message.author.id == me && !message.content.is_empty())
                    })
                {
                    self.apply_row_action(ui.ctx(), RowAction::StartEdit { message_id: last.id.clone(), content: last.content.clone() });
                }
            }
            KeyAction::Switcher => self.open_switcher(),
            KeyAction::Settings => self.settings_open = true,
            KeyAction::FocusComposer => self.focus_input = true,
            KeyAction::Newest => self.scroll_to_bottom = true,
            KeyAction::Older => {
                if let Some(id) = self.client.open.clone() { self.client.fetch_history(&id, true); }
            }
            KeyAction::PreviousChannel | KeyAction::NextChannel => {
                if let Some(guild) = self.client.store.guilds.iter().find(|guild| Some(guild.id.as_str()) == self.guild.as_deref()) {
                    let ids: Vec<_> = guild.channels.iter().map(|channel| channel.id.as_str()).collect();
                    if let Some(id) = next_id(&ids, self.client.open.as_deref(), action == KeyAction::NextChannel).map(str::to_owned) {
                        self.open_channel(&id);
                    }
                }
            }
            KeyAction::PreviousServer | KeyAction::NextServer => {
                let layout = &self.client.store.server_layout.order;
                let mut ids: Vec<_> = self.client.store.guilds.iter().map(|guild| guild.id.as_str()).collect();
                ids.sort_by_key(|id| if *id == DM_ID { 0 } else {
                    layout.iter().position(|position| position == id).map_or(usize::MAX, |position| position + 1)
                });
                if let Some(id) = next_id(&ids, self.guild.as_deref(), action == KeyAction::NextServer).map(str::to_owned) {
                    self.select_server(&id, settings);
                }
            }
            KeyAction::Members => settings.show_members = !settings.show_members,
            KeyAction::Gif => {
                self.gif_open = !self.gif_open;
                if self.gif_open && self.client.gifs.is_none() { self.client.fetch_gifs(); }
            }
            KeyAction::Upload => self.open_file_picker(ui.ctx(), false),
            KeyAction::ReadAll => self.mark_all_read(),
            KeyAction::PageUp => self.scroll_page = 1.0,
            KeyAction::PageDown => self.scroll_page = -1.0,
            KeyAction::Emoji => {
                self.toggle_composer_emoji(self.composer_rect);
            }
            KeyAction::Bold | KeyAction::Italic | KeyAction::Underline | KeyAction::InlineCode => {}
        }
    }

    fn toggle_composer_emoji(&mut self, anchor: Rect) {
        if self.emoji_for.as_deref() == Some("") {
            self.emoji_for = None;
        } else {
            self.emoji_for = Some(String::new());
            self.emoji_anchor = anchor;
            self.emoji_search.clear();
            self.emoji_focus = true;
            self.gif_open = false;
            self.sticker_open = false;
        }
    }

    fn open_switcher(&mut self) {
        self.switcher_open = true;
        self.switcher_query.clear();
        self.switcher_sel = 0;
    }

    fn open_channel(&mut self, channel: &str) {
        let visit = ChannelVisit { guild: self.guild.clone(), channel: channel.to_string() };
        if self.history_index.and_then(|index| self.channel_history.get(index)) != Some(&visit) {
            if let Some(index) = self.history_index {
                self.channel_history.truncate(index + 1);
            }
            if self.channel_history.len() >= CHANNEL_HISTORY_LIMIT {
                self.channel_history.remove(0);
            }
            self.channel_history.push(visit);
            self.history_index = Some(self.channel_history.len() - 1);
        }
        self.activate_channel(channel);
    }

    fn navigate_history(&mut self, forward: bool) {
        let Some(mut index) = self.history_index else { return };
        loop {
            let next = if forward { index.checked_add(1) } else { index.checked_sub(1) };
            let Some(next) = next else { return };
            let Some(visit) = self.channel_history.get(next) else { return };
            index = next;
            if self.client.store.guilds.iter().any(|guild| {
                visit.guild.as_deref().is_none_or(|id| guild.id == id)
                    && guild.channels.iter().any(|channel| channel.id == visit.channel)
            }) {
                let visit = visit.clone();
                self.history_index = Some(index);
                self.guild = visit.guild;
                self.activate_channel(&visit.channel);
                return;
            }
        }
    }

    fn stash_channel_draft(&mut self) {
        if let Some(previous) = self.client.open.as_deref()
            && (!self.input.is_empty() || !self.pending.is_empty() || self.replying.is_some())
        {
            self.drafts.insert(previous.to_string(), ChannelDraft {
                text: std::mem::take(&mut self.input),
                attachments: std::mem::take(&mut self.pending),
                reply: self.replying.take(),
            });
        }
    }

    fn activate_channel(&mut self, channel: &str) {
        self.following_link = None;
        self.jump_to_message = None;
        self.component_menu = None;
        if self.client.open.as_deref() != Some(channel) {
            self.stash_channel_draft();
            let draft = self.drafts.remove(channel).unwrap_or_default();
            self.input = draft.text;
            self.pending = draft.attachments;
            self.replying = draft.reply;
            self.editing = None;
            self.focus_edit = false;
        }
        if let Some(guild) = &self.guild {
            self.last_channels.insert(guild.clone(), channel.to_string());
        }
        self.client.open_channel(channel);
        self.scroll_to_bottom = true;
        self.focus_input = true;
        self.hovered_message = None;
        self.emoji_for = None;
        self.sticker_open = false;
        self.auto_scroll = None;
    }

    fn select_server(&mut self, id: &str, settings: &Settings) {
        if self.guild.as_deref() == Some(id) {
            return;
        }
        self.guild = Some(id.to_string());
        if settings.remember_last_channel {
            let channel = self.client.store.guilds.iter().find(|guild| guild.id == id)
                .and_then(|guild| {
                    let remembered = self.last_channels.get(id)
                        .and_then(|last| guild.channels.iter().find(|channel| &channel.id == last));
                    remembered.or_else(|| guild.channels.first())
                })
                .map(|channel| channel.id.clone());
            if let Some(channel) = channel {
                self.open_channel(&channel);
            } else {
                self.stash_channel_draft();
                self.client.open = None;
                self.client.store.member_list = None;
            }
        }
    }

    fn server_rail(&mut self, ui: &mut Ui, settings: &mut Settings, images: &mut Images) {
        struct ServerRow {
            id: String,
            name: String,
            icon: Option<String>,
            unread: bool,
            mention: bool,
        }

        let p = theme::p();
        let layout = &self.client.store.server_layout;
        let folders = settings.effective_folders(layout);
        let mut rows: Vec<_> = self.client.store.guilds.iter().map(|guild| {
            let (unread, mention) = self.client.store.guild_has_unread(guild);
            ServerRow {
                id: guild.id.clone(),
                name: guild.name.clone(),
                icon: guild.icon.clone(),
                unread,
                mention,
            }
        }).collect();

        let positions: HashMap<_, _> = layout.order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
        rows.sort_by_key(|row| positions.get(row.id.as_str()).copied().unwrap_or(usize::MAX));
        let rail_left = ui.max_rect().left();
        let mut select_server = None;
        let mut server_settings = None;
        let mut mark_server_read = None;
        let mut move_server = None;
        let mut toggle_folder = None;
        let mut create_folder = None;
        let mut mark_everything = false;
        let mut sounds = settings.sounds.clone();
        let has_unread = !self.client.store.unread.is_empty() || !self.client.store.mentioned.is_empty();
        let mut folder_rows = vec![Vec::new(); folders.len()];
        let mut slots = Vec::new();
        let mut home = None;
        for row in &rows {
            if row.id == DM_ID {
                home = Some(row);
            } else if let Some(folder) = folders.iter().position(|folder| folder.servers.contains(&row.id)) {
                if folder_rows[folder].is_empty() { slots.push((Some(folder), row)); }
                folder_rows[folder].push(row);
            } else {
                slots.push((None, row));
            }
        }

        let mut draw_server = |ui: &mut Ui, row: &ServerRow| {
            let selected = self.guild.as_deref() == Some(row.id.as_str());
            let is_home = row.id == DM_ID;
            let label = if is_home { String::new() } else { initials(&row.name) };
            let uri = if is_home { Some(LOGO_URI.to_string()) } else { images.guild_icon(&row.id, row.icon.as_deref()) };
            let response = server_icon(ui, rail_left, &label, uri, selected, row.unread, row.mention);
            if response.clicked() {
                select_server = Some(row.id.clone());
            }
            response.context_menu(|ui| {
                if ui.button("Open").clicked() {
                    select_server = Some(row.id.clone());
                    ui.close();
                }
                if ui.add_enabled(row.unread || row.mention, egui::Button::new("Mark as read here")).clicked() {
                    mark_server_read = Some(row.id.clone());
                    ui.close();
                }
                if !is_home {
                    if ui.button("Server settings").clicked() {
                        server_settings = Some(row.id.clone());
                        ui.close();
                    }
                    ui.menu_button("Notification sound", |ui| {
                        sound::rule_menu(ui, &mut sounds, Source::Server(row.id.clone()).key(), &row.name);
                    });
                    if ui.button("Copy server ID").clicked() {
                        ui.ctx().copy_text(row.id.clone());
                        ui.close();
                    }
                    ui.menu_button("Move to folder", |ui| {
                        if ui.button("No folder").clicked() {
                            move_server = Some((row.id.clone(), None));
                            ui.close();
                        }
                        for folder in &folders {
                            if ui.button(&folder.name).clicked() {
                                move_server = Some((row.id.clone(), Some(folder.name.clone())));
                                ui.close();
                            }
                        }

                        ui.separator();
                        if ui.button("New folder…").clicked() {
                            create_folder = Some(row.id.clone());
                            ui.close();
                        }
                    });
                }
            });
            response.on_hover_text(RichText::new(&row.name).family(semibold()));
            ui.add_space(8.0);
        };

        ScrollArea::vertical()
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    if rows.is_empty() {
                        server_icon(ui, rail_left, "", Some(LOGO_URI.into()), true, false, false);
                        ui.add_space(12.0);
                        ui.spinner();
                    }
                    if let Some(row) = home {
                        draw_server(ui, row);
                        let read = ui.add_enabled(has_unread, egui::Button::new(RichText::new("✓").size(19.0))
                            .min_size(vec2(40.0, 30.0)).corner_radius(10))
                            .on_disabled_hover_text("All servers and DMs are read")
                            .on_hover_text("Mark all servers and DMs as read");
                        mark_everything = read.clicked();
                        ui.add_space(8.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(32.0, 2.0), Sense::hover());
                        ui.painter().rect_filled(rect, 1, p.selected);
                        ui.add_space(8.0);
                    }
                    for (index, row) in slots {
                        let Some(index) = index else {
                            draw_server(ui, row);
                            continue;
                        };
                        let members = &folder_rows[index];
                        let folder = &folders[index];
                        let label = if folder.collapsed { "▸" } else { "▾" };
                        let selected = folder.collapsed && members.iter().any(|row| self.guild.as_ref() == Some(&row.id));
                        let unread = folder.collapsed && members.iter().any(|row| row.unread);
                        let mention = folder.collapsed && members.iter().any(|row| row.mention);
                        let response = server_icon(ui, rail_left, label, None, selected, unread, mention)
                            .on_hover_text(format!("{} ({} servers)", folder.name, members.len()));
                        if response.clicked() {
                            toggle_folder = Some(index);
                        }
                        ui.add_space(8.0);
                        if !folder.collapsed {
                            for row in members {
                                draw_server(ui, row);
                            }
                        }
                    }
                    ui.add_space(12.0);
                });
            });

        if let Some(guild) = server_settings {
            self.server_manager.open(ui.ctx(), &self.client, guild);
        }
        if mark_everything {
            self.mark_all_read();
        }
        if sounds != settings.sounds {
            settings.sounds = sounds;
        }
        if let Some(index) = toggle_folder {
            let name = &folders[index].name;
            if let Some(folder) = settings.server_folders.iter_mut().find(|folder| &folder.name == name) {
                folder.collapsed = !folder.collapsed;
            } else if folders[index].collapsed {
                settings.collapsed_discord_folders.retain(|folder| folder != name);
            } else {
                settings.collapsed_discord_folders.push(name.clone());
            }
        }
        if let Some(server) = create_folder {
            self.new_folder = Some((server, String::new()));
        }
        if let Some((server, draft)) = &mut self.new_folder {
            let response = egui::Modal::new(ui.make_persistent_id("new_server_folder")).show(ui, |ui| {
                ui.heading("New server folder");
                let field = ui.add(TextEdit::singleline(draft).hint_text("Folder name").char_limit(40));
                let enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                let valid = !draft.trim().is_empty();
                let save = ui.add_enabled(valid, egui::Button::new("Create")).clicked() || (enter && valid);
                (save, ui.button("Cancel").clicked())
            });
            if response.inner.0 {
                move_server = Some((server.clone(), Some(draft.trim().to_owned())));
                self.new_folder = None;
            } else if response.inner.1 || response.should_close() {
                self.new_folder = None;
            }
        }
        if let Some((server, folder)) = move_server {
            settings.move_server_to_folder(&server, folder.as_deref());
        }
        if let Some(id) = mark_server_read
            && let Some(guild) = self.client.store.guilds.iter().find(|g| g.id == id)
        {
            for channel in &guild.channels {
                self.client.store.unread.remove(&channel.id);
                self.client.store.mentioned.remove(&channel.id);
            }
        }
        if let Some(id) = select_server {
            self.select_server(&id, settings);
        }
    }

    // ---------------------------------------------------------------- sidebar

    fn sidebar(&mut self, ui: &mut Ui, settings: &mut Settings, images: &mut Images) {
        let p = theme::p();
        egui::Panel::bottom("me")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.user_bar)
                    .stroke(Stroke::new(1.0, p.border()))
                    .corner_radius(12)
                    .outer_margin(Margin::same(8))
                    .inner_margin(Margin::symmetric(8, 7)),
            )
            .show(ui, |ui| self.user_bar(ui, settings, images));

        let store = &self.client.store;
        let Some(g) = self.guild.as_ref().and_then(|id| store.guilds.iter().find(|g| &g.id == id)) else {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.spinner();
                ui.label(RichText::new("Connecting…").color(p.muted));
            });
            return;
        };
        let is_dm = g.id == DM_ID;
        let title = g.name.clone();
        let boosts = (g.boosts.show_in_header == Some(true)).then(|| g.boosts.summary());
        let guild_id = g.id.clone();
        let custom_emoji = store.guild_emojis.get(&guild_id).cloned().unwrap_or_default();
        let look = Look { images: settings.load_images, animate: settings.animate_gifs };
        let rows: Vec<ChannelRow> = g
            .sidebar_channels()
            .into_iter()
            .map(|c| {
                let dm_user = store.dm_user(c).map(|u| (u.to_string(), store.avatars.get(u).cloned()));
                let presence = dm_user.as_ref().filter(|_| c.recipients.len() + c.recipient_ids.len() <= 1).and_then(|(u, _)| store.presences.get(u).cloned());
                ChannelRow {
                    id: c.id.clone(),
                    voice: c.is_voice(),
                    stage: c.is_stage(),
                    voice_users: if c.is_voice() {
                        store.voice_users(&g.id, &c.id).into_iter().map(str::to_owned).collect()
                    } else {
                        Vec::new()
                    },
                    label: c.label().to_string(),
                    unread: store.unread.contains(&c.id),
                    mention: store.mentioned.contains(&c.id),
                    open: self.client.open.as_deref() == Some(c.id.as_str()),
                    dm_user,
                    presence,
                    group_icon: c.icon.clone(),
                    sound_key: if !is_dm {
                        None
                    } else if c.kind == mimicord::model::kind::GROUP_DM {
                        Some(Source::Group(c.id.clone()).key())
                    } else {
                        store.dm_user(c).map(|user| Source::User(user.to_owned()).key())
                    },
                    category: c.parent_id.as_deref().and_then(|id| {
                        g.category_name(id).map(|name| (id.to_string(), name.to_string()))
                    }),
                }
            })
            .collect();

        let shortcut = keybinds::shortcut_label(&settings.keybinds, KeyAction::Switcher);
        Frame::new().inner_margin(Margin { left: 12, right: 12, top: 14, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if !is_dm && ui.small_button("⚙").on_hover_text("Server settings").clicked() {
                    self.server_manager.open(ui.ctx(), &self.client, guild_id.clone());
                }
                ui.add(Label::new(RichText::new(title).family(semibold()).size(17.0).color(p.strong)).truncate());
            });
            if let Some(boosts) = &boosts {
                if ui.button(RichText::new(format!("◆  {boosts}")).small().color(p.accent_text()))
                    .on_hover_text("View server boosts and perks").clicked()
                {
                    self.server_manager.open_boosts(ui.ctx(), &self.client, guild_id.clone());
                }
            }
            ui.add_space(8.0);
            if switcher_button(ui, shortcut.as_deref()).clicked() {
                self.open_switcher();
            }
        });

        if is_dm && !self.client.bot {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if ui.button("Friends").clicked() {
                    self.friends_open = true;
                    self.friend_search.clear();
                }
                if ui.small_button("+").on_hover_text("New group DM").clicked() {
                    self.account_controls.new_group(&mut self.client);
                }
            });
        }
        let mut clicked = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                let heading = if is_dm { "Direct messages" } else { "Channels" };
                ui.label(RichText::new(heading).size(11.5).family(semibold()).color(p.faint));
            });
            ui.add_space(4.0);
            if !rows.iter().any(|row| !row.voice) {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(RichText::new("Nothing here yet.").color(p.faint));
                });
            }
            let mut previous_category = None;
            for row in rows.iter().filter(|row| !row.voice) {
                if let Some((id, name)) = &row.category {
                    if previous_category != Some(id.as_str()) {
                        category_header(ui, id, name, &mut self.collapsed_categories);
                    }
                    previous_category = Some(id.as_str());
                    if self.collapsed_categories.contains(id) && !row.open {
                        continue;
                    }
                } else {
                    previous_category = None;
                }
                let response = channel_row(ui, row, is_dm, settings.round_avatars, images, &custom_emoji, look);
                if let Some(key) = &row.sound_key {
                    response.context_menu(|ui| {
                        ui.menu_button("Notification sound", |ui| {
                            sound::rule_menu(ui, &mut settings.sounds, key.clone(), &row.label);
                        });
                    });
                }
                if response.clicked() {
                    clicked = Some(row.id.clone());
                }
            }
            if !is_dm {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(RichText::new("Voice channels").size(11.5).family(semibold()).color(p.faint));
                });
                ui.add_space(4.0);
                if !rows.iter().any(|row| row.voice) {
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.label(RichText::new("No voice channels received.").color(p.faint));
                    });
                }
                let mut previous_category = None;
                for row in rows.iter().filter(|row| row.voice) {
                    if let Some((id, name)) = &row.category
                        && previous_category != Some(id.as_str())
                    {
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            ui.label(RichText::new(name).small().color(p.faint));
                        });
                    }
                    previous_category = row.category.as_ref().map(|(id, _)| id.as_str());
                    let response = channel_row(ui, row, false, settings.round_avatars, images, &custom_emoji, look);
                    if response.on_hover_text("Open this voice channel in Discord").clicked()
                        && [&guild_id, &row.id].iter().all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                    {
                        media::open(ui, &format!("https://discord.com/channels/{guild_id}/{}", row.id));
                    }
                    for name in &row.voice_users {
                        ui.horizontal(|ui| {
                            ui.add_space(42.0);
                            ui.label(RichText::new(name).small().color(p.muted));
                        });
                    }
                }
            }
            ui.add_space(8.0);
        });
        if is_dm && self.friends_open {
            self.friends_panel(ui);
        }
        if let Some(id) = clicked {
            self.open_channel(&id);
        }
    }

    fn friends_panel(&mut self, ui: &mut Ui) {
        let store = &self.client.store;
        let mut friends: Vec<_> = store.friends.iter().filter_map(|id| store.profiles.get(id)).collect();
        friends.sort_by(|a, b| a.display().to_lowercase().cmp(&b.display().to_lowercase()).then(a.id.cmp(&b.id)));
        let mut selected = None;
        let response = egui::Modal::new(ui.make_persistent_id("friends_panel")).show(ui, |ui| {
            ui.set_min_width(340.0);
            ui.horizontal(|ui| {
                ui.heading("Friends");
                if ui.button("Add friend in Discord").clicked() {
                    media::open(ui, "https://discord.com/channels/@me");
                }
            });
            ui.add(TextEdit::singleline(&mut self.friend_search).hint_text("Search friends"));
            let query = self.friend_search.trim().to_lowercase();
            if friends.is_empty() {
                ui.label("No friend details available for this session.");
            }
            ScrollArea::vertical().max_height(350.0).show(ui, |ui| {
                for user in friends {
                    if !user.display().to_lowercase().contains(&query)
                        && !user.username.to_lowercase().contains(&query) { continue; }
                    ui.horizontal(|ui| {
                        ui.label(user.display());
                        let existing = store.guilds.first().and_then(|home| home.channels.iter()
                            .find(|ch| ch.kind == mimicord::model::kind::DM && store.dm_user(ch) == Some(user.id.as_str())));
                        if let Some(channel) = existing {
                            if ui.small_button("Open DM").clicked() { selected = Some(channel.id.clone()); }
                        } else if user.id.bytes().all(|c| c.is_ascii_digit()) && ui.small_button("Profile in Discord").clicked() {
                            media::open(ui, &format!("https://discord.com/users/{}", user.id));
                        }
                    });
                }
            });
            ui.button("Close").clicked()
        });
        if let Some(channel) = selected {
            self.friends_open = false;
            self.open_channel(&channel);
        } else if response.inner || response.should_close() {
            self.friends_open = false;
        }
    }

    fn user_bar(&mut self, ui: &mut Ui, settings: &Settings, images: &mut Images) {
        let p = theme::p();
        let me = self.client.store.me.clone();
        let name = me.as_ref().map(|u| u.display().to_string()).unwrap_or_else(|| "…".into());
        let id = me.as_ref().map(|u| u.id.as_str()).unwrap_or("0");
        let (status, label) = if !self.client.is_connected() {
            if self.client.conn == "Offline" { ("offline", "Offline") } else { ("idle", "Connecting…") }
        } else {
            match self.client.my_status.as_str() {
                "idle" => ("idle", "Idle"),
                "dnd" => ("dnd", "Do Not Disturb"),
                "invisible" => ("invisible", "Invisible"),
                _ => ("online", "Online"),
            }
        };
        let activity = self.client.store.my_id().and_then(|me| self.client.store.presences.get(me)).and_then(|pr| pr.activity.clone());
        let text_w = (ui.available_width() - 36.0 - 8.0 - 40.0).max(20.0);
        let anchor = ui.horizontal(|ui| {
            let uri = images.avatar(id, me.as_ref().and_then(|u| u.avatar.as_deref()));
            let avatar = avatar(ui, uri, settings.round_avatars, &name, id, 36.0)
                .interact(Sense::click())
                .on_hover_text("Change your status");
            paint_status(ui.painter(), avatar.rect.right_bottom() - vec2(4.0, 4.0), 5.0, status, p.user_bar);
            let status_button = ui.allocate_ui_with_layout(vec2(text_w, 38.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(Label::new(RichText::new(&name).family(semibold()).color(p.strong)).truncate());
                let (action, description) = match self.client.my_custom_status.as_deref() {
                    Some(text) => (text, "Edit custom status"),
                    None => ("Set custom status", activity.as_deref().unwrap_or(label)),
                };
                ui.add(egui::Button::new(RichText::new(action).small()).small().truncate())
                    .on_hover_text(description)
            }).inner;
            if gear_button(ui).clicked() {
                self.settings_open = true;
            }
            if avatar.clicked() || status_button.clicked() {
                self.status_menu = !self.status_menu;
                if self.status_menu {
                    self.status_draft = self.client.my_custom_status.clone().unwrap_or_default();
                }
            }
            status_button
        }).inner;
        self.status_menu_ui(&anchor);
    }

    fn status_menu_ui(&mut self, anchor: &Response) {
        let p = theme::p();
        let mut open = self.status_menu;
        egui::Popup::from_response(anchor)
            .align(egui::RectAlign::TOP_START)
            .gap(6.0)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                Frame::new()
                    .fill(p.rail)
                    .corner_radius(12)
                    .inner_margin(8)
                    .shadow(Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(120) })
                    .show(ui, |ui| {
                        ui.set_width(230.0);
                        if !self.client.bot && ui.button("Server tag").clicked() {
                            self.account_controls.open_tags(&mut self.client);
                            ui.close();
                        }

                        // Custom status editor.
                        ui.add_space(2.0);
                        ui.label(RichText::new("CUSTOM STATUS").size(10.5).family(semibold()).color(p.faint));
                        ui.add_space(3.0);
                        let mut apply = false;
                        Frame::new().fill(p.input).corner_radius(8).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
                            let r = ui.add(
                                TextEdit::singleline(&mut self.status_draft)
                                    .hint_text(RichText::new("What's happening?").color(p.faint))
                                    .desired_width(f32::INFINITY)
                                    .frame(Frame::NONE),
                            );
                            apply = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.small_button("Set").clicked() {
                                apply = true;
                            }
                            if ui.small_button("Clear").clicked() {
                                self.status_draft.clear();
                                self.client.set_custom_status("");
                                ui.close();
                            }
                        });
                        if apply {
                            let text = self.status_draft.clone();
                            self.client.set_custom_status(&text);
                            ui.close();
                        }
                        if let Some(presence) = self.client.store.me.as_ref().and_then(|me| self.client.store.presences.get(&me.id)) {
                            crate::profile::show_activities(ui, presence, true);
                        }
                        ui.add_space(8.0);
                        for (status, label, hint) in [
                            ("online", "Online", ""),
                            ("idle", "Idle", ""),
                            ("dnd", "Do Not Disturb", "You won't get pinged"),
                            ("invisible", "Invisible", "Appear offline"),
                        ] {
                            let (rect, resp) = ui.allocate_exact_size(vec2(220.0, if hint.is_empty() { 34.0 } else { 44.0 }), Sense::click());
                            let current = self.client.my_status == status;
                            if resp.hovered() || current {
                                ui.painter().rect_filled(rect, 8, if resp.hovered() { p.selected } else { p.hover });
                            }
                            let bg = if resp.hovered() { p.selected } else if current { p.hover } else { p.rail };
                            paint_status(ui.painter(), pos2(rect.left() + 18.0, rect.center().y), 5.0, status, bg);
                            let ty = if hint.is_empty() { rect.center().y } else { rect.center().y - 8.0 };
                            ui.painter().text(pos2(rect.left() + 36.0, ty), Align2::LEFT_CENTER, label, FontId::new(14.0, semibold()), p.strong);
                            if !hint.is_empty() {
                                ui.painter().text(pos2(rect.left() + 36.0, rect.center().y + 9.0), Align2::LEFT_CENTER, hint, FontId::proportional(11.5), p.muted);
                            }
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                self.client.set_status(status);
                                ui.close();
                            }
                        }
                    });
            });
        self.status_menu = open;
    }

    // ----------------------------------------------------------- member list

    fn members_panel(&mut self, ui: &mut Ui, settings: &mut Settings, images: &mut Images) {
        let p = theme::p();
        let store = &self.client.store;
        let Some(list) = &store.member_list else { return };
        let mut moderate = None;
        let guild = self.guild.as_deref().unwrap_or(DM_ID);
        Frame::new().inner_margin(Margin::symmetric(16, 13)).show(ui, |ui| {
            ui.label(RichText::new("Members").family(semibold()).size(15.0).color(p.strong));
        });
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.border()));
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if list.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    let message = match list.loading_remaining() {
                        Some(remaining) if !remaining.is_zero() => {
                            ui.spinner();
                            ui.ctx().request_repaint_after(remaining);
                            "Loading members…"
                        }
                        Some(_) => "Members unavailable",
                        None => "No members to display",
                    };
                    ui.label(RichText::new(message).color(p.muted));
                });
            }
            for item in list.items() {
                match item {
                    ListItem::Group { name, count } => {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.label(RichText::new(format!("{name} · {count}")).size(11.5).family(semibold()).color(p.faint));
                        });
                        ui.add_space(2.0);
                    }
                    ListItem::Member { id, name, avatar: hash } => {
                        let presence = store.presences.get(id);
                        let status = presence.map(|pr| pr.status.as_str()).unwrap_or("offline");
                        let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                        if !ui.is_rect_visible(outer) {
                            continue;
                        }
                        crate::profile::show(&resp, images, id, name, None, hash.as_deref(), store);
                        resp.context_menu(|ui| {
                            if let Some(target) = self.server_manager.member_menu(ui, guild, id, name, store.my_id()) {
                                moderate = Some((guild.to_owned(), target));
                            }
                            ui.menu_button("Notification sound", |ui| {
                                sound::rule_menu(ui, &mut settings.sounds, Source::User(id.clone()).key(), name);
                            });
                        });
                        let rect = outer.shrink2(vec2(8.0, 1.0));
                        let hovered = resp.hovered();
                        if hovered {
                            ui.painter().rect_filled(rect, 8, p.hover);
                        }
                        let offline = status == "offline";
                        let pic = Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(32.0, 32.0));
                        let uri = images.avatar(id, hash.as_deref());
                        paint_picture(ui, pic, if settings.round_avatars { 16.0 } else { 9.0 }, uri, name, id);
                        if offline {
                            ui.painter().rect_filled(pic, CornerRadius::same(16), p.sidebar.linear_multiply(0.5));
                        }
                        paint_status(ui.painter(), pic.right_bottom() - vec2(3.0, 3.0), 4.5, status, if hovered { p.hover } else { p.sidebar });
                        let x = pic.right() + 10.0;
                        let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(rect.right() - 4.0, rect.bottom()));
                        let painter = ui.painter().with_clip_rect(clip);
                        let name_color = if offline { p.faint } else { theme::name_color(id) };
                        let activity = presence.and_then(|pr| pr.activity.as_deref());
                        let status_emoji = presence.and_then(|pr| pr.custom_emoji.as_ref());
                        let ny = if activity.is_some() { rect.center().y - 8.0 } else { rect.center().y };
                        painter.text(pos2(x, ny), Align2::LEFT_CENTER, name, FontId::new(14.5, semibold()), name_color);
                        if let Some(a) = activity {
                            let ay = rect.center().y + 9.0;
                            let mut ax = x;
                            // A custom (image) emoji on a custom status renders before the text.
                            if let Some(se) = status_emoji.filter(|_| settings.load_images) {
                                let ext = if se.animated { "gif" } else { "webp" };
                                let url = format!("https://cdn.discordapp.com/emojis/{}.{ext}?size=32", se.id);
                                if let Some(uri) = images.media(&url, false) {
                                    let erect = Rect::from_center_size(pos2(ax + 7.0, ay), vec2(14.0, 14.0));
                                    egui::Image::from_uri(uri).show_loading_spinner(false).paint_at(ui, erect);
                                }
                                ax += 18.0;
                            }
                            painter.text(pos2(ax, ay), Align2::LEFT_CENTER, a, FontId::proportional(11.5), p.muted);
                        }
                    }
                }
            }
            ui.add_space(12.0);
        });
        if let Some((guild, target)) = moderate {
            self.server_manager.confirm(ui.ctx(), &self.client, guild, target);
        }
    }

    // ------------------------------------------------------------- main area

    fn main_area(&mut self, ui: &mut Ui, settings: &mut Settings, images: &mut Images, look: Look) {
        let p = theme::p();
        let Some(cid) = self.client.open.clone() else {
            if empty_state(ui) {
                self.open_switcher();
            }
            return;
        };
        let (prefix, name) = channel_title(&self.client.store, &cid);
        let can_list = self.in_server_channel();

        egui::Panel::top("channel_header")
            .exact_size(55.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin::symmetric(18, 0)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (badge, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    ui.painter().rect_filled(badge, 9, mix(p.input, p.accent, 0.13));
                    ui.painter().text(badge.center(), Align2::CENTER_CENTER, prefix, FontId::new(18.0, semibold()), p.accent_text());
                    let (title, response) = ui.allocate_exact_size(
                        vec2((ui.available_width() * 0.40).max(48.0), 28.0), Sense::hover(),
                    );
                    let custom = self.client.store.guilds.iter()
                        .find(|guild| guild.channels.iter().any(|channel| channel.id == cid))
                        .and_then(|guild| self.client.store.guild_emojis.get(&guild.id))
                        .map_or(&[][..], Vec::as_slice);
                    crate::emoji::paint_channel_name(ui, images, title, &name, FontId::new(16.0, semibold()), p.strong, custom, look);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
                    response.on_hover_text(&name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Call Lab")
                            .on_hover_text("Open voice and screen sharing").clicked()
                        {
                            self.call_lab_requested = true;
                        }
                        if self.client.store.is_dm(&cid)
                            && !cid.is_empty() && cid.bytes().all(|byte| byte.is_ascii_digit())
                            && ui.small_button("Call in Discord").on_hover_text("Open this conversation in Discord to start or join a call").clicked()
                        {
                            media::open(ui, &format!("https://discord.com/channels/@me/{cid}"));
                        }
                        if !self.client.bot && self.client.store.group_dm(&cid).is_some()
                            && ui.small_button("Group settings").clicked()
                        {
                            self.account_controls.open_group(&mut self.client, &cid);
                        }
                        if can_list {
                            let fits = members_fit(ui);
                            let members = ui.add_enabled_ui(fits, |ui| members_button(ui, fits && settings.show_members)).inner;
                            if fits && members.clicked() {
                                settings.show_members = !settings.show_members;
                            }
                            members.on_disabled_hover_text("Widen the window to see members");
                        }
                        let status = &self.client.status;
                        if !status.is_empty() {
                            let low = status.to_lowercase();
                            let needs_verify = low.contains("captcha") || low.contains("verif") || low.contains("restrict");
                            let bad = needs_verify
                                || status.starts_with("Send failed")
                                || status.starts_with("Couldn't")
                                || status.contains("limit");
                            // When Discord wants verification, point at its own flow.
                            if needs_verify && ui.small_button("Verify in Discord").on_hover_text("Opens Discord so you can complete the check there").clicked() {
                                media::open(ui, "https://discord.com/app");
                            }
                            let color = if bad { p.red } else { p.muted };
                            ui.add(Label::new(RichText::new(status).small().color(color)).truncate());
                        }
                    });
                });
                let r = ui.max_rect();
                ui.painter().hline((r.left() - 18.0)..=(r.right() + 18.0), r.bottom(), Stroke::new(1.0, p.border()));
            });

        let placeholder = format!("Message {prefix}{name}");
        egui::Panel::bottom("composer")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin { left: 16, right: 16, top: 6, bottom: 16 }))
            .show(ui, |ui| self.composer(ui, &placeholder));

        self.message_list(ui, &cid, prefix, &name, settings, images, look);
    }

    fn composer(&mut self, ui: &mut Ui, placeholder: &str) {
        let p = theme::p();
        let id = egui::Id::unique("mimicord-composer");
        // Enter sends, Shift+Enter makes a new line.
        let focused = self.client.bot_form.is_none() && self.component_menu.is_none() && !self.account_controls.is_open() && !self.server_manager.is_open() && self.poll_composer.is_none() && ui.memory(|m| m.has_focus(id));
        if focused && !self.settings_open && self.lightbox.is_none() {
            self.take_pasted_files(ui.ctx());
        }
        if focused
            && let Some((start, end)) = composer_selection(ui.ctx(), &self.input)
            && start == end
            && let Some((range, matches)) = (end == self.input.len()).then(|| self.mention_completions()).flatten()
                .map(|(start, matches)| (start..end, matches)).or_else(|| self.emoji_completions(end))
        {
            let tab = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
            let mut chosen = tab.then_some(0);
            ui.horizontal_wrapped(|ui| {
                for (index, (name, _)) in matches.iter().enumerate() {
                    if ui.small_button(name).on_hover_text("Insert into message").clicked() {
                        chosen = Some(index);
                    }
                }
                ui.label(RichText::new("Tab to insert the first match").small().color(p.faint));
            });
            if let Some(index) = chosen {
                let entry = &matches[index].1;
                let add_space = self.input[range.end..].chars().next()
                    .is_none_or(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '}' | ',' | '.' | '!' | '?'));
                let entry = if add_space { format!("{entry} ") } else { entry.clone() };
                self.insert_composer_text(ui.ctx(), range, &entry);
            }
        }
        let enter = consume_plain_enter(ui, focused);
        let mut clicked_send = false;

        // Reply bar.
        if let Some((_, author)) = self.replying.clone() {
            Frame::new()
                .fill(p.sidebar)
                .corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 })
                .inner_margin(Margin::symmetric(14, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Replying to").small().color(p.muted));
                        ui.label(RichText::new(format!("@{author}")).small().family(semibold()).color(p.strong));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if close_button(ui).on_hover_text("Cancel reply").clicked() {
                                self.replying = None;
                            }
                        });
                    });
                });
        }

        // Attached files, shown as removable chips.
        if !self.pending.is_empty() {
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, (file, size)) in self.pending.iter().enumerate() {
                    let fname = file.name().into_owned();
                    let short: String = if fname.chars().count() > 28 { format!("{}…", fname.chars().take(27).collect::<String>()) } else { fname };
                    Frame::new().fill(p.input).corner_radius(10).inner_margin(Margin { left: 10, right: 4, top: 4, bottom: 4 }).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(short).family(semibold()).color(p.text));
                            ui.label(RichText::new(format!("{:.1} MB", *size as f64 / 1_048_576.0)).small().color(p.faint));
                            if close_button(ui).on_hover_text("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                }
            });
            if let Some(i) = remove {
                self.pending.remove(i);
            }
            ui.add_space(6.0);
        }

        let frame = Frame::new()
            .fill(p.input)
            .stroke(Stroke::new(1.0, if focused { mix(p.border(), p.accent, 0.55) } else { p.border() }))
            .corner_radius(14)
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Left click = quick file upload; right click = media menu.
                    let mut upload_action: Option<UploadMenu> = None;
                    let plus = plus_button(ui).on_hover_text("Upload — right-click for more");
                    if plus.clicked() {
                        upload_action = Some(UploadMenu::AnyFile);
                    }
                    plus.context_menu(|ui| {
                        ui.set_min_width(160.0);
                        if ui.button("📎  Upload a file").clicked() {
                            upload_action = Some(UploadMenu::AnyFile);
                            ui.close();
                        }
                        if ui.button("🖼  Upload image or video").clicked() {
                            upload_action = Some(UploadMenu::Media);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("GIF  Send a GIF").clicked() {
                            upload_action = Some(UploadMenu::Gif);
                            ui.close();
                        }
                        if ui.button("Create poll").clicked() {
                            upload_action = Some(UploadMenu::Poll);
                            ui.close();
                        }
                        if ui.button("😀  Send a sticker").clicked() {
                            upload_action = Some(UploadMenu::Sticker);
                            ui.close();
                        }
                    });
                    match upload_action {
                        Some(UploadMenu::AnyFile) => self.open_file_picker(ui.ctx(), false),
                        Some(UploadMenu::Media) => self.open_file_picker(ui.ctx(), true),
                        Some(UploadMenu::Gif) => {
                            self.sticker_open = false;
                            self.gif_open = true;
                            if self.client.gifs.is_none() {
                                self.client.fetch_gifs();
                            }
                        }
                        Some(UploadMenu::Poll) => {
                            if let Some(channel) = self.client.open.clone() {
                                self.poll_composer = Some(crate::poll::Composer::new(channel));
                                self.gif_open = false;
                                self.sticker_open = false;
                            }
                        }
                        Some(UploadMenu::Sticker) => {
                            self.gif_open = false;
                            self.sticker_open = true;
                        }
                        None => {}
                    }
                    let show_emoji_button = ui.available_width() >= 252.0;
                    let controls_width = if show_emoji_button { 182.0 } else { 140.0 };
                    let w = (ui.available_width() - controls_width).max(40.0);
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.add_space(3.0);
                        ScrollArea::vertical().max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                            let resp = ui.add(
                                TextEdit::multiline(&mut self.input)
                                    .id(id)
                                    .hint_text(RichText::new(placeholder).color(p.faint))
                                    .desired_rows(1)
                                    .desired_width(w)
                                    .frame(Frame::NONE)
                                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
                            );
                            if self.focus_input {
                                resp.request_focus();
                                self.focus_input = false;
                            }
                            // Tell others we're typing while actively editing text.
                            if resp.changed() && !self.input.trim().is_empty() {
                                self.client.typing();
                            }
                        });
                        ui.add_space(3.0);
                    });
                    if show_emoji_button {
                        let emoji = composer_emoji_button(ui, self.emoji_for.as_deref() == Some(""));
                        if emoji.clicked() {
                            self.toggle_composer_emoji(emoji.rect);
                        }
                    }
                    let sticker = sticker_button(ui, self.sticker_open);
                    self.sticker_button = sticker.rect;
                    if sticker.on_hover_text("Stickers").clicked() {
                        self.sticker_open = !self.sticker_open;
                        self.gif_open = false;
                        self.emoji_for = None;
                    }
                    let gif = gif_button(ui, self.gif_open);
                    self.gif_button = gif.rect;
                    if gif.on_hover_text("Saved GIFs").clicked() {
                        self.gif_open = !self.gif_open;
                        self.sticker_open = false;
                        self.emoji_for = None;
                        if self.gif_open && self.client.gifs.is_none() {
                            self.client.fetch_gifs();
                        }
                    }
                    let can_send = !self.input.trim().is_empty() || !self.pending.is_empty();
                    if send_button(ui, can_send).clicked() && can_send {
                        clicked_send = true;
                    }
                });
            });
        self.composer_rect = frame.response.rect;

        if enter || clicked_send {
            let reply_to = self.replying.as_ref().map(|(id, _)| id.clone());
            let sent = if self.pending.is_empty() {
                self.client.send_reply(&self.input, reply_to)
            } else {
                let files = self.pending.drain(..).map(|(file, _)| file).collect();
                self.client.send_with_files(&self.input, files, reply_to)
            };
            if sent {
                self.input.clear();
                self.replying = None;
                self.scroll_to_bottom = true;
                self.focus_input = clicked_send;
            }
        }
    }

    fn mention_completions(&self) -> Option<(usize, Vec<(String, String)>)> {
        let start = self.input.rfind('@')?;
        let query = self.input[start + 1..].to_lowercase();
        if self.input[..start].chars().next_back().is_some_and(|ch| !ch.is_whitespace())
            || query.chars().any(char::is_whitespace)
        {
            return None;
        }
        let store = &self.client.store;
        let channel = self.client.open.as_deref()?;
        let mut candidates = HashSet::new();
        if let Some(messages) = store.messages.get(channel) {
            candidates.extend(messages.iter().map(|message| message.author.id.as_str()));
        }
        if let Some(dm) = store.guilds.first().and_then(|home| home.channels.iter().find(|dm| dm.id == channel)) {
            candidates.extend(dm.recipient_ids.iter().map(String::as_str));
            candidates.extend(dm.recipients.iter().map(|user| user.id.as_str()));
        }
        if let Some(list) = &store.member_list {
            candidates.extend(list.items().filter_map(|item| match item {
                ListItem::Member { id, .. } => Some(id.as_str()),
                _ => None,
            }));
        }
        let mut matches: Vec<_> = candidates.into_iter()
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && store.my_id() != Some(id))
            .filter_map(|id| {
                let name = store.users.get(id)?;
                let username = store.profiles.get(id).map(|user| user.username.as_str()).unwrap_or_default();
                (name.to_lowercase().starts_with(&query) || username.to_lowercase().starts_with(&query))
                    .then(|| (format!("@{name}"), format!("<@{id}>")))
            }).collect();
        matches.sort_unstable();
        matches.truncate(6);
        (!matches.is_empty()).then_some((start, matches))
    }

    fn emoji_completions(&self, cursor: usize) -> Option<(std::ops::Range<usize>, Vec<(String, String)>)> {
        let (range, name) = crate::emoji::shortcode_at(&self.input, cursor)?;
        let query = name.to_ascii_lowercase();
        let channel_id = self.client.open.as_deref()?;
        let mut matches: Vec<_> = self.client.store.emoji_catalog(channel_id)
            .flat_map(|(_, entries)| entries)
            .filter(|emoji| emoji.name.to_ascii_lowercase().starts_with(&query))
            .map(|emoji| (emoji.name.clone(), emoji.message_code()))
            .chain(crate::emoji::unicode_matches(&query, true, 6).into_iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned())))
            .collect();
        matches.sort_by_cached_key(|(name, _)| (name.to_ascii_lowercase() != query, name.to_ascii_lowercase()));
        matches.truncate(6);
        for (name, _) in &mut matches { *name = format!(":{name}:"); }
        (!matches.is_empty()).then_some((range, matches))
    }

    fn insert_composer_text(&mut self, ctx: &egui::Context, range: std::ops::Range<usize>, entry: &str) {
        let after = range.start + entry.len();
        self.input.replace_range(range, entry);
        let id = egui::Id::unique("mimicord-composer");
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let cursor = egui::text::CCursor::new(self.input[..after].chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
        state.store(ctx, id);
        self.focus_input = true;
    }

    fn gif_picker(&mut self, ui: &mut Ui, images: &mut Images, look: Look) {
        let p = theme::p();
        let size = vec2(440.0, 420.0);
        let pos = pos2(self.composer_rect.right() - size.x, self.composer_rect.top() - size.y - 8.0);
        let mut send = None;
        let area = egui::Area::new(ui.make_persistent_id("gif_picker")).order(Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            Frame::new()
                .fill(p.sidebar)
                .corner_radius(14)
                .inner_margin(12)
                .shadow(Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(130) })
                .show(ui, |ui| {
                    ui.set_width(size.x - 24.0);
                    ui.set_height(size.y - 24.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Saved GIFs").family(semibold()).size(16.0).color(p.strong));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Refresh").clicked() {
                                self.client.fetch_gifs();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    Frame::new().fill(p.input).corner_radius(8).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.gif_search)
                                .hint_text(RichText::new("Search your GIFs").color(p.faint))
                                .desired_width(f32::INFINITY)
                                .frame(Frame::NONE),
                        );
                    });
                    ui.add_space(8.0);
                    let query = self.gif_search.to_lowercase();
                    let gifs: Vec<_> = self
                        .client
                        .gifs
                        .iter()
                        .flatten()
                        .filter(|g| query.is_empty() || g.url.to_lowercase().contains(&query))
                        .collect();
                    if self.client.gifs_loading && gifs.is_empty() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Loading your GIFs…").color(p.muted));
                        });
                    } else if let Some(err) = &self.client.gif_error {
                        ui.label(RichText::new(err).color(p.muted));
                    } else if gifs.is_empty() {
                        ui.label(RichText::new("No saved GIFs found. Star GIFs in Discord to see them here.").color(p.muted));
                    }
                    let cols = 3;
                    let gap = 6.0;
                    let tile_w = ((ui.available_width() - 18.0 - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                    let tile = vec2(tile_w, (tile_w * 0.78).round());
                    ui.spacing_mut().item_spacing.y = gap;
                    ScrollArea::vertical().id_salt("saved_gif_grid").auto_shrink(false).show_rows(
                        ui, tile.y, gifs.len().div_ceil(cols), |ui, rows| for row in rows {
                            let start = row * cols;
                            let end = (start + cols).min(gifs.len());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for g in &gifs[start..end] {
                                    let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
                                    ui.painter().rect_filled(rect, 8, p.input);
                                    let hovered = resp.hovered();
                                    match media::gif_url(&g.src).filter(|_| look.images) {
                                        Some(url) => {
                                            if let Some(uri) = images.media(&url, hovered && look.animate) {
                                                egui::Image::from_uri(uri)
                                                    .uv(cover_uv(g.width, g.height, tile))
                                                    .corner_radius(8)
                                                    .show_loading_spinner(false)
                                                    .paint_at(ui, rect);
                                            }
                                        }
                                        None => {
                                            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "GIF", FontId::new(14.0, semibold()), p.faint);
                                        }
                                    }
                                    if hovered {
                                        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                                    }
                                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                        send = Some(g.url.clone());
                                    }
                                }
                            });
                        }
                    );
                });
        });
        let pointer = ui.ctx().pointer_latest_pos().unwrap_or_default();
        if area.response.clicked_elsewhere() && !self.gif_button.contains(pointer) {
            self.gif_open = false;
        }
        if let Some(url) = send {
            if self.client.send(&url) {
                self.scroll_to_bottom = true;
            }
            self.gif_open = false;
        }
    }

    /// Server stickers available in the open conversation.
    fn sticker_picker(&mut self, ui: &mut Ui, images: &mut Images) {
        let p = theme::p();
        let size = vec2(420.0, 400.0);
        let pos = pos2(self.composer_rect.right() - size.x, self.composer_rect.top() - size.y - 8.0);

        let Some(channel_id) = self.client.open.as_deref() else { return };
        let query = self.sticker_search.trim().to_lowercase();

        let mut send = None;
        let area = egui::Area::new(ui.make_persistent_id("sticker_picker")).order(Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            Frame::new()
                .fill(p.sidebar)
                .corner_radius(14)
                .inner_margin(12)
                .shadow(Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(130) })
                .show(ui, |ui| {
                    ui.set_width(size.x - 24.0);
                    ui.set_height(size.y - 24.0);
                    ui.label(RichText::new("Stickers").family(semibold()).size(16.0).color(p.strong));
                    ui.add_space(6.0);
                    Frame::new().fill(p.input).corner_radius(8).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.sticker_search)
                                .hint_text(RichText::new("Search stickers or servers").color(p.faint))
                                .desired_width(f32::INFINITY)
                                .frame(Frame::NONE),
                        );
                    });
                    ui.add_space(8.0);
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        let cols = 4;
                        let gap = 8.0;
                        let tile_w = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                        let tile = vec2(tile_w, tile_w);
                        let mut found = false;
                        for (server, stickers) in self.client.store.sticker_catalog(channel_id) {
                            let server_matches = server.name.to_lowercase().contains(&query);
                            let shown: Vec<_> = stickers.filter(|sticker| server_matches || sticker.name.to_lowercase().contains(&query)).collect();
                            if shown.is_empty() {
                                continue;
                            }
                            found = true;
                            ui.label(RichText::new(&server.name).family(semibold()).color(p.muted));
                            for row in shown.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    for sticker in row {
                                        let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
                                        if !ui.is_rect_visible(rect) {
                                            continue;
                                        }
                                        if resp.hovered() {
                                            ui.painter().rect_filled(rect, 8, p.hover);
                                        }
                                        let url = media::sticker_image_url(&sticker.id, sticker.format_type);
                                        match url.and_then(|url| images.media(&url, false)) {
                                            Some(uri) => egui::Image::from_uri(uri).show_loading_spinner(false).paint_at(ui, rect.shrink(6.0)),
                                            None => {
                                                ui.painter().with_clip_rect(rect.shrink(4.0)).text(rect.center(), Align2::CENTER_CENTER,
                                                    &sticker.name, FontId::proportional(11.0), p.muted);
                                            }
                                        }
                                        if resp.on_hover_text(&sticker.name).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                            send = Some(sticker.id.clone());
                                        }
                                    }
                                });
                                ui.add_space(gap);
                            }
                        }
                        if !found {
                            let message = if query.is_empty() { "No stickers available in this chat." } else { "No matching stickers." };
                            ui.label(RichText::new(message).color(p.muted));
                        }
                    });
                });
        });
        let pointer = ui.ctx().pointer_latest_pos().unwrap_or_default();
        if area.response.clicked_elsewhere() && !self.sticker_button.contains(pointer) {
            self.sticker_open = false;
        }
        if let Some(id) = send {
            if self.client.send_sticker(id) {
                self.scroll_to_bottom = true;
            }
            self.sticker_open = false;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn message_list(
        &mut self,
        ui: &mut Ui,
        cid: &str,
        prefix: &str,
        name: &str,
        settings: &Settings,
        images: &mut Images,
        look: Look,
    ) {
        let p = theme::p();
        let store = &self.client.store;
        let loading = self.client.loading.contains(cid);
        let exhausted = store.exhausted.contains(cid);
        let me = store.my_id();
        let guild_id = self.guild.as_deref().unwrap_or(DM_ID);
        let channel = store.guilds.iter().find(|guild| guild.id == guild_id)
            .and_then(|guild| {
                let channel = guild.component_channels().find(|channel| channel.id == cid)?;
                if matches!(channel.kind, 10..=12) {
                    let parent = channel.parent_id.as_deref()?;
                    guild.component_channels().find(|channel| channel.id == parent)
                } else {
                    Some(channel)
                }
            });
        let can_delete = self.server_manager.can_offer_delete(guild_id, channel);
        let has_msgs = store.messages.contains_key(cid);
        let scroll_to_bottom = self.scroll_to_bottom && self.jump_to_message.is_none();
        let jump_message = self.jump_to_message.as_ref().map(|(message, _)| message.as_str());
        let mut jumped = false;
        let scroll_page = std::mem::take(&mut self.scroll_page);
        let today = Local::now().date_naive();
        let compact = settings.layout == MessageLayout::Compact;
        let mut want_older = false;
        let mut row_action: Option<RowAction> = None;
        let previous_hover = self.hovered_message.take();
        let mut hovered_message = None;
        let previous_anchor = self.history_anchor.take();
        let mut next_anchor = None;

        ScrollArea::vertical().id_salt(cid).stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
            autoscroll(ui, cid, &mut self.auto_scroll);
            if scroll_page != 0.0 {
                ui.scroll_with_delta(vec2(0.0, scroll_page * ui.clip_rect().height() * 0.85));
            }
            let full = ui.max_rect();
            let (row_left, row_right) = (full.left() + 6.0, full.right() - 10.0);
            ui.set_max_width(ui.available_width() - 16.0);
            ui.add_space(16.0);
            let Some(msgs) = store.messages.get(cid) else {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.spinner();
                    ui.label(RichText::new("Loading messages…").color(p.muted));
                });
                return;
            };

            ui.horizontal(|ui| {
                ui.add_space(18.0);
                if exhausted {
                    ui.vertical(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 32.0, p.selected);
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, prefix, FontId::new(32.0, semibold()), p.strong);
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("Welcome to {prefix}{name}")).size(26.0).family(semibold()).color(p.strong));
                        ui.label(RichText::new("This is the very beginning of the conversation.").color(p.muted));
                    });
                } else if loading {
                    ui.spinner();
                    ui.label(RichText::new("Loading older messages…").color(p.muted));
                } else if ui.button("Load older messages").clicked() {
                    want_older = true;
                }
            });

            let oldest = msgs.front().map(|message| message.id.as_str());
            let restore = previous_anchor.as_ref().filter(|anchor| {
                jump_message.is_none() && !scroll_to_bottom
                    && oldest.is_some_and(|oldest| anchor.needs_restore(cid, oldest))
            });
            let viewport = ui.clip_rect();
            let editing = self.editing.clone();
            let mut prev: Option<(&str, i64)> = None;
            let mut prev_day: Option<NaiveDate> = None;
            for m in msgs {
                let local = ui.ctx().memory_mut(|memory| *memory.caches.cache::<TimestampCache>()
                    .get(m.timestamp.as_str()));
                let ts = local.map(|t| t.timestamp()).unwrap_or(0);
                let day = local.map(|t| t.date_naive());
                let new_day = day.is_some() && day != prev_day;
                if new_day {
                    date_divider(ui, day.unwrap_or_default(), today);
                    prev_day = day;
                }
                let new_group = new_day
                    || m.referenced_message.is_some()
                    || match prev {
                        Some((author, t)) => author != m.author.id || ts - t > GROUP_SECS,
                        None => true,
                    };
                prev = Some((m.author.id.as_str(), ts));
                let text = visible_text(m);
                let name_color = if Some(m.author.id.as_str()) == me { p.strong } else { theme::name_color(&m.author.id) };
                let compact_time = (compact && settings.show_timestamps)
                    .then(|| local.map(|t| t.format("%H:%M").to_string()).unwrap_or_default());
                let mine = Some(m.author.id.as_str()) == me;
                let editing_this = editing.as_ref().map(|(id, _)| id == &m.id).unwrap_or(false);

                if new_group && !compact {
                    ui.add_space(12.0);
                }
                // Reserve a background slot so the hover highlight sits behind the message.
                let bg = ui.painter().add(Shape::Noop);
                let top = ui.cursor().top();

                if let Some(r) = &m.referenced_message {
                    media::reply_preview(ui, r, if compact { 18.0 } else { 36.0 });
                }

                let mut react_click = None;
                if editing_this {
                    // Inline editor replaces the message body.
                    let indent = if compact { 18.0 } else { 18.0 + 40.0 + 6.0 + 8.0 };
                    ui.horizontal_top(|ui| {
                        ui.add_space(indent);
                        ui.vertical(|ui| {
                            if let Some((_, draft)) = self.editing.as_mut() {
                                let save = Frame::new().fill(p.input).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                                    let id = ui.make_persistent_id(("edit_message", &m.id));
                                    let focused = self.client.bot_form.is_none() && self.component_menu.is_none() && !self.account_controls.is_open() && !self.server_manager.is_open() && self.poll_composer.is_none() && ui.memory(|memory| memory.has_focus(id));
                                    let save = consume_plain_enter(ui, focused);
                                    let edit = ui.add(
                                        TextEdit::multiline(draft)
                                            .id(id)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(1)
                                            .frame(Frame::NONE)
                                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
                                    );
                                    if self.focus_edit {
                                        edit.request_focus();
                                        edit.scroll_to_me(Some(Align::Center));
                                        self.focus_edit = false;
                                    }
                                    save
                                }).inner;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("escape to cancel • enter to save").small().color(p.faint));
                                    if ui.small_button("Save").clicked() || save {
                                        row_action = Some(RowAction::Edit { message_id: m.id.clone(), content: draft.clone() });
                                    }
                                    if ui.small_button("Cancel").clicked() {
                                        row_action = Some(RowAction::StartEdit { message_id: String::new(), content: String::new() });
                                    }
                                });
                            }
                        });
                    });
                } else if compact {
                    react_click = compact_message(
                        ui, m, &text, name_color, compact_time.as_deref(),
                        images, look, store,
                    );
                } else if new_group {
                    ui.horizontal_top(|ui| {
                        ui.add_space(18.0);
                        let uri = images.avatar(&m.author.id, m.author.avatar.as_deref());
                        let profile_avatar = avatar(ui, uri, settings.round_avatars, m.author.display(), &m.author.id, 40.0)
                            .interact(Sense::click());
                        crate::profile::show(
                            &profile_avatar, images, &m.author.id, m.author.display(), Some(&m.author.username),
                            m.author.avatar.as_deref(), store,
                        );
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let name = ui.add(Label::new(RichText::new(m.author.display()).family(semibold()).color(name_color)).sense(Sense::click()));
                                crate::profile::show(
                                    &name, images, &m.author.id, m.author.display(), Some(&m.author.username),
                                    m.author.avatar.as_deref(), store,
                                );
                                if let Some(identity) = store.server_identity(&m.author.id) {
                                    server_tag(ui, images, store, identity);
                                }
                                if settings.show_timestamps {
                                    let when = local.map(|t| friendly_time(t, today)).unwrap_or_default();
                                    ui.label(RichText::new(when).small().color(p.faint));
                                }
                                if m.edited_timestamp.is_some() {
                                    ui.label(RichText::new("(edited)").small().color(p.faint));
                                }
                            });
                            react_click = message_body(ui, m, &text, images, look, store);
                        });
                    });
                } else {
                    ui.horizontal_top(|ui| {
                        ui.add_space(18.0 + 40.0 + 6.0 + 8.0);
                        ui.vertical(|ui| react_click = message_body(ui, m, &text, images, look, store));
                    });
                }
                if let Some((emoji, add)) = react_click {
                    row_action = Some(RowAction::React { message_id: m.id.clone(), emoji, add });
                }

                let rect = Rect::from_min_max(pos2(row_left, top - 2.0), pos2(row_right, ui.min_rect().bottom() + 2.0));
                if let Some(oldest) = oldest {
                    let offset = rect.top() - viewport.top();
                    if let Some(anchor) = restore.filter(|anchor| anchor.message == m.id) {
                        ui.scroll_with_delta_animation(
                            vec2(0.0, anchor.from_viewport_top - offset), egui::style::ScrollAnimation::none(),
                        );
                        next_anchor = Some(HistoryAnchor {
                            channel: cid.to_owned(), oldest: oldest.to_owned(), message: m.id.clone(),
                            from_viewport_top: anchor.from_viewport_top,
                        });
                    } else if next_anchor.is_none() && rect.intersects(viewport) {
                        next_anchor = Some(HistoryAnchor {
                            channel: cid.to_owned(), oldest: oldest.to_owned(), message: m.id.clone(),
                            from_viewport_top: offset,
                        });
                    }
                }
                if jump_message == Some(m.id.as_str()) {
                    ui.scroll_to_rect(rect, Some(Align::Center));
                    jumped = true;
                }
                // Right-click anywhere on the row for the same actions as the toolbar.
                let row_resp = ui.interact(rect, ui.make_persistent_id(("msgrow", &m.id)), Sense::hover());
                row_resp.container_context_menu(|ui| {
                    ui.set_min_width(170.0);
                    if ui.button("↩  Reply").clicked() {
                        row_action = Some(RowAction::Reply { message_id: m.id.clone(), author: m.author.display().to_string() });
                        ui.close();
                    }
                    if ui.button("😀  Add reaction").clicked() {
                        row_action = Some(RowAction::OpenEmoji { message_id: m.id.clone(), anchor: rect });
                        ui.close();
                    }
                    if !text.is_empty() && ui.button("📋  Copy text").clicked() {
                        ui.ctx().copy_text(m.content.clone());
                        ui.close();
                    }
                    if ui.button("🔗  Copy message link").clicked() {
                        ui.ctx().copy_text(message_link(store, m));
                        ui.close();
                    }
                    if (!m.components.is_empty() || m.poll.is_some()) && ui.button("Open message in Discord").clicked() {
                        media::open(ui, &message_link(store, m));
                        ui.close();
                    }
                    let guild = m.guild_id.as_deref().unwrap_or(guild_id);
                    if mine || can_delete { ui.separator(); }
                    if mine && ui.button("✏  Edit message").clicked() {
                        row_action = Some(RowAction::StartEdit { message_id: m.id.clone(), content: m.content.clone() });
                        ui.close();
                    }
                    if (mine || can_delete) && ui.button(RichText::new("🗑  Delete message").color(p.red)).clicked() {
                        row_action = Some(RowAction::Delete { message_id: m.id.clone() });
                        ui.close();
                    }
                    if let Some(target) = self.server_manager.member_menu(ui, guild, &m.author.id, m.author.display(), me) {
                        row_action = Some(RowAction::Moderate { guild: guild.to_owned(), target });
                    }
                });
                let over_toolbar = previous_hover.as_deref() == Some(m.id.as_str())
                    && ui.input(|i| i.pointer.hover_pos().is_some_and(|pointer| {
                        ui.clip_rect().contains(pointer) && message_toolbar_rect(ui, rect, mine).contains(pointer)
                    }));
                let hovered = ui.rect_contains_pointer(rect) || over_toolbar;
                let pinged = !mine && (m.mention_everyone || me.is_some_and(|id| {
                    m.mentions.iter().any(|user| user.id == id)
                }));
                if pinged {
                    let background = if hovered { p.hover } else { p.bg };
                    ui.painter().set(bg, Shape::Vec(vec![
                        Shape::rect_filled(rect, 6, mix(background, p.yellow, 0.13)),
                        Shape::line_segment(
                            [pos2(rect.left() + 2.0, rect.top() + 4.0), pos2(rect.left() + 2.0, rect.bottom() - 4.0)],
                            Stroke::new(2.0, p.yellow),
                        ),
                    ]));
                }
                if hovered && !editing_this && hovered_message.is_none() {
                    hovered_message = Some(m.id.clone());
                    if !pinged { ui.painter().set(bg, Shape::rect_filled(rect, 6, p.hover)); }
                    if !compact && !new_group && settings.show_timestamps {
                        ui.painter().text(
                            pos2(row_left + 14.0, top + 10.0),
                            Align2::LEFT_CENTER,
                            local.map(|t| t.format("%H:%M").to_string()).unwrap_or_default(),
                            FontId::proportional(11.0),
                            p.faint,
                        );
                    }
                    // Floating action toolbar at the message's top-right.
                    if let Some(act) = message_toolbar(ui, rect, &m.id, m.author.display(), &text, &m.content, mine) {
                        row_action = Some(act);
                    }
                }
            }

            // "X is typing…" row.
            let typers = store.typing_names(cid);
            if !typers.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    typing_dots(ui);
                    ui.label(RichText::new(typing_text(&typers)).small().color(p.muted));
                });
            }

            ui.add_space(18.0);
            if scroll_to_bottom {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
        });
        self.hovered_message = hovered_message;
        self.history_anchor = next_anchor;
        if jumped {
            self.jump_to_message = None;
        }

        if has_msgs {
            self.scroll_to_bottom = false;
        }
        if want_older {
            self.client.fetch_older();
        }
        if let Some(act) = row_action {
            self.apply_row_action(ui.ctx(), act);
        }
    }

    fn apply_row_action(&mut self, ctx: &egui::Context, act: RowAction) {
        let Some(cid) = self.client.open.clone() else { return };
        match act {
            RowAction::React { message_id, emoji, add } => self.client.react(cid, message_id, emoji, add),
            RowAction::Reply { message_id, author } => {
                self.replying = Some((message_id, author));
                self.editing = None;
                self.focus_input = true;
            }
            RowAction::StartEdit { message_id, content } => {
                self.editing = if message_id.is_empty() { None } else { Some((message_id, content)) };
                self.focus_edit = self.editing.is_some();
                self.replying = None;
            }
            RowAction::Edit { message_id, content } => {
                self.editing = None;
                let trimmed = content.trim();
                if trimmed.is_empty() {
                    self.client.delete(cid, message_id);
                } else {
                    self.client.edit(message_id, trimmed.to_string());
                }
            }
            RowAction::Delete { message_id } => {
                if let Some(message) = self.client.store.messages.get(&cid).and_then(|messages| messages.iter().find(|message| message.id == message_id)) {
                    let author = message.author.display().to_owned();
                    let own = self.client.store.my_id() == Some(message.author.id.as_str());
                    let guild = message.guild_id.as_deref().or(self.guild.as_deref()).unwrap_or(DM_ID).to_owned();
                    self.server_manager.confirm(ctx, &self.client, guild, crate::server_manager::Target::Message { channel: cid, id: message_id, author, own });
                }
            }
            RowAction::Moderate { guild, target } => {
                self.server_manager.confirm(ctx, &self.client, guild, target);
            }
            RowAction::OpenEmoji { message_id, anchor } => {
                self.emoji_for = Some(message_id);
                self.emoji_anchor = anchor;
                self.emoji_search.clear();
                self.emoji_focus = true;
            }
        }
    }

    /// The emoji picker, used for adding a reaction to `emoji_for`.
    fn emoji_picker(&mut self, ui: &mut Ui, images: &mut Images) {
        let p = theme::p();
        let size = vec2(360.0, 380.0);
        let a = self.emoji_anchor;
        let screen = ui.ctx().content_rect();
        // Prefer above the anchor; flip below if there's no room.
        let mut pos = pos2(a.left().min(screen.right() - size.x - 8.0), a.top() - size.y - 6.0);
        if pos.y < screen.top() + 8.0 {
            pos.y = a.bottom() + 6.0;
        }
        pos.x = pos.x.max(screen.left() + 8.0);

        let Some(channel_id) = self.client.open.as_deref() else { return };
        let for_message = self.emoji_for.as_deref() == Some("");

        let mut chosen: Option<String> = None;
        let area = egui::Area::new(ui.make_persistent_id("emoji_picker"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(p.sidebar)
                    .corner_radius(12)
                    .inner_margin(10)
                    .shadow(Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(130) })
                    .show(ui, |ui| {
                        ui.set_width(size.x - 20.0);
                        ui.set_height(size.y - 20.0);
                        Frame::new().fill(p.input).corner_radius(8).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                            let r = ui.add(
                                TextEdit::singleline(&mut self.emoji_search)
                                    .hint_text(RichText::new("Search emoji or servers").color(p.faint))
                                    .desired_width(f32::INFINITY)
                                    .frame(Frame::NONE),
                            );
                            if std::mem::take(&mut self.emoji_focus) { r.request_focus(); }
                        });
                        let query = self.emoji_search.trim().trim_matches(':').to_lowercase();
                        ui.add_space(6.0);
                        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                            let per_row = 8;
                            let cell = 34.0;
                            let mut found = false;
                            for (server, emojis) in self.client.store.emoji_catalog(channel_id) {
                                let server_matches = server.name.to_lowercase().contains(&query);
                                let custom: Vec<_> = emojis.filter(|emoji| server_matches || emoji.name.to_lowercase().contains(&query)).collect();
                                if custom.is_empty() {
                                    continue;
                                }
                                found = true;
                                ui.label(RichText::new(&server.name).family(semibold()).color(p.muted));
                                emoji_grid(ui, custom.len(), per_row, cell, |ui, i, rect| {
                                    let emoji = custom[i];
                                    let glyph = crate::emoji::Glyph::Custom { id: &emoji.id, animated: emoji.animated, name: &emoji.name };
                                    glyph.paint(ui, images, rect.shrink(4.0), Look { images: true, animate: false });
                                    glyph.title()
                                }, |i| {
                                    let emoji = custom[i];
                                    if for_message { emoji.message_code() } else { format!("{}:{}", emoji.name, emoji.id) }
                                }, &mut chosen);
                                ui.add_space(6.0);
                            }
                            if !query.is_empty() {
                                let unicode_query = query.replace(' ', "_");
                                let unicode = crate::emoji::unicode_matches(&unicode_query, false, 64);
                                if !unicode.is_empty() {
                                    ui.label(RichText::new("Emoji").family(semibold()).color(p.muted));
                                    emoji_grid(ui, unicode.len(), per_row, cell, |ui, i, rect| {
                                        let (name, emoji) = unicode[i];
                                        paint_unicode_emoji(ui, images, rect, emoji);
                                        name.to_string()
                                    }, |i| unicode[i].1.to_string(), &mut chosen);
                                } else if !found {
                                    ui.label(RichText::new("No matching emoji.").color(p.muted));
                                }
                                return;
                            }
                            for (cat, list) in crate::emoji::CATEGORIES {
                                ui.label(RichText::new(cat.to_uppercase()).size(10.5).family(semibold()).color(p.faint));
                                emoji_grid(ui, list.len(), per_row, cell, |ui, i, rect| {
                                    paint_unicode_emoji(ui, images, rect, list[i])
                                }, |i| list[i].to_string(), &mut chosen);
                                ui.add_space(6.0);
                            }
                        });
                    });
            });

        let pointer = ui.ctx().pointer_latest_pos().unwrap_or_default();
        if area.response.clicked_elsewhere() && !self.emoji_anchor.contains(pointer) {
            self.emoji_for = None;
        }
        if let Some(emoji) = chosen
            && let (Some(cid), Some(msg)) = (self.client.open.clone(), self.emoji_for.take())
        {
            if msg.is_empty() {
                let (start, end) = composer_selection(ui.ctx(), &self.input)
                    .unwrap_or((self.input.len(), self.input.len()));
                self.insert_composer_text(ui.ctx(), start..end, &emoji);
            } else {
                self.client.react(cid, msg, emoji, true);
            }
        }
    }
}

fn composer_selection(ctx: &egui::Context, draft: &str) -> Option<(usize, usize)> {
    let id = egui::Id::unique("mimicord-composer");
    let [start, end] = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?.sorted_cursors();
    let to_byte = |cursor: egui::text::CCursor| draft.char_indices().nth(cursor.index.0)
        .map_or(draft.len(), |(offset, _)| offset);
    Some((to_byte(start), to_byte(end)))
}

fn paint_unicode_emoji(ui: &Ui, images: &mut Images, rect: Rect, emoji: &str) -> String {
    if let Some(glyph) = crate::emoji::unicode_glyph(emoji) {
        glyph.paint(ui, images, rect.shrink(5.0), Look { images: true, animate: false });
        glyph.title()
    } else {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, emoji, FontId::proportional(20.0), theme::p().text);
        emoji.to_owned()
    }
}

/// Lays out an emoji grid; `draw` paints cell `i` and returns its hover name,
/// `api` gives the reaction string. Clicking sets `chosen`.
fn emoji_grid(
    ui: &mut Ui,
    count: usize,
    per_row: usize,
    cell: f32,
    mut draw: impl FnMut(&mut Ui, usize, Rect) -> String,
    api: impl Fn(usize) -> String,
    chosen: &mut Option<String>,
) {
    let p = theme::p();
    let mut i = 0;
    while i < count {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for _ in 0..per_row {
                if i >= count {
                    break;
                }
                let (rect, resp) = ui.allocate_exact_size(vec2(cell, cell), Sense::click());
                if !ui.is_rect_visible(rect) {
                    i += 1;
                    continue;
                }
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 6, p.hover);
                }
                let name = draw(ui, i, rect);
                let r = resp.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand);
                if r.clicked() {
                    *chosen = Some(api(i));
                }
                i += 1;
            }
        });
    }
}

// ------------------------------------------------------------------ widgets

fn settings_sheen(rect: Rect, palette: theme::Palette) -> Shape {
    let gloss = theme::mix(palette.accent, Color32::WHITE, 0.52);
    let top = rect.top() - 15.0;
    let middle = (top + 165.0).min(rect.bottom());
    let left = rect.left() - 10.0;
    let right = rect.right() + 10.0;
    let mut mesh = egui::Mesh::default();
    let tint = |alpha| Color32::from_rgba_unmultiplied(gloss.r(), gloss.g(), gloss.b(), alpha);
    let strength = if palette.light { 54 } else { 38 };
    for (y, colors) in [(top, [tint(0), tint(strength), tint(0)]), (middle, [tint(0); 3])] {
        for (x, color) in [(left, colors[0]), (rect.center().x, colors[1]), (right, colors[2])] {
            mesh.colored_vertex(pos2(x, y), color);
        }
    }
    mesh.add_triangle(0, 1, 3);
    mesh.add_triangle(1, 4, 3);
    mesh.add_triangle(1, 2, 4);
    mesh.add_triangle(2, 5, 4);
    Shape::mesh(mesh)
}

fn card_frame() -> Frame {
    let p = theme::p();
    Frame::new().fill(p.sidebar).stroke(Stroke::new(1.0, p.border())).corner_radius(16)
}

fn switcher_button(ui: &mut Ui, shortcut: Option<&str>) -> Response {
    let p = theme::p();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let paint = ui.painter();
    let icon = rect.left_center() + vec2(16.0, -1.0);
    let stroke = Stroke::new(1.35, p.accent_text());
    paint.rect_filled(rect, 9, if response.hovered() { p.selected } else { p.input });
    paint.rect_stroke(rect, 9, Stroke::new(1.0, p.border()), egui::StrokeKind::Inside);
    paint.circle_stroke(icon, 4.5, stroke);
    paint.line_segment([icon + vec2(3.0, 3.0), icon + vec2(6.5, 6.5)], stroke);
    paint.text(rect.left_center() + vec2(29.0, 0.0), Align2::LEFT_CENTER, "Find a chat", FontId::proportional(13.0), p.text);
    if rect.width() >= 172.0 && let Some(shortcut) = shortcut {
        let right = rect.right_center() - vec2(10.0, 0.0);
        let clip = Rect::from_min_max(rect.min + vec2(94.0, 0.0), rect.max);
        paint.with_clip_rect(clip).text(right, Align2::RIGHT_CENTER, shortcut, FontId::proportional(11.0), p.faint);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Find a chat"));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn empty_state(ui: &mut Ui) -> bool {
    let p = theme::p();
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 100.0).max(20.0));
        ui.add(egui::Image::from_uri(LOGO_URI).fit_to_exact_size(vec2(72.0, 72.0)).corner_radius(18));
        ui.add_space(16.0);
        ui.label(RichText::new("Choose a conversation").size(23.0).family(semibold()).color(p.strong));
        ui.add_space(8.0);
        ui.add(egui::Button::new(RichText::new("Find a chat").family(semibold()).color(p.accent_ink()))
            .fill(p.accent)).clicked()
    }).inner
}

/// Message text to show. A bare link that became a GIF or image preview is
/// hidden, like Discord does.
fn next_id<'a>(ids: &[&'a str], active: Option<&str>, forward: bool) -> Option<&'a str> {
    let current = ids.iter().position(|id| Some(*id) == active);
    match (current, forward) {
        (Some(index), true) => ids.get(index + 1).or_else(|| ids.first()).copied(),
        (Some(index), false) => ids.get(index.checked_sub(1).unwrap_or(ids.len() - 1)).copied(),
        (None, true) => ids.first().copied(),
        (None, false) => ids.last().copied(),
    }
}

fn visible_text(m: &Message) -> Cow<'_, str> {
    let trimmed = m.content.trim();
    let only_media_link = !trimmed.is_empty()
        && !trimmed.contains(char::is_whitespace)
        && m.embeds.iter().any(|e| matches!(e.kind.as_str(), "gifv" | "image") && e.url.as_deref() == Some(trimmed));
    if only_media_link {
        Cow::Borrowed("")
    } else {
        boost_announcement(m).map_or_else(|| Cow::Borrowed(m.content.as_str()), Cow::Owned)
    }
}

#[derive(Default)]
struct ParseTimestamp;

impl egui::cache::ComputerMut<&str, Option<DateTime<Local>>> for ParseTimestamp {
    fn compute(&mut self, value: &str) -> Option<DateTime<Local>> {
        DateTime::parse_from_rfc3339(value).ok().map(|time| time.with_timezone(&Local))
    }
}

type TimestampCache = egui::cache::FrameCache<Option<DateTime<Local>>, ParseTimestamp>;

fn friendly_time(t: DateTime<Local>, today: NaiveDate) -> String {
    let d = t.date_naive();
    if d == today {
        t.format("Today at %H:%M").to_string()
    } else if today.pred_opt() == Some(d) {
        t.format("Yesterday at %H:%M").to_string()
    } else {
        t.format("%d/%m/%Y %H:%M").to_string()
    }
}

fn date_divider(ui: &mut Ui, day: NaiveDate, today: NaiveDate) {
    let p = theme::p();
    let label = if day == today {
        "Today".to_string()
    } else if today.pred_opt() == Some(day) {
        "Yesterday".to_string()
    } else {
        day.format("%B %-d, %Y").to_string()
    };
    ui.add_space(18.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(label, FontId::new(12.0, semibold()), p.faint);
    let (w, h) = (galley.size().x, galley.size().y);
    let (cx, cy) = (rect.center().x, rect.center().y);
    painter.hline((rect.left() + 18.0)..=(rect.right() - 6.0), cy, Stroke::new(1.0, p.border()));
    let pill = Rect::from_center_size(rect.center(), vec2(w + 22.0, h + 6.0));
    painter.rect_filled(pill, 8, p.input);
    painter.rect_stroke(pill, 8, Stroke::new(1.0, p.border()), egui::StrokeKind::Inside);
    painter.galley(pos2(cx - w / 2.0, cy - h / 2.0), galley, p.faint);
    ui.add_space(2.0);
}

type ReactionClick = Option<(String, bool)>;

fn message_body(ui: &mut Ui, m: &Message, text: &str, images: &mut Images, look: Look, store: &Store) -> ReactionClick {
    message_text(ui, m, text, images, look, store);
    extras(ui, m, images, look, store)
}

fn message_text(ui: &mut Ui, message: &Message, text: &str, images: &mut Images, look: Look, store: &Store) {
    if text.is_empty() {
        return;
    }
    if matches!(message.kind, 8..=11) {
        ui.label(RichText::new(text).color(theme::p().strong));
        return;
    }
    if look.images
        && message.edited_timestamp.is_none()
        && let Some(emojis) = crate::emoji::emoji_message(&message.content)
    {
        ui.horizontal_wrapped(|ui| {
            for emoji in emojis {
                let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                emoji.paint(ui, images, rect, look);
                if response.hovered() { response.on_hover_text(emoji.title()); }
            }
        });
        return;
    }
    crate::message_text::show(ui, message, text, images, look, store);
}


fn component_choices(store: &Store, channel_id: &str, component: &mimicord::model::MessageComponent)
    -> Vec<mimicord::model::ComponentOption>
{
    if component.kind == 3 {
        return component.options.clone();
    }
    let mut options = Vec::new();
    let mut add = |label: &str, value: &str, prefix: &str| {
        if mimicord::model::sf(value) != 0 {
            options.push(mimicord::model::ComponentOption {
                label: format!("{prefix}{label}"), value: value.to_owned(), description: None, default: false,
            });
        }
    };
    let guild = store.guilds.iter().find(|guild| guild.channels.iter().any(|channel| channel.id == channel_id));
    if matches!(component.kind, 5 | 7) {
        if let Some(me) = &store.me {
            add(me.display(), &me.id, "@");
        }
        if let Some(guild) = guild {
            if guild.id == DM_ID {
                if let Some(channel) = guild.channels.iter().find(|channel| channel.id == channel_id) {
                    for user in &channel.recipients {
                        add(user.display(), &user.id, "@");
                    }
                    for id in &channel.recipient_ids {
                        if let Some(name) = store.users.get(id) {
                            add(name, id, "@");
                        }
                    }
                }
            } else if let Some(members) = &store.member_list {
                for item in members.items() {
                    if let ListItem::Member { id, name, .. } = item {
                        add(name, id, "@");
                    }
                }
            }
        }
        if let Some(messages) = store.messages.get(channel_id) {
            for message in messages {
                add(message.author.display(), &message.author.id, "@");
            }
        }
    }
    if let Some(guild) = guild.filter(|guild| guild.id != DM_ID) {
        if matches!(component.kind, 6 | 7)
            && let Some(roles) = store.roles.get(&guild.id)
        {
            for (id, name) in roles {
                if id != &guild.id {
                    add(name, id, "@");
                }
            }
        }
        if component.kind == 8 {
            for channel in guild.component_channels() {
                if !channel.is_obfuscated()
                    && (component.channel_types.is_empty() || component.channel_types.contains(&channel.kind))
                {
                    add(channel.label(), &channel.id, "#");
                }
            }
        }
    }
    let mut seen = HashSet::new();
    options.retain(|option| seen.insert(option.value.clone()));
    options.sort_by_key(|option| option.label.to_lowercase());
    options
}


fn message_link(store: &Store, message: &Message) -> String {
    let guild = store.guilds.iter().find(|g| g.id != DM_ID && g.channels.iter().any(|c| c.id == message.channel_id))
        .map_or("@me", |g| g.id.as_str());
    format!("https://discord.com/channels/{guild}/{}/{}", message.channel_id, message.id)
}

/// Attachments, embeds, stickers and reactions, shown under the text.
/// Returns a reaction chip click, if any.
fn extras(ui: &mut Ui, m: &Message, images: &mut Images, look: Look, store: &Store) -> ReactionClick {
    for a in &m.attachments {
        ui.add_space(4.0);
        media::attachment(ui, images, look, a);
    }
    if let Some(poll) = &m.poll {
        crate::poll::show(ui, m, poll, images, look, store.me.as_ref().is_some_and(|user| !user.bot));
    }
    for e in &m.embeds {
        ui.add_space(4.0);
        media::embed(ui, images, look, e, store);
    }
    for s in &m.sticker_items {
        media::sticker(ui, images, look, s);
    }
    if !m.components.is_empty() {
        ui.add_space(4.0);
        if let Some(component) = media::message_components(ui, &m.components) {
            let button = PressedMessageButton { channel: m.channel_id.clone(), message: m.id.clone(), component: Some(component) };
            ui.data_mut(|data| data.insert_temp(message_button_id(), button));
        }
    }
    media::reactions(ui, images, look, &m.reactions)
}

/// One line per message: `12:34  name  text`.
#[allow(clippy::too_many_arguments)]
fn compact_message(
    ui: &mut Ui,
    m: &Message,
    text: &str,
    name_color: Color32,
    time: Option<&str>,
    images: &mut Images,
    look: Look,
    store: &Store,
) -> ReactionClick {
    Frame::new()
        .inner_margin(Margin { left: 18, right: 0, top: 2, bottom: 2 })
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(time) = time {
                    ui.label(RichText::new(time).small().color(theme::p().faint));
                }
                let name = ui.add(Label::new(RichText::new(m.author.display()).family(semibold()).color(name_color)).sense(Sense::click()));
                crate::profile::show(
                    &name, images, &m.author.id, m.author.display(), Some(&m.author.username),
                    m.author.avatar.as_deref(), store,
                );
                if let Some(identity) = store.server_identity(&m.author.id) {
                    server_tag(ui, images, store, identity);
                }
                message_text(ui, m, text, images, look, store);
            });
            extras(ui, m, images, look, store)
        })
        .inner
}

/// Animated three-dot "typing" glyph.
fn typing_dots(ui: &mut Ui) {
    let p = theme::p();
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 14.0), Sense::hover());
    let t = ui.input(|i| i.time) as f32;
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    for i in 0..3 {
        let phase = t * 4.0 - i as f32 * 0.6;
        let y = rect.center().y - phase.sin().max(0.0) * 3.0;
        ui.painter().circle_filled(pos2(rect.left() + 5.0 + i as f32 * 8.0, y), 2.5, p.muted);
    }
}

fn typing_text(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => format!("{} is typing…", names[0]),
        2 => format!("{} and {} are typing…", names[0], names[1]),
        3 => format!("{}, {} and {} are typing…", names[0], names[1], names[2]),
        _ => "Several people are typing…".to_string(),
    }
}

/// A single painted icon button inside the message toolbar.
fn tool_button(ui: &mut Ui, icon: ToolIcon, hint: &str) -> bool {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), ANIM);
    let color = mix(p.muted, p.strong, t);
    let painter = ui.painter();
    let c = rect.center();
    match icon {
        ToolIcon::React => {
            painter.circle_stroke(c, 7.0, Stroke::new(1.6, color));
            painter.circle_filled(c + vec2(-2.5, -1.5), 1.0, color);
            painter.circle_filled(c + vec2(2.5, -1.5), 1.0, color);
            painter.line_segment([c + vec2(-3.0, 2.5), c + vec2(3.0, 2.5)], Stroke::new(1.4, color));
        }
        ToolIcon::Reply => {
            painter.line_segment([c + vec2(5.0, 4.0), c + vec2(-4.0, 4.0)], Stroke::new(1.6, color));
            painter.line_segment([c + vec2(-4.0, 4.0), c + vec2(-4.0, -2.0)], Stroke::new(1.6, color));
            painter.line_segment([c + vec2(-4.0, -2.0), c + vec2(-7.0, -2.0)], Stroke::new(1.6, color));
            painter.add(Shape::convex_polygon(
                vec![c + vec2(-7.0, -2.0), c + vec2(-3.0, -5.0), c + vec2(-3.0, 1.0)],
                color,
                Stroke::NONE,
            ));
        }
        ToolIcon::Edit => {
            painter.line_segment([c + vec2(-5.0, 5.0), c + vec2(4.0, -4.0)], Stroke::new(1.8, color));
            painter.circle_filled(c + vec2(-5.5, 5.5), 1.4, color);
        }
        ToolIcon::Delete => {
            painter.line_segment([c + vec2(-5.0, -3.0), c + vec2(5.0, -3.0)], Stroke::new(1.6, color));
            painter.rect_stroke(Rect::from_center_size(c + vec2(0.0, 1.5), vec2(8.0, 9.0)), 2, Stroke::new(1.6, color), egui::StrokeKind::Inside);
            painter.line_segment([c + vec2(-2.0, -3.0), c + vec2(-2.0, -5.0)], Stroke::new(1.6, color));
            painter.line_segment([c + vec2(-2.0, -5.0), c + vec2(2.0, -5.0)], Stroke::new(1.6, color));
            painter.line_segment([c + vec2(2.0, -5.0), c + vec2(2.0, -3.0)], Stroke::new(1.6, color));
        }
        ToolIcon::Copy => {
            painter.rect_stroke(Rect::from_center_size(c + vec2(1.5, 1.5), vec2(8.0, 9.0)), 2, Stroke::new(1.5, color), egui::StrokeKind::Inside);
            painter.rect_stroke(Rect::from_center_size(c + vec2(-1.5, -1.5), vec2(8.0, 9.0)), 2, Stroke::new(1.5, p.input), egui::StrokeKind::Inside);
            painter.rect_stroke(Rect::from_center_size(c + vec2(-1.5, -1.5), vec2(8.0, 9.0)), 2, Stroke::new(1.5, color), egui::StrokeKind::Inside);
        }
    }
    resp.on_hover_text(hint).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[derive(Clone, Copy)]
enum ToolIcon {
    React,
    Reply,
    Edit,
    Delete,
    Copy,
}

/// Floating hover toolbar at a message's top-right. Returns a chosen action.
fn message_toolbar(ui: &mut Ui, row: Rect, msg_id: &str, author: &str, text: &str, raw: &str, mine: bool) -> Option<RowAction> {
    let p = theme::p();
    let anchor = message_toolbar_rect(ui, row, mine).min;
    let mut action = None;
    egui::Area::new(ui.make_persistent_id(("msg_tools", msg_id)))
        .order(Order::Middle)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(p.rail)
                .corner_radius(8)
                .inner_margin(Margin::symmetric(4, 2))
                .stroke(Stroke::new(1.0, p.selected))
                .shadow(Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(80) })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if tool_button(ui, ToolIcon::React, "Add reaction") {
                            // Anchor the picker to this toolbar.
                            let r = ui.min_rect();
                            action = Some(RowAction::OpenEmoji { message_id: msg_id.to_string(), anchor: r });
                        }
                        if tool_button(ui, ToolIcon::Reply, "Reply") {
                            action = Some(RowAction::Reply { message_id: msg_id.to_string(), author: author.to_string() });
                        }
                        if mine && tool_button(ui, ToolIcon::Edit, "Edit") {
                            action = Some(RowAction::StartEdit { message_id: msg_id.to_string(), content: raw.to_string() });
                        }
                        if mine && tool_button(ui, ToolIcon::Delete, "Delete") {
                            action = Some(RowAction::Delete { message_id: msg_id.to_string() });
                        }
                        if tool_button(ui, ToolIcon::Copy, "Copy text") {
                            ui.ctx().copy_text(text.to_string());
                        }
                    });
                });
        });
    action
}

fn message_toolbar_rect(ui: &Ui, row: Rect, mine: bool) -> Rect {
    let button_count = if mine { 5 } else { 3 };
    let width = button_count as f32 * 30.0 + 10.0;
    let anchor = pos2((row.right() - width - 6.0).max(row.left()), row.top().max(ui.clip_rect().top()));
    Rect::from_min_size(anchor, vec2(width, 34.0))
}

fn autoscroll(ui: &Ui, channel: &str, active: &mut Option<(String, Pos2)>) {
    let (pointer, middle, stop, dt) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.button_pressed(egui::PointerButton::Middle),
            i.pointer.button_pressed(egui::PointerButton::Primary)
                || i.pointer.button_pressed(egui::PointerButton::Secondary)
                || i.key_pressed(Key::Escape),
            i.stable_dt,
        )
    });
    let Some(pointer) = pointer else {
        *active = None;
        return;
    };
    if stop || middle && active.is_some() {
        *active = None;
        return;
    }
    if middle && ui.rect_contains_pointer(ui.clip_rect()) {
        *active = Some((channel.to_string(), pointer));
    }
    if let Some((id, anchor)) = active
        && id == channel
    {
        let distance = pointer.y - anchor.y;
        let speed = ((distance.abs() - 8.0).max(0.0) * 7.0).min(2400.0);
        if speed > 0.0 {
            ui.scroll_with_delta_animation(vec2(0.0, -distance.signum() * speed * dt.min(0.05)), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        ui.ctx().set_cursor_icon(CursorIcon::AllScroll);
    }
}

fn category_header(ui: &mut Ui, id: &str, name: &str, collapsed: &mut HashSet<String>) {
    ui.push_id(id, |ui| {
        ui.add_space(7.0);
        let is_collapsed = collapsed.contains(id);
        let marker = if is_collapsed { "▸" } else { "▾" };
        if ui.add(
            egui::Button::new(RichText::new(format!("{marker} {}", name.to_uppercase())).size(11.5).family(semibold()).color(theme::p().muted))
                .frame(false),
        ).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            if is_collapsed {
                collapsed.remove(id);
            } else {
                collapsed.insert(id.to_string());
            }
        }
    });
}

fn initials(name: &str) -> String {
    let s: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(3)
        .collect();
    if s.is_empty() { "?".into() } else { s.to_uppercase() }
}

/// Image crop so a picture fills a tile without stretching.
fn cover_uv(w: u32, h: u32, tile: egui::Vec2) -> Rect {
    let (iw, ih) = (w.max(1) as f32, h.max(1) as f32);
    let (img, slot) = (iw / ih, tile.x / tile.y);
    if img > slot {
        let f = slot / img;
        Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
    } else {
        let f = img / slot;
        Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
    }
}

/// Draws a picture (if loaded) over a colored initial, so something sensible
/// shows while it downloads or when images are turned off.
fn paint_picture(ui: &Ui, rect: Rect, radius: f32, uri: Option<String>, name: &str, color_id: &str) {
    let painter = ui.painter();
    let r = CornerRadius::same(radius.min(255.0) as u8);
    painter.rect_filled(rect, r, theme::name_color(color_id));
    let letter: String = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().collect();
    painter.text(rect.center(), Align2::CENTER_CENTER, letter, FontId::new(rect.height() * 0.45, semibold()), Color32::WHITE);
    if let Some(uri) = uri {
        egui::Image::from_uri(uri).corner_radius(r).show_loading_spinner(false).paint_at(ui, rect);
    }
}

fn avatar(ui: &mut Ui, uri: Option<String>, round: bool, name: &str, id: &str, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let radius = if round { size / 2.0 } else { size * 0.28 };
    paint_picture(ui, rect, radius, uri, name, id);
    resp
}

fn server_icon(
    ui: &mut Ui,
    rail_left: f32,
    label: &str,
    uri: Option<String>,
    selected: bool,
    unread: bool,
    mention: bool,
) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
    let hovered = resp.hovered();
    let t = ui.ctx().animate_bool_with_time(resp.id, selected || hovered, ANIM);
    let radius = CornerRadius::same(12);
    if selected {
        ui.painter().rect_stroke(rect.expand(3.0), 15, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
    }
    match uri {
        Some(uri) => {
            ui.painter().rect_filled(rect, radius, p.icon);
            egui::Image::from_uri(uri).corner_radius(radius).show_loading_spinner(false).paint_at(ui, rect);
        }
        None => {
            let painter = ui.painter();
            painter.rect_filled(rect, radius, mix(p.icon, p.accent, t * 0.25));
            let size = if label.chars().count() > 2 { 13.0 } else { 16.0 };
            painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(size, semibold()), mix(p.strong, p.accent_text(), t * 0.35));
        }
    }

    let target = if selected {
        36.0
    } else if hovered {
        18.0
    } else if unread {
        8.0
    } else {
        0.0
    };
    let h = ui.ctx().animate_value_with_time(resp.id.with("pill"), target, ANIM);
    let painter = ui.painter();
    if h > 0.5 {
        let r = Rect::from_center_size(pos2(rail_left, rect.center().y), vec2(6.0, h));
        painter.rect_filled(r, 3, if selected { p.accent } else { p.muted });
    }
    if mention {
        let c = rect.right_bottom() - vec2(4.0, 4.0);
        painter.circle_filled(c, 9.0, p.rail);
        painter.circle_filled(c, 6.5, p.red);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn paint_voice_icon(painter: &Painter, center: Pos2, color: Color32, stage: bool) {
    let stroke = Stroke::new(1.35, color);
    let point = |x, y| center + vec2(x, y);
    if stage {
        painter.rect_stroke(Rect::from_center_size(point(0.0, -2.0), vec2(5.0, 9.0)), 2.5, stroke, egui::StrokeKind::Inside);
        painter.add(Shape::line(vec![point(-4.5, 0.0), point(-4.0, 3.0), point(-2.0, 4.5),
            point(2.0, 4.5), point(4.0, 3.0), point(4.5, 0.0)], stroke));
        painter.line_segment([point(0.0, 4.5), point(0.0, 7.0)], stroke);
        painter.line_segment([point(-2.5, 7.0), point(2.5, 7.0)], stroke);
    } else {
        painter.add(Shape::convex_polygon(vec![point(-8.0, -2.5), point(-5.0, -2.5),
            point(-0.5, -6.0), point(-0.5, 6.0), point(-5.0, 2.5), point(-8.0, 2.5)],
            color, Stroke::NONE));
        painter.add(Shape::line(vec![point(2.0, -3.0), point(3.6, 0.0), point(2.0, 3.0)], stroke));
        painter.add(Shape::line(vec![point(4.6, -5.0), point(6.8, 0.0), point(4.6, 5.0)], stroke));
    }
}

fn channel_row(
    ui: &mut Ui,
    row: &ChannelRow,
    is_dm: bool,
    round: bool,
    images: &mut Images,
    custom: &[mimicord::store::CustomEmoji],
    look: Look,
) -> Response {
    let p = theme::p();
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if is_dm { 46.0 } else { 34.0 }), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = outer.shrink2(vec2(8.0, 1.0));
    let hovered = resp.hovered();
    let row_bg = if row.open { mix(p.selected, p.accent, 0.15) } else if hovered { p.hover } else { p.sidebar };
    if row.open || hovered {
        ui.painter().rect_filled(rect, 8, row_bg);
    }
    if row.open {
        let marker = Rect::from_center_size(rect.left_center() + vec2(2.0, 0.0), vec2(3.0, 16.0));
        ui.painter().rect_filled(marker, 2, p.accent);
    }
    let color = if row.open || row.unread { p.strong } else if hovered { p.text } else { p.muted };
    let cy = rect.center().y;
    let mut x = rect.left() + 10.0;
    let mut sub = None;
    if is_dm {
        let pic = Rect::from_center_size(pos2(x + 16.0, cy), vec2(32.0, 32.0));
        let uri = match (&row.group_icon, &row.dm_user) {
            (Some(icon), _) => images.group_icon(&row.id, Some(icon)),
            (None, Some((uid, hash))) => images.avatar(uid, hash.as_deref()),
            _ => None,
        };
        let color_id = row.dm_user.as_ref().map(|(u, _)| u.as_str()).unwrap_or(&row.id);
        paint_picture(ui, pic, if round { 16.0 } else { 9.0 }, uri, &row.label, color_id);
        if let Some(pr) = &row.presence {
            paint_status(ui.painter(), pic.right_bottom() - vec2(3.0, 3.0), 4.5, &pr.status, row_bg);
            sub = pr.activity.clone();
        }
        x += 44.0;
    } else {
        if row.voice {
            paint_voice_icon(ui.painter(), pos2(x + 7.0, cy), color, row.stage);
        } else {
            ui.painter().text(pos2(x, cy), Align2::LEFT_CENTER, "#", FontId::proportional(19.0), p.faint);
        }
        x += 20.0;
    }
    let painter = ui.painter();
    let right = rect.right() - if row.mention { 32.0 } else { 6.0 };
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right, rect.bottom()));
    let size = TextStyle::Body.resolve(ui.style()).size;
    let family = if row.unread || row.open { semibold() } else { egui::FontFamily::Proportional };
    let ny = if sub.is_some() { cy - 8.0 } else { cy };
    let name_bounds = Rect::from_center_size(pos2(clip.center().x, ny), vec2(clip.width(), if sub.is_some() { 16.0 } else { clip.height() }));
    crate::emoji::paint_channel_name(ui, images, name_bounds, &row.label, FontId::new(size, family), color, custom, look);
    if let Some(s) = &sub {
        painter.with_clip_rect(clip).text(pos2(x, cy + 9.0), Align2::LEFT_CENTER, s, FontId::proportional(11.5), p.muted);
    }

    if row.unread && !row.open {
        painter.rect_filled(Rect::from_center_size(pos2(outer.left(), cy), vec2(6.0, 8.0)), 3, p.strong);
    }
    if row.mention {
        let badge = Rect::from_center_size(pos2(rect.right() - 17.0, cy), vec2(22.0, 16.0));
        painter.rect_filled(badge, 8, p.red);
        painter.text(badge.center(), Align2::CENTER_CENTER, "@", FontId::new(11.0, semibold()), Color32::WHITE);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

// ------------------------------------------------- hand-drawn icon buttons

/// A gear drawn with shapes (font-independent), rotating slightly on hover.
fn paint_gear(painter: &Painter, c: Pos2, r: f32, color: Color32, hole: Color32, rotation: f32) {
    for i in 0..8 {
        let a = rotation + i as f32 * TAU / 8.0;
        let dir = vec2(a.cos(), a.sin());
        painter.line_segment([c + dir * (r * 0.5), c + dir * r], Stroke::new(r * 0.42, color));
    }
    painter.circle_filled(c, r * 0.74, color);
    painter.circle_filled(c, r * 0.32, hole);
}

fn gear_button(ui: &mut Ui) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), ANIM);
    let bg = mix(p.user_bar, p.selected, t);
    ui.painter().rect_filled(rect, 8, bg);
    paint_gear(ui.painter(), rect.center(), 8.5, mix(p.muted, p.strong, t), bg, t * TAU / 16.0);
    resp.on_hover_text("Settings").on_hover_cursor(CursorIcon::PointingHand)
}

/// Round "+" button for attaching files.
fn plus_button(ui: &mut Ui) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), ANIM);
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 12.0, mix(p.muted, p.strong, t));
    let c = rect.center();
    let ink = Stroke::new(2.2, p.input);
    painter.line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], ink);
    painter.line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], ink);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// "GIF" pill button.
fn gif_button(ui: &mut Ui, active: bool) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(42.0, 34.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, ANIM);
    let r = Rect::from_center_size(rect.center(), vec2(34.0, 22.0));
    let color = if active { p.accent } else { mix(p.muted, p.strong, t) };
    ui.painter().rect_stroke(r, 5, Stroke::new(2.0, color), egui::StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, "GIF", FontId::new(11.5, semibold()), color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn composer_emoji_button(ui: &mut Ui, active: bool) -> Response {
    let p = theme::p();
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    let color = if active { p.accent_text() } else if response.hovered() { p.strong } else { p.muted };
    let center = rect.center();
    let stroke = Stroke::new(1.7, color);
    ui.painter().circle_stroke(center, 9.0, stroke);
    for x in [-3.0, 3.0] {
        ui.painter().circle_filled(center + vec2(x, -2.5), 1.0, color);
    }
    ui.painter().add(Shape::line(vec![center + vec2(-4.0, 2.0), center + vec2(-2.0, 4.0),
        center + vec2(2.0, 4.0), center + vec2(4.0, 2.0)], stroke));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Emoji"));
    response.on_hover_text("Emoji").on_hover_cursor(CursorIcon::PointingHand)
}

/// Sticker button: a rounded square with a folded corner.
fn sticker_button(ui: &mut Ui, active: bool) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 34.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, ANIM);
    let color = if active { p.accent } else { mix(p.muted, p.strong, t) };
    let painter = ui.painter();
    let body = Rect::from_center_size(rect.center(), vec2(20.0, 20.0));
    let stroke = Stroke::new(2.0, color);
    // Square with the bottom-right corner folded in.
    let (l, top, r, b) = (body.left(), body.top(), body.right(), body.bottom());
    let fold = 7.0;
    let pts = [
        pos2(l, top),
        pos2(r, top),
        pos2(r, b - fold),
        pos2(r - fold, b),
        pos2(l, b),
        pos2(l, top),
    ];
    for w in pts.windows(2) {
        painter.line_segment([w[0], w[1]], stroke);
    }
    painter.line_segment([pos2(r - fold, b), pos2(r - fold, b - fold)], stroke);
    painter.line_segment([pos2(r - fold, b - fold), pos2(r, b - fold)], stroke);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Small round "×" button.
fn close_button(ui: &mut Ui) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().circle_filled(rect.center(), 10.0, p.red);
    }
    let c = rect.center();
    let ink = Stroke::new(1.8, if hovered { Color32::WHITE } else { p.muted });
    ui.painter().line_segment([c - vec2(4.0, 4.0), c + vec2(4.0, 4.0)], ink);
    ui.painter().line_segment([c - vec2(4.0, -4.0), c + vec2(4.0, -4.0)], ink);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// "People" icon that toggles the member list.
fn members_fit(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() >= 850.0
}

fn members_button(ui: &mut Ui, active: bool) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), ANIM);
    let color = if active { p.strong } else { mix(p.muted, p.strong, t) };
    let painter = ui.painter();
    let c = rect.center();
    for (dx, scale) in [(-5.0, 0.85), (4.0, 1.0)] {
        let base = c + vec2(dx, 0.0);
        painter.circle_filled(base - vec2(0.0, 4.5 * scale), 3.6 * scale, color);
        painter.rect_filled(
            Rect::from_center_size(base + vec2(0.0, 5.0 * scale), vec2(11.0 * scale, 7.0 * scale)),
            CornerRadius { nw: 5, ne: 5, sw: 1, se: 1 },
            color,
        );
    }
    resp.on_hover_text(if active { "Hide member list" } else { "Show member list" }).on_hover_cursor(CursorIcon::PointingHand)
}

/// Round send button with a paper-plane arrow.
fn send_button(ui: &mut Ui, enabled: bool) -> Response {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, enabled && resp.hovered(), ANIM);
    let fill = if enabled { mix(p.accent, Color32::WHITE, t * 0.15) } else { p.selected };
    let painter = ui.painter();
    painter.rect_filled(rect, 10, fill);
    let c = rect.center() + vec2(1.0, 0.0);
    let ink = if enabled { p.accent_ink() } else { p.faint };
    painter.add(Shape::convex_polygon(vec![c + vec2(-7.0, -7.0), c + vec2(8.0, 0.0), c + vec2(-3.0, 0.0)], ink, Stroke::NONE));
    painter.add(Shape::convex_polygon(vec![c + vec2(-7.0, 7.0), c + vec2(-3.0, 0.0), c + vec2(8.0, 0.0)], ink, Stroke::NONE));
    let resp = resp.on_hover_text("Send (Enter)");
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

fn channel_title(store: &Store, id: &str) -> (&'static str, String) {
    if let Some(dm) = store.guilds.first().and_then(|g| g.channels.iter().find(|c| c.id == id)) {
        return ("@", dm.label().to_string());
    }
    ("#", store.channel_names.get(id).cloned().unwrap_or_else(|| "unknown".into()))
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    use eframe::egui::{Event, FullOutput, PointerButton, RawInput};
    use serde_json::json;

    struct Fixture {
        _runtime: tokio::runtime::Runtime,
        context: egui::Context,
        chat: Chat,
        images: Images,
        settings: Settings,
    }

    impl Fixture {
        fn new() -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let context = egui::Context::default();
            theme::install_fonts(&context);
            let (tx, rx) = mimicord::client::channel(None);
            // The gateway task is queued on a runtime that this fixture never drives.
            let mut client = Client::start("fixture-only".into(), false, tx, runtime.handle().clone()).unwrap();
            client.store.on_ready(&json!({
                "user":{"id":"100","username":"Local tester"},
                "private_channels":[{"id":"200","type":1,"recipients":[{"id":"300","username":"Fixture author"}]}],
            }));
            let message: Message = serde_json::from_value(json!({
                "id":"400", "channel_id":"200", "content":"Fixture message",
                "author":{"id":"300","username":"Fixture author"},
                "attachments":[{"filename":"sample.png","url":"https://example.test/sample.png","width":240,"height":100}],
                "embeds":[{
                    "type":"gifv", "url":"https://giphy.com/gifs/sample",
                    "video":{"url":"https://media.giphy.com/media/sample/giphy.mp4","width":240,"height":100},
                    "thumbnail":{"url":"https://example.test/poster.png","width":240,"height":100}
                }],
            })).unwrap();
            client.store.add_history("200", vec![message], false);
            client.store.set_full_profile("300", &json!({"user_profile":{"bio":"Fixture profile bio"}}), None);
            client.store.on_presence(&json!({
                "user":{"id":"300"}, "status":"dnd",
                "activities":[
                    {"type":4,"state":"Testing profile"},
                    {"type":2,"name":"Spotify","details":"Fixture track","state":"Fixture artist"},
                    {"type":0,"name":"Fixture game"}
                ],
            }));
            client.open = Some("200".to_owned());
            let images = Images::new(context.clone(), runtime.handle().clone(), false);
            let settings = Settings { load_images: false, ..Settings::default() };
            Self { _runtime: runtime, context, chat: Chat::new(client, rx), images, settings }
        }

        fn draw(&mut self, events: Vec<Event>) -> FullOutput {
            let mut output = self.context.run_ui(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 820.0))),
                events,
                ..RawInput::default()
            }, |ui| self.chat.ui(ui, &mut self.settings, &mut self.images));
            output.textures_delta.clear();
            output
        }

        fn click(&mut self, at: Pos2, button: PointerButton) -> FullOutput {
            self.draw(vec![Event::PointerMoved(at)]);
            let event = |pressed| Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE };
            self.draw(vec![event(true)]);
            self.draw(vec![event(false)])
        }
    }

    fn labels(output: &FullOutput, label: &str) -> Vec<Pos2> {
        output.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Text(text) if text.galley.job.text == label => {
                let center = text.visual_bounding_rect().center();
                shape.clip_rect.contains(center).then_some(center)
            }
            _ => None,
        }).collect()
    }

    #[test]
    fn tab_completes_an_emoji_inside_a_unicode_draft() {
        let mut fixture = Fixture::new();
        fixture.chat.input = "👋 Try (:hedge:) later".into();
        fixture.chat.focus_input = true;
        fixture.draw(vec![]);
        let id = egui::Id::unique("mimicord-composer");
        let mut state = egui::TextEdit::load_state(&fixture.context, id).unwrap();
        let cursor = egui::text::CCursor::new("👋 Try (:hed".chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
        state.store(&fixture.context, id);
        fixture.draw(vec![Event::Key {
            key: Key::Tab, physical_key: Some(Key::Tab), pressed: true, repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert_eq!(fixture.chat.input, "👋 Try (🦔) later");
    }

    #[test]
    fn loading_older_history_keeps_the_same_message_at_the_viewport_top() {
        let mut fixture = Fixture::new();
        let messages = |ids: std::ops::Range<u32>| ids.rev().map(|id| {
            serde_json::from_value(json!({
                "id":id.to_string(), "channel_id":"200", "content":format!("Message {id}"),
                "author":{"id":"300","username":"Fixture author"},
                "timestamp":"2026-01-01T00:00:00+00:00",
            })).unwrap()
        }).collect();
        fixture.chat.client.store.add_history("200", messages(400..500), false);
        fixture.draw(vec![]);
        fixture.draw(vec![Event::PointerMoved(pos2(950.0, 350.0)),
            Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, 600.0),
                phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE }]);
        for _ in 0..25 { fixture.draw(vec![]); }
        let anchor = fixture.chat.history_anchor.as_ref().unwrap();
        let id = anchor.message.clone();
        let offset = anchor.from_viewport_top;
        fixture.chat.client.store.add_history("200", messages(375..400), true);
        for _ in 0..3 { fixture.draw(vec![]); }
        let anchor = fixture.chat.history_anchor.as_ref().unwrap();
        assert_eq!(anchor.message, id);
        assert!((anchor.from_viewport_top - offset).abs() < 1.0);
    }

    #[test]
    fn prepended_history_anchors_only_the_current_channel() {
        let anchor = HistoryAnchor {
            channel: "200".into(), oldest: "400".into(), message: "410".into(),
            from_viewport_top: -12.0,
        };
        assert!(anchor.needs_restore("200", "300"));
        assert!(!anchor.needs_restore("201", "300"));
        assert!(!anchor.needs_restore("200", "401"));
    }

    #[test]
    fn shift_enter_inserts_a_line_and_plain_enter_sends() {
        let mut fixture = Fixture::new();
        fixture.chat.focus_input = true;
        fixture.draw(vec![]);
        fixture.draw(vec![Event::Text("First line".into())]);
        let enter = |modifiers| Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers,
        };
        fixture.draw(vec![enter(Modifiers::SHIFT)]);
        fixture.draw(vec![Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        }]);
        fixture.draw(vec![Event::Text("Second line".into())]);
        assert_eq!(fixture.chat.input, "First line\nSecond line");
        fixture.draw(vec![enter(Modifiers::NONE)]);
        assert!(fixture.chat.input.is_empty());
    }

    #[test]
    fn mouse_history_restores_drafts_and_starts_a_new_branch() {
        let mut fixture = Fixture::new();
        for (id, user_id) in [("201", "301"), ("202", "302")] {
            fixture.chat.client.store.upsert_channel(&json!({
                "id": id, "type": 1, "recipients":[{"id":user_id,"username":"Second tester"}],
            }));
        }
        fixture.chat.guild = Some(DM_ID.to_owned());
        fixture.chat.open_channel("200");
        fixture.chat.input = "Draft for first channel".into();
        fixture.chat.open_channel("201");
        assert!(fixture.chat.input.is_empty());
        fixture.chat.input = "Draft for second channel".into();
        let mouse = pos2(950.0, 90.0);
        fixture.click(mouse, PointerButton::Extra1);
        assert_eq!(fixture.chat.client.open.as_deref(), Some("200"));
        assert_eq!(fixture.chat.input, "Draft for first channel");
        fixture.click(mouse, PointerButton::Extra2);
        assert_eq!(fixture.chat.client.open.as_deref(), Some("201"));
        assert_eq!(fixture.chat.input, "Draft for second channel");
        fixture.click(mouse, PointerButton::Extra1);
        fixture.chat.open_channel("202");
        fixture.click(mouse, PointerButton::Extra2);
        assert_eq!(fixture.chat.client.open.as_deref(), Some("202"));
    }

    #[test]
    fn a_poll_without_message_text_renders_its_question_and_answers() {
        let mut fixture = Fixture::new();
        fixture.chat.client.store.insert_message(serde_json::from_value(json!({
            "id":"500", "channel_id":"200", "author":{"id":"600","username":"Friend"},
            "poll":{
                "question":{"text":"Which board game?"},
                "answers":[{"answer_id":1,"poll_media":{"text":"Chess"}}],
                "results":{"is_finalized":true,"answer_counts":[{"id":1,"count":4}]}
            }
        })).unwrap());
        fixture.draw(vec![]);
        let output = fixture.draw(vec![]);
        assert!(!labels(&output, "Which board game?").is_empty());
        assert!(!labels(&output, "Chess").is_empty());
        assert!(!labels(&output, "4 votes").is_empty());
        assert!(!labels(&output, "Poll closed").is_empty());
    }

    #[test]
    fn supported_bot_button_queues_an_in_app_action_without_opening_a_url() {
        let mut fixture = Fixture::new();
        fixture.chat.client.store.session_id = Some("test-session".into());
        fixture.chat.client.conn = "Connected".into();
        fixture.chat.client.store.insert_message(serde_json::from_value(json!({
                        "id":"500", "channel_id":"200", "author":{"id":"600","username":"Ticket bot"},
            "components":[{"type":1,"components":[{"type":2,"style":3,"label":"Run action","custom_id":"fixture"}]}]
        })).unwrap());
        fixture.draw(vec![]);
        let action = labels(&fixture.draw(vec![]), "Run action")[0];
        let click = fixture.click(action, PointerButton::Primary);
        assert_eq!(fixture.chat.client.status, "Sending bot action…");
        assert!(!click.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::OpenUrl(_))));
    }

    #[test]
    fn message_children_receive_left_clicks_and_keep_the_right_click_menu() {
        let mut fixture = Fixture::new();
        fixture.draw(vec![]);
        let output = fixture.draw(vec![]);
        let author = labels(&output, "Fixture author").into_iter().max_by(|a,b| a.y.total_cmp(&b.y)).unwrap();
        fixture.click(author, PointerButton::Primary);
        let profile = fixture.draw(vec![]);
        for label in ["Fixture profile bio", "Fixture track", "Fixture artist", "Playing Fixture game"] {
            assert!(!labels(&profile, label).is_empty(), "{label} was missing from the profile");
        }
        fixture.click(author, PointerButton::Primary);

        let image = labels(&fixture.draw(vec![]), "Image (images are off)")[0];
        fixture.click(image, PointerButton::Primary);
        assert_eq!(fixture.chat.lightbox.as_deref(), Some("https://example.test/sample.png"));
        let close = labels(&fixture.draw(vec![]), "Close")[0];
        fixture.click(close, PointerButton::Primary);
        assert!(fixture.chat.lightbox.is_none());

        fixture.click(image, PointerButton::Secondary);
        assert!(!labels(&fixture.draw(vec![]), "📋  Copy text").is_empty());

        fixture.click(pos2(1170.0, 500.0), PointerButton::Primary);
        let gif = labels(&fixture.draw(vec![]), "Image (images are off)")[1];
        fixture.click(gif, PointerButton::Primary);
        assert_eq!(fixture.chat.lightbox.as_deref(), Some("https://media.giphy.com/media/sample/giphy.gif"));
    }

    #[test]
    fn ticket_menu_and_channel_button_stay_inside_mimicord() {
        let mut fixture = Fixture::new();
        fixture.chat.client.conn = "Connected".into();
        fixture.chat.client.store.session_id = Some("test-session".into());
        fixture.chat.client.store.upsert_channel(&json!({
            "id": "203", "type": 3, "name": "New ticket"
        }));
        fixture.chat.client.store.insert_message(serde_json::from_value(json!({
            "id":"550","channel_id":"200","author":{"id":"600","username":"Ticket Bot"},
            "components":[{"type":1,"components":[
                {"type":3,"placeholder":"Ticket type","custom_id":"ticket_type",
                    "options":[{"label":"Support","value":"help"}]},
                {"type":2,"style":5,"label":"Open ticket","url":"https://discord.com/channels/@me/203"}
            ]}]
        })).unwrap());
        fixture.draw(vec![]);
        let output = fixture.draw(vec![]);
        let select = labels(&output, "Ticket type  ▾")[0];
        fixture.click(select, PointerButton::Primary);
        let support = labels(&fixture.draw(vec![]), "Support")[0];
        fixture.click(support, PointerButton::Primary);
        let submit = labels(&fixture.draw(vec![]), "Submit")[0];
        fixture.click(submit, PointerButton::Primary);
        assert_eq!(fixture.chat.client.status, "Sending bot action…");
        let ticket = labels(&fixture.draw(vec![]), "Open ticket")[0];
        let click = fixture.click(ticket, PointerButton::Primary);
        assert_eq!(fixture.chat.client.open.as_deref(), Some("203"));
        assert!(!click.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::OpenUrl(_))));
    }

    #[test]
    fn shows_boost_text_and_formatted_bot_embed_with_action_buttons() {
        let mut fixture = Fixture::new();
        let bot = json!({
            "id":"401", "channel_id":"200", "author":{"id":"500","username":"Test bot"},
            "embeds":[{"description":"<:verification:123> **Verification Required!**"}],
            "components":[{"type":1,"components":[
                {"type":2,"style":3,"label":"Verify","custom_id":"verify"},
                {"type":2,"style":5,"label":"Help","url":"https://example.test/help"},
                {"type":2,"style":2,"label":"Disabled","disabled":true,"custom_id":"disabled"}
            ]}]
        });
        let boost = json!({
            "id":"402", "type":10, "channel_id":"200", "content":"2",
            "author":{"id":"501","username":"Test booster"}
        });
        for value in [bot, boost] {
            fixture.chat.client.store.insert_message(serde_json::from_value(value).unwrap());
        }
        fixture.draw(vec![]);
        let output = fixture.draw(vec![]);
        assert!(!labels(&output, "Test booster boosted the server 2 times! The server reached Boost Level 2.").is_empty());
        assert!(!labels(&output, ":verification: Verification Required!").is_empty());
        let verify = labels(&output, "Verify")[0];
        let help = labels(&output, "Help")[0];
        let disabled = labels(&output, "Disabled")[0];
        for (at, expected) in [
            (verify, None),
            (help, Some("https://example.test/help")),
            (disabled, None),
        ] {
            let output = fixture.click(at, PointerButton::Primary);
            let url = output.platform_output.commands.iter().find_map(|cmd| match cmd {
                egui::OutputCommand::OpenUrl(url) => Some(url.url.as_str()),
                _ => None,
            });
            assert_eq!(url, expected);
        }
    }

    #[test]
    fn pasting_an_image_queues_a_png_and_text_paste_still_works() {
        let mut fixture = Fixture::new();
        fixture.chat.focus_input = true;
        fixture.draw(vec![]);
        let image = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[34, 68, 102, 255]);
        fixture.draw(vec![Event::PasteImage(std::sync::Arc::new(image))]);
        let [(Upload::ClipboardImage(bytes), size)] = fixture.chat.pending.as_slice() else {
            panic!("Expected one pending clipboard image");
        };
        assert_eq!(*size, bytes.len() as u64);
        let png = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).unwrap().to_rgba8();
        assert_eq!(png.get_pixel(0, 0).0, [34, 68, 102, 255]);
        fixture.draw(vec![Event::Paste("Text from clipboard".into())]);
        assert_eq!(fixture.chat.input, "Text from clipboard");
    }

    #[test]
    fn visible_status_button_sets_and_clears_custom_status() {
        let mut fixture = Fixture::new();
        fixture.draw(vec![]);
        let button = labels(&fixture.draw(vec![]), "Set custom status")[0];
        fixture.click(button, PointerButton::Primary);
        let field = labels(&fixture.draw(vec![]), "What's happening?")[0];
        fixture.click(field, PointerButton::Primary);
        fixture.draw(vec![Event::Text("Checking the tester".into())]);
        let set = labels(&fixture.draw(vec![]), "Set")[0];
        fixture.click(set, PointerButton::Primary);
        assert_eq!(fixture.chat.client.my_custom_status.as_deref(), Some("Checking the tester"));

        let status = labels(&fixture.draw(vec![]), "Checking the tester")[0];
        fixture.click(status, PointerButton::Primary);
        let clear = labels(&fixture.draw(vec![]), "Clear")[0];
        fixture.click(clear, PointerButton::Primary);
        assert_eq!(fixture.chat.client.my_custom_status, None);
        assert!(fixture.chat.client.store.presences["100"].activity.is_none());
    }
}
