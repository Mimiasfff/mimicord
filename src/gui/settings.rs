//! User preferences stored in the current user’s configuration directory.
//! The Discord token is never saved here.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use serde::{Deserialize, Serialize};

use crate::theme::{self, LOGO_URI, ThemeName, semibold};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MessageLayout {
    /// Avatars, names on their own line, messages grouped.
    #[default]
    Cozy,
    /// One line per message, no avatars: fits much more on screen.
    Compact,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerFolder {
    pub name: String,
    pub servers: Vec<String>,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeName,
    pub accent: [u8; 3],
    // Keep a theme older builds can read when the tester shares their settings.
    pub(crate) campfire_enabled: bool,
    pub(crate) campfire_accent: [u8; 3],
    pub ui_scale: f32,
    pub font_size: f32,
    pub layout: MessageLayout,
    pub round_avatars: bool,
    pub load_images: bool,
    pub show_timestamps: bool,
    pub animate_gifs: bool,
    pub show_members: bool,
    pub remember_last_channel: bool,
    pub server_folders: Vec<ServerFolder>,
    pub locally_ungrouped_servers: Vec<String>,
    pub collapsed_discord_folders: Vec<String>,
    pub notifications: bool,
    pub sounds: crate::sound::SoundSettings,
    /// Look for a new release on start-up.
    pub check_updates: bool,
    pub close_to_tray: bool,
    /// Remember the token (encrypted) between launches.
    pub save_token: bool,
    /// Share this PC's game & Spotify activity to Discord (user accounts only).
    pub share_activity: bool,
    pub custom_activity: String,
    pub custom_activity_owner: Option<String>,
    pub keybinds: Vec<crate::keybinds::Binding>,
}

const PINK: [u8; 3] = [232, 93, 130];

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeName::Dark,
            accent: PINK,
            campfire_enabled: false,
            campfire_accent: theme::CAMPFIRE_ACCENT,
            ui_scale: 1.0,
            font_size: 15.0,
            layout: MessageLayout::Cozy,
            round_avatars: true,
            load_images: true,
            show_timestamps: true,
            animate_gifs: true,
            show_members: true,
            remember_last_channel: false,
            server_folders: Vec::new(),
            locally_ungrouped_servers: Vec::new(),
            collapsed_discord_folders: Vec::new(),
            notifications: true,
            sounds: crate::sound::SoundSettings::default(),
            check_updates: true,
            close_to_tray: true,
            save_token: false,
            share_activity: false,
            custom_activity: String::new(),
            custom_activity_owner: None,
            keybinds: crate::keybinds::defaults(),
        }
    }
}

const ACCENTS: [[u8; 3]; 9] = [
    PINK,
    [88, 101, 242],
    [35, 165, 90],
    [242, 63, 67],
    [240, 178, 50],
    [0, 168, 252],
    [155, 89, 182],
    [230, 126, 34],
    theme::CAMPFIRE_ACCENT,
];

#[cfg(windows)]
pub fn config_dir(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(name))
}

#[cfg(target_os = "linux")]
pub fn config_dir(name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join(name.to_ascii_lowercase()))
}

