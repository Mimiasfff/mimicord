//! User preferences stored in the current user’s configuration directory.
//! The Discord token is never saved here.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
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
    pub keybinds: Vec<crate::keybinds::Binding>,
}

const PINK: [u8; 3] = [232, 93, 130];

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeName::Dark,
            accent: PINK,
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
            keybinds: crate::keybinds::defaults(),
        }
    }
}

const ACCENTS: [[u8; 3]; 8] = [
    PINK,
    [88, 101, 242],
    [35, 165, 90],
    [242, 63, 67],
    [240, 178, 50],
    [0, 168, 252],
    [155, 89, 182],
    [230, 126, 34],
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
    pub fn apply(&self, ctx: &egui::Context) {
        theme::apply(ctx, self.theme, self.accent, self.font_size);
        ctx.set_zoom_factor(self.ui_scale);
    }
}

/// A titled, rounded card section.
fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    let p = theme::p();
    ui.add_space(22.0);
    ui.label(RichText::new(title).size(15.0).family(semibold()).color(p.strong));
    ui.add_space(8.0);
    let tint = theme::mix(p.bg, p.strong, if p.light { 0.0 } else { 0.05 });
    let fill = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), if p.light { 174 } else { 158 });
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, p.glass_border()))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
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
fn theme_tile(ui: &mut Ui, t: ThemeName, selected: bool, accent: Color32) -> bool {
    let p = theme::p();
    let tp = t.palette();
    let (rect, resp) = ui.allocate_exact_size(vec2(86.0, 64.0), Sense::click());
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
    Account,
}

/// Draws the settings panel and returns whether the user pressed Log out.
pub fn settings_ui(ui: &mut Ui, s: &mut Settings, account: &str, max_h: f32) -> bool {
    let mut logout = false;
    let p = theme::p();
    let accent = Color32::from_rgb(s.accent[0], s.accent[1], s.accent[2]);
    let page_id = ui.make_persistent_id("settings_page");
    let mut page = ui.data(|data| data.get_temp::<SettingsPage>(page_id)).unwrap_or_default();
    settings_style(ui);
    ui.set_width((ui.ctx().content_rect().width() - 56.0).clamp(260.0, 508.0));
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
    ui.add_space(16.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (value, label) in [
            (SettingsPage::Appearance, "Appearance"),
            (SettingsPage::Chat, "Chat"),
            (SettingsPage::Shortcuts, "Shortcuts"),
            (SettingsPage::Updates, "Updates"),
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
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(width - 12.0);
            match page {
                SettingsPage::Appearance => {
                    card(ui, "Theme", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            for t in ThemeName::ALL {
                                if theme_tile(ui, t, s.theme == t, accent) {
                                    s.theme = t;
                                }
                            }
                        });
                    });

                    card(ui, "Accent color", |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for a in ACCENTS {
                                if swatch(ui, Color32::from_rgb(a[0], a[1], a[2]), s.accent == a) {
                                    s.accent = a;
                                }
                            }
                            ui.add_space(10.0);
                            ui.color_edit_button_srgb(&mut s.accent).on_hover_text("Pick any color");
                        });
                    });

                    card(ui, "Scale and text", |ui| {
                        egui::Grid::new("size_grid").num_columns(2).spacing([24.0, 14.0]).show(ui, |ui| {
                            ui.label("Zoom");
                            ui.add(
                                egui::Slider::new(&mut s.ui_scale, 0.75..=1.5)
                                    .step_by(0.05)
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            );
                            ui.end_row();
                            ui.label("Text size");
                            ui.add(egui::Slider::new(&mut s.font_size, 12.0..=20.0).step_by(1.0).suffix(" pt"));
                            ui.end_row();
                        });
                    });
                    ui.add_space(22.0);
                    ui.horizontal(|ui| {
                        if ui.button("Reset appearance to defaults").clicked() {
                            // Keep the account/login-related flags; only reset appearance.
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
                    card(ui, "Chat layout", |ui| {
                        egui::Grid::new("layout_grid").num_columns(2).spacing([24.0, 14.0]).show(ui, |ui| {
                            ui.label("Messages");
                            ui.horizontal(|ui| {
                                choice(ui, &mut s.layout, MessageLayout::Cozy, "Cozy").on_hover_text("Avatars and grouped messages");
                                choice(ui, &mut s.layout, MessageLayout::Compact, "Compact")
                                    .on_hover_text("One line per message, fits more");
                            });
                            ui.end_row();
                            ui.label("Avatars");
                            ui.horizontal(|ui| {
                                choice(ui, &mut s.round_avatars, true, "Round");
                                choice(ui, &mut s.round_avatars, false, "Square");
                            });
                            ui.end_row();
                        });
                        ui.add_space(8.0);
                        ui.checkbox(&mut s.show_timestamps, "Show timestamps");
                        ui.checkbox(&mut s.remember_last_channel, "Reopen the last channel when switching servers")
                            .on_hover_text("Remembers channels for the current session");
                    });

                    card(ui, "Media and members", |ui| {
                        ui.checkbox(&mut s.load_images, "Load images (pictures, icons, embeds, GIFs)");
                        ui.add_enabled(s.load_images, egui::Checkbox::new(&mut s.animate_gifs, "Play GIFs automatically"));
                        ui.checkbox(&mut s.show_members, "Show member list in servers");
                        hint(ui, "Turning images or GIFs off uses less memory, CPU and bandwidth.");
                    });

                    card(ui, "Notifications", |ui| {
                        ui.checkbox(&mut s.notifications, "Desktop notifications for DMs and mentions");
                        ui.checkbox(&mut s.close_to_tray, "Closing the window keeps Mimicord running in the tray");
                    });

                    card(ui, "Activity status", |ui| {
                        ui.checkbox(&mut s.share_activity, "Share my game & Spotify activity to Discord");
                        hint(
                            ui,
                            "Shows what you're playing (and what Spotify is playing) to others, like Discord's own game detection. Windows only; user accounts only.",
                        );
                    });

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
                SettingsPage::Account => {
                    card(ui, "Signed in as", |ui| {
                        ui.label(RichText::new(account).size(16.0).family(semibold()).color(p.strong));
                        ui.add_enabled(
                            crate::token::available(),
                            egui::Checkbox::new(&mut s.save_token, "Stay signed in on this device"),
                        );
                        hint(ui, crate::token::storage_note());
                        ui.add_space(10.0);
                        if danger_button(ui, "Log out").clicked() {
                            logout = true;
                        }
                    });
                }
            }
            ui.add_space(20.0);
        });
    logout
}

#[cfg(test)]
mod tests {
    use super::Settings;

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