fn dir(name: &str) -> Option<PathBuf> {
    Some(config_dir(name)?.join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        // Fall back to the file from before the rename, so settings carry over.
        [dir("Mimicord"), dir("ferrocord")]
            .into_iter()
            .flatten()
            .find_map(|p| std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = dir("Mimicord") else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let pending = p.with_extension(format!("{}.tmp", std::process::id()));
            if std::fs::write(&pending, json).and_then(|()| std::fs::rename(&pending, &p)).is_err() {
                let _ = std::fs::remove_file(pending);
            }
        }
    }

    pub fn move_server_to_folder(&mut self, server_id: &str, name: Option<&str>) {
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        for folder in &mut self.server_folders {
            folder.servers.retain(|server| server != server_id);
        }
        self.locally_ungrouped_servers.retain(|id| id != server_id);
        if let Some(name) = name {
            if let Some(folder) = self.server_folders.iter_mut().find(|folder| folder.name.eq_ignore_ascii_case(name)) {
                folder.servers.push(server_id.to_owned());
            } else {
                self.server_folders.push(ServerFolder {
                    name: name.to_owned(),
                    servers: vec![server_id.to_owned()],
                    collapsed: false,
                });
            }
        } else {
            self.locally_ungrouped_servers.push(server_id.to_owned());
        }
        self.server_folders.retain(|folder| !folder.servers.is_empty());
    }

    pub fn effective_folders(&self, layout: &mimicord::store::ServerLayout) -> Vec<ServerFolder> {
        let mut folders = self.server_folders.clone();
        for (name, members) in &layout.folders {
            let servers: Vec<_> = members.iter()
                .filter(|id| !self.locally_ungrouped_servers.contains(id)
                    && !folders.iter().any(|folder| folder.servers.contains(id)))
                .cloned().collect();
            if servers.is_empty() { continue; }
            if let Some(folder) = folders.iter_mut().find(|folder| folder.name.eq_ignore_ascii_case(name)) {
                folder.servers.extend(servers);
            } else {
                folders.push(ServerFolder {
                    name: name.clone(), servers, collapsed: self.collapsed_discord_folders.contains(name),
                });
            }
        }
        folders
    }

    /// Applies colors, fonts and scale to the whole app.
    fn active_theme(&self) -> ThemeName {
        if self.campfire_enabled { ThemeName::Campfire } else { self.theme }
    }

    fn select_theme(&mut self, theme: ThemeName) {
        self.campfire_enabled = theme == ThemeName::Campfire;
        if !self.campfire_enabled {
            self.theme = theme;
        }
    }

    fn accent_for(&self, theme: ThemeName) -> [u8; 3] {
        if theme == ThemeName::Campfire { self.campfire_accent } else { self.accent }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let active = self.active_theme();
        theme::apply(ctx, active, self.accent_for(active), self.font_size);
        ctx.set_zoom_factor(self.ui_scale);
    }
}

/// A titled, rounded card section.
fn settings_section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).size(15.0).family(semibold()).color(theme::p().strong));
}

fn toggle_row(ui: &mut Ui, label: &str, detail: &str, value: &mut bool, enabled: bool) {
    setting_row(ui, label, detail, |ui| {
        ui.add_enabled(enabled, egui::Checkbox::new(value, if *value { "On" } else { "Off" }))
            .on_hover_text(label);
    });
}

fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    reveal_search_match(ui, title);
    settings_section(ui, title);
    row_surface(ui, add);
}

/// Right-aligns actions while reserving only a single control row’s height.
pub(super) fn action_row<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
        egui::Layout::right_to_left(egui::Align::Center),
        content,
    )
}

pub(super) fn row_surface(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let p = theme::p();
    egui::Frame::new()
        .fill(theme::mix(p.sidebar, p.input, 0.62))
        .stroke(egui::Stroke::new(1.0, p.border()))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

pub(super) fn setting_row(ui: &mut Ui, label: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    reveal_search_match(ui, label);
    row_surface(ui, |ui| {
        let width = ui.available_width();
        let p = theme::p();
        let labels = |ui: &mut Ui| {
            ui.label(
                RichText::new(label)
                    .family(theme::semibold())
                    .color(p.strong),
            );
            ui.label(RichText::new(detail).small().color(p.muted));
        };
        if width >= 420.0 {
            let label_width = (width * 0.44).min(240.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(label_width, 32.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(label_width);
                        labels(ui);
                    },
                );
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    control(ui);
                });
            });
        } else {
            labels(ui);
            ui.add_space(4.0);
            control(ui);
        }
    });
}

/// Help text under a setting: readable, but quieter than the setting itself.
pub fn hint(ui: &mut Ui, text: impl Into<String>) {
    let p = theme::p();
    ui.label(RichText::new(text.into()).size(13.0).color(p.muted));
}

/// The main action in a section: filled with the accent color.
pub fn primary_button(ui: &mut Ui, enabled: bool, text: &str) -> egui::Response {
    let p = theme::p();
    let label = RichText::new(text).family(semibold()).color(p.accent_ink());
    let button = egui::Button::new(label).fill(p.accent).stroke(Stroke::NONE).corner_radius(8);
    ui.add_enabled(enabled, button).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One option of a choice (like Cozy / Compact): a button, filled when chosen.
pub fn choice<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> egui::Response {
    let p = theme::p();
    let selected = *current == value;
    let label = RichText::new(text).color(if selected { p.accent_ink() } else { p.text });
    let mut button = egui::Button::new(label).corner_radius(8);
    if selected {
        button = button.fill(p.accent).stroke(Stroke::NONE);
    }
    let response = ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *current = value;
    }
    response
}

/// A destructive action such as Log out.
pub fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    let p = theme::p();
    let label = RichText::new(text).family(semibold()).color(Color32::WHITE);
    ui.add(egui::Button::new(label).fill(p.red).stroke(Stroke::NONE).corner_radius(8))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Roomier spacing and raised, outlined buttons for the settings panel only.
fn settings_style(ui: &mut Ui) {
    let p = theme::p();
    let style = ui.style_mut();
    style.spacing.item_spacing = vec2(10.0, 10.0);
    style.spacing.button_padding = vec2(14.0, 7.0);
    style.spacing.interact_size.y = 32.0;
    style.spacing.icon_width = 20.0;
    style.spacing.icon_width_inner = 12.0;
    style.spacing.icon_spacing = 8.0;
    style.spacing.slider_width = 220.0;
    style.spacing.combo_width = 180.0;

    let raised = theme::mix(p.input, p.strong, if p.light { 0.04 } else { 0.09 });
    let outline = theme::mix(p.border(), p.strong, if p.light { 0.15 } else { 0.22 });
    let w = &mut style.visuals.widgets;
    for (state, fill, stroke) in [
        (&mut w.inactive, raised, Stroke::new(1.0, outline)),
        (&mut w.hovered, theme::mix(raised, p.accent, 0.22), Stroke::new(1.0, p.accent)),
        (&mut w.active, theme::mix(raised, p.accent, 0.4), Stroke::new(1.0, p.accent)),
        (&mut w.open, theme::mix(raised, p.accent, 0.22), Stroke::new(1.0, p.accent)),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = stroke;
    }
}

/// A clickable color swatch. Returns true when clicked.
fn swatch(ui: &mut Ui, color: Color32, selected: bool) -> bool {
    let p = theme::p();
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || selected, 0.12);
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 11.0 + t * 2.0, color);
    if selected {
        painter.circle_stroke(rect.center(), 16.0, Stroke::new(2.0, p.strong));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A small preview tile for a theme. Returns true when clicked.
fn theme_tile(ui: &mut Ui, t: ThemeName, selected: bool, accent: Color32, width: f32) -> bool {
    let p = theme::p();
    let tp = t.palette();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 64.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let painter = ui.painter();
    let r = CornerRadius::same(10);
    painter.rect_filled(rect, r, tp.rail);
    // Mini window: sidebar + chat card with a few "messages".
    let side = Rect::from_min_size(rect.min + vec2(14.0, 6.0), vec2(20.0, rect.height() - 26.0));
    let chat = Rect::from_min_max(pos2(side.right() + 3.0, side.top()), pos2(rect.right() - 6.0, side.bottom()));
    painter.rect_filled(side, 4, tp.sidebar);
    painter.rect_filled(chat, 4, tp.bg);
    for (i, w) in [0.7, 0.5, 0.6].iter().enumerate() {
        let y = chat.top() + 6.0 + i as f32 * 8.0;
        painter.rect_filled(Rect::from_min_size(pos2(chat.left() + 5.0, y), vec2((chat.width() - 10.0) * w, 3.0)), 1, tp.muted);
    }
    painter.circle_filled(pos2(rect.left() + 7.0, side.top() + 6.0), 3.5, accent);
    painter.text(
        pos2(rect.center().x, rect.bottom() - 10.0),
        Align2::CENTER_CENTER,
        t.label(),
        FontId::new(11.5, semibold()),
        tp.text,
    );
    let stroke = if selected {
        Stroke::new(2.0, accent)
    } else {
        Stroke::new(1.0, theme::mix(p.selected, p.muted, hover))
    };
    painter.rect_stroke(rect, r, stroke, StrokeKind::Outside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn pos2(x: f32, y: f32) -> egui::Pos2 {
    egui::pos2(x, y)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum SettingsPage {
    #[default]
    Appearance,
    Chat,
    Shortcuts,
    Updates,
    Boosts,
    Account,
}


impl SettingsPage {
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Chat => "Chat",
            Self::Shortcuts => "Shortcuts",
            Self::Updates => "Updates",
            Self::Boosts => "My Boosts",
            Self::Account => "Account",
        }
    }
}

const SETTINGS_INDEX: &[(SettingsPage, &str, &str)] = &[
    (SettingsPage::Appearance, "Theme", "dark light colors campfire forest ocean midnight"),
    (SettingsPage::Appearance, "Accent color", "buttons highlight palette"),
    (SettingsPage::Appearance, "Zoom", "scale UI size"),
    (SettingsPage::Appearance, "Text size", "font typography"),
    (SettingsPage::Chat, "Messages", "cozy compact density layout"),
    (SettingsPage::Chat, "Avatars", "profile pictures round square"),
    (SettingsPage::Chat, "Message timestamps", "time date"),
    (SettingsPage::Chat, "Remember last channel", "reopen switch servers history"),
    (SettingsPage::Chat, "Load images", "pictures emoji stickers icons embeds photos"),
    (SettingsPage::Chat, "Play GIFs automatically", "autoplay animation"),
    (SettingsPage::Chat, "Server member list", "sidebar members users"),
    (SettingsPage::Chat, "Desktop notifications", "mentions pings dm"),
    (SettingsPage::Chat, "Close to tray", "background minimize window"),
    (SettingsPage::Chat, "Share game and Spotify activity", "presence music playing status rich presence"),
    (SettingsPage::Chat, "Notification sound", "volume audio alert ping"),
    (SettingsPage::Chat, "Your sounds", "import audio file sound library"),
    (SettingsPage::Chat, "Per server and person", "rules mute notifications cooldown"),
    (SettingsPage::Shortcuts, "Keyboard shortcuts", "keybind keybinds hotkeys bind mouse navigation"),
    (SettingsPage::Updates, "Version", "updates download release install version"),
    (SettingsPage::Updates, "Private repo access", "github update token private"),
    (SettingsPage::Boosts, "My Boosts", "nitro apply transfer subscription perk server boost slots"),
    (SettingsPage::Account, "Signed in as", "username profile account log out logout sign out"),
    (SettingsPage::Account, "Stay signed in", "remember account login token password"),
];

pub(super) fn search_matches(query: &str, terms: &str) -> bool {
    let terms = terms.to_lowercase();
    query.split_whitespace().all(|word| terms.contains(&word.to_lowercase()))
}

fn settings_search(ui: &mut Ui, page: &mut SettingsPage, page_id: egui::Id, max_h: f32) -> bool {
    let id = page_id.with("search");
    let mut query = ui.data_mut(|data| data.get_temp::<String>(id)).unwrap_or_default();
    let response = ui.add(egui::TextEdit::singleline(&mut query)
        .id(id)
        .hint_text("Search settings")
        .char_limit(80)
        .desired_width(f32::INFINITY));
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
        response.request_focus();
    }
    let enter = (response.has_focus() || response.lost_focus())
        && ui.input(|input| input.key_pressed(egui::Key::Enter));
    let mut selected = None;
    let showing_results = !query.trim().is_empty();
    if showing_results {
        let mut any = false;
        egui::ScrollArea::vertical().max_height((max_h - 125.0).max(100.0)).show(ui, |ui| {
            for &(result, label, aliases) in SETTINGS_INDEX {
                if !search_matches(&query, &format!("{label} {} {aliases}", result.label())) {
                    continue;
                }
                let first = !any;
                any = true;
                let text = if label == result.label() { label.to_owned() } else { format!("{label}  ·  {}", result.label()) };
                if ui.add_sized([ui.available_width(), 32.0], egui::Button::new(text)).clicked() || (enter && first) {
                    selected = Some((result, label));
                }
            }
            if !any { ui.label(RichText::new("No matching settings.").color(theme::p().muted)); }
        });
        if ui.small_button("Clear search").clicked() { query.clear(); }
    }
    if let Some((result, label)) = selected {
        *page = result;
        query.clear();
        jump_to_setting(ui, label);
        ui.ctx().request_repaint();
    }
    ui.data_mut(|data| data.insert_temp(id, query));
    showing_results
}

pub(super) fn jump_to_setting(ui: &mut Ui, label: &'static str) {
    ui.data_mut(|data| data.insert_temp(egui::Id::NULL.with("settings_jump"), label));
}

fn reveal_search_match(ui: &mut Ui, label: &str) {
    let id = egui::Id::NULL.with("settings_jump");
    let matching = ui.data_mut(|data| {
        if data.get_temp::<&'static str>(id) == Some(label) {
            data.remove::<&'static str>(id);
            true
        } else {
            false
        }
    });
    if matching {
        let top = ui.next_widget_position();
        ui.scroll_to_rect(egui::Rect::from_min_size(top, vec2(1.0, 28.0)), Some(egui::Align::Center));
    }
}


/// Draws the settings panel and returns whether the user pressed Log out.
pub fn settings_ui(
    ui: &mut Ui, s: &mut Settings, account: &str, max_h: f32,
    client: &mimicord::client::Client, boosts: &mut crate::boost_ui::MyBoosts,
    spotify: &mut crate::activity::SpotifyConnection,
    rich_presence: &mut crate::rich_presence::Editor,
) -> bool {
    let mut logout = false;
    let p = theme::p();

    let page_id = ui.make_persistent_id("settings_page");
    let mut page = ui.data(|data| data.get_temp::<SettingsPage>(page_id)).unwrap_or_default();
    settings_style(ui);
    ui.set_width((ui.ctx().content_rect().width() - 56.0).clamp(240.0, 600.0));
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.add(egui::Image::from_uri(LOGO_URI).fit_to_exact_size(vec2(40.0, 40.0)).corner_radius(10));
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new("Settings").size(22.0).family(semibold()).color(p.strong));
            ui.label(RichText::new(format!("Mimicord {}", env!("CARGO_PKG_VERSION"))).small().color(p.faint));
        });
    });
    ui.add_space(8.0);
    if settings_search(ui, &mut page, page_id, max_h) {
        ui.data_mut(|data| data.insert_temp(page_id, page));
        return false;
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (value, label) in [
            (SettingsPage::Appearance, "Appearance"),
            (SettingsPage::Chat, "Chat"),
            (SettingsPage::Shortcuts, "Shortcuts"),
            (SettingsPage::Updates, "Updates"),
            (SettingsPage::Boosts, "My Boosts"),
            (SettingsPage::Account, "Account"),
        ] {
            let active = page == value;
            let text = RichText::new(label).family(semibold()).color(if active { p.accent_ink() } else { p.text });
            let mut button = egui::Button::new(text).corner_radius(18);
            if active {
                button = button.fill(p.accent).stroke(Stroke::NONE);
            }
            if ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                page = value;
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(page_id, page));
    ui.add_space(10.0);
    ui.separator();
    let content_height = (max_h - 100.0).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt(page)
        .max_height(content_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_min_width(width - 12.0);
            match page {
                SettingsPage::Appearance => {
                    card(ui, "Theme", |ui| {
                        let width = ui.available_width();
                        let columns = if width >= 460.0 { 6.0 } else if width >= 270.0 { 3.0 } else { 2.0 };
                        let tile_width = ((width + 8.0) / columns - 8.0).floor();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            for t in ThemeName::ALL {
                                let [r, g, b] = s.accent_for(t);
                                if theme_tile(ui, t, s.active_theme() == t, Color32::from_rgb(r, g, b), tile_width) {
                                    s.select_theme(t);
                                }
                            }
                        });
                    });


                    setting_row(ui, "Accent color", "Used for buttons and selections.", |ui| {
                        let accent = if s.campfire_enabled { &mut s.campfire_accent } else { &mut s.accent };
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for a in ACCENTS {
                                if swatch(ui, Color32::from_rgb(a[0], a[1], a[2]), *accent == a) {
                                    *accent = a;
                                }
                            }
                            ui.color_edit_button_srgb(accent).on_hover_text("Pick any color");
                        });
                    });
                    setting_row(ui, "Zoom", "Scales the entire interface.", |ui| {
                        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(85.0, 220.0);
                        ui.add(egui::Slider::new(&mut s.ui_scale, 0.75..=1.5)
                            .step_by(0.05)
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                    setting_row(ui, "Text size", "Changes the default text size.", |ui| {
                        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(85.0, 220.0);
                        ui.add(egui::Slider::new(&mut s.font_size, 12.0..=20.0).step_by(1.0).suffix(" pt"));
                    });
                    action_row(ui, |ui| {
                        if ui.button("Reset appearance to defaults").clicked() {
                            let (nt, tray, save) = (s.notifications, s.close_to_tray, s.save_token);
                            let folders = std::mem::take(&mut s.server_folders);
                            let ungrouped = std::mem::take(&mut s.locally_ungrouped_servers);
                            let collapsed = std::mem::take(&mut s.collapsed_discord_folders);
                            let keybinds = std::mem::take(&mut s.keybinds);
                            *s = Settings::default();
                            s.server_folders = folders;
                            s.locally_ungrouped_servers = ungrouped;
                            s.collapsed_discord_folders = collapsed;
                            s.keybinds = keybinds;
                            s.notifications = nt;
                            s.close_to_tray = tray;
                            s.save_token = save;
                        }
                    });
                }
                SettingsPage::Chat => {

                    settings_section(ui, "Chat layout");
                    setting_row(ui, "Messages", "Choose how much space each message uses.", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            choice(ui, &mut s.layout, MessageLayout::Cozy, "Cozy").on_hover_text("Avatars and grouped messages");
                            choice(ui, &mut s.layout, MessageLayout::Compact, "Compact").on_hover_text("Fits more messages");
                        });
                    });
                    setting_row(ui, "Avatars", "Choose the shape of profile pictures.", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            choice(ui, &mut s.round_avatars, true, "Round");
                            choice(ui, &mut s.round_avatars, false, "Square");
                        });
                    });
                    toggle_row(ui, "Message timestamps", "Show when messages were sent.", &mut s.show_timestamps, true);
                    toggle_row(ui, "Remember last channel", "Resume where you left off when switching servers during this session.", &mut s.remember_last_channel, true);

                    settings_section(ui, "Media and members");
                    toggle_row(ui, "Load images", "Display pictures, icons, embeds, and GIF previews.", &mut s.load_images, true);
                    toggle_row(ui, "Play GIFs automatically", "Turn this off to save bandwidth.", &mut s.animate_gifs, s.load_images);
                    toggle_row(ui, "Server member list", "Show members beside the chat.", &mut s.show_members, true);

                    settings_section(ui, "Notifications and activity");
                    toggle_row(ui, "Desktop notifications", "Notify me about DMs and mentions.", &mut s.notifications, true);
                    toggle_row(ui, "Close to tray", "Keep Mimicord running when the window closes.", &mut s.close_to_tray, true);
                    toggle_row(ui, "Share game and Spotify activity", "Detect games and Spotify on this Windows PC.", &mut s.share_activity, cfg!(windows) && !client.bot);
                    if !client.bot && let Some(account) = client.store.my_id() {
                        let current = if s.custom_activity_owner.as_deref() == Some(account) { s.custom_activity.clone() } else { String::new() };
                        setting_row(ui, "Custom playing activity", "Sets the playing label sent in your Discord presence.", |ui| {
                            let id = ui.make_persistent_id(("custom_activity_draft", client.store.my_id()));
                            let mut draft = ui.data(|data| data.get_temp::<String>(id))
                                .unwrap_or_else(|| current.clone());
                            ui.add(egui::TextEdit::singleline(&mut draft)
                                .hint_text("Game or activity name").char_limit(80));
                            ui.horizontal_wrapped(|ui| {
                                if ui.add_enabled(!draft.trim().is_empty() && draft.trim() != current, egui::Button::new("Save activity")).clicked() {
                                    s.custom_activity = draft.trim().to_owned();
                                    s.custom_activity_owner = Some(account.to_owned());
                                    draft.clone_from(&s.custom_activity);
                                }
                                if ui.add_enabled(!current.is_empty(), egui::Button::new("Clear")).clicked() {
                                    s.custom_activity.clear();
                                    s.custom_activity_owner = None;
                                    draft.clear();
                                }
                            });
                            ui.data_mut(|data| data.insert_temp(id, draft));
                        });
                        spotify.show(ui, client);
                        rich_presence.show(ui, client);
                    }

                    let sounds = crate::sound::list();
                    card(ui, "Notification sound", |ui| crate::sound::settings_ui(ui, &mut s.sounds, &sounds));
                    card(ui, "Your sounds", |ui| crate::sound::library_ui(ui, &mut s.sounds, &sounds));
                    card(ui, "Per server and person", |ui| crate::sound::rules_ui(ui, &mut s.sounds, &sounds));
                }
                SettingsPage::Shortcuts => {
                    card(ui, "Keyboard shortcuts", |ui| {
                        crate::keybinds::settings(ui, &mut s.keybinds);
                        hint(ui, "Mouse Back and Forward revisit your recently opened channels.");
                    });
                }
                SettingsPage::Updates => {
                    card(ui, "Version", |ui| crate::updatecheck::version_ui(ui, &mut s.check_updates));
                    card(ui, "Private repo access", |ui| {
                        // The token box's text lives in egui memory, never in settings.json.
                        let id = ui.make_persistent_id("update_token_draft");
                        let mut draft = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_default();
                        crate::updatecheck::access_ui(ui, &mut draft);
                        ui.data_mut(|d| d.insert_temp(id, draft));
                    });
                }
                SettingsPage::Boosts => {
                    reveal_search_match(ui, "My Boosts");
                    boosts.show(ui, client);
                }
                SettingsPage::Account => {
                    reveal_search_match(ui, "Signed in as");
                    row_surface(ui, |ui| {
                        ui.label(RichText::new("Signed in as").small().color(p.muted));
                        ui.label(RichText::new(account).size(16.0).family(semibold()).color(p.strong));
                    });
                    toggle_row(ui, "Stay signed in", crate::token::storage_note(), &mut s.save_token, crate::token::available());
                    action_row(ui, |ui| {
                        logout = danger_button(ui, "Log out").clicked();
                    });
                }
            }
            ui.add_space(20.0);
        });
    logout
}

#[cfg(test)]
mod tests {
    use super::{SETTINGS_INDEX, Settings, SettingsPage, ThemeName, search_matches, theme};

    #[test]
    fn settings_search_finds_controls_across_pages_by_their_aliases() {
        let find = |query: &str| SETTINGS_INDEX.iter().filter_map(move |&(page, label, aliases)| {
            search_matches(query, &format!("{label} {} {aliases}", page.label())).then_some((page, label))
        }).collect::<Vec<_>>();
        assert_eq!(find("spotify status"), [(SettingsPage::Chat, "Share game and Spotify activity")]);
        assert_eq!(find("NITRO transfer"), [(SettingsPage::Boosts, "My Boosts")]);
        assert!(find("not-a-setting").is_empty());
    }

    #[test]
    fn campfire_keeps_a_separate_accent_across_settings_loads() {
        let mut settings: Settings = serde_json::from_str(r#"{"theme":"Dark","accent":[10,20,30]}"#).unwrap();
        assert_eq!(settings.accent_for(ThemeName::Campfire), theme::CAMPFIRE_ACCENT);
        settings.select_theme(ThemeName::Campfire);
        settings.campfire_accent = [220, 150, 90];

        let saved = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert!(restored.active_theme() == ThemeName::Campfire);
        assert!(restored.theme == ThemeName::Dark);
        assert_eq!(restored.accent_for(restored.active_theme()), [220, 150, 90]);
        assert_eq!(restored.accent_for(ThemeName::Dark), [10, 20, 30]);
    }

    #[test]
    fn local_folder_overrides_win_over_imported_folders() {
        let mut settings = Settings::default();
        let layout = mimicord::store::ServerLayout {
            order: vec!["10".into(), "20".into(), "30".into()],
            folders: vec![("Discord".into(), vec!["10".into(), "20".into(), "30".into()])],
        };
        settings.move_server_to_folder("10", Some("Local"));
        settings.move_server_to_folder("20", None);
        let settings: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        let folders = settings.effective_folders(&layout);
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].servers, ["10"]);
        assert_eq!(folders[1].servers, ["30"]);
    }

    #[test]
    fn folder_moves_round_trip_without_duplicate_membership() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        settings.move_server_to_folder("10", Some("  Friends  "));
        settings.move_server_to_folder("20", Some("friends"));
        assert_eq!(settings.server_folders.len(), 1);
        assert_eq!(settings.server_folders[0].servers, ["10", "20"]);

        settings.server_folders[0].collapsed = true;
        settings.move_server_to_folder("10", Some("Games"));
        settings.move_server_to_folder("20", None);
        let saved = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.server_folders.len(), 1);
        assert_eq!(restored.server_folders[0].name, "Games");
        assert_eq!(restored.server_folders[0].servers, ["10"]);
    }
}
