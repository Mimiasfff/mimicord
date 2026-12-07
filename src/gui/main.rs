//! Mimicord (desktop): a lightweight Discord client.
//!
//! Network work runs on one background thread; the window only redraws when
//! you interact with it or something arrives from Discord, so it sits at
//! ~0% CPU while idle.

// No console window behind the app in release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod activity;
mod rich_presence;
#[cfg(windows)]
mod call_dock;
#[cfg(target_os = "linux")]
mod call_window;
mod account_controls;
mod audio;
mod boost_ui;
mod chat;
mod emoji;
mod images;
mod keybinds;
mod markdown;
mod media;
mod message_text;
mod notify;
mod paste;
mod poll;
mod profile;
mod server_branding;
mod server_manager;
mod server_permissions;
mod settings;
mod sound;
mod theme;
#[cfg(windows)]
mod token;
#[cfg(target_os = "linux")]
#[path = "token_linux.rs"]
mod token;
mod tray;
mod updatecheck;
mod video;
#[cfg(windows)]
mod web_window;

use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui::{
    self, Align, Button, Color32, Frame, Key, Layout, Margin, RichText, Shadow, TextEdit, UserAttentionType,
    ViewportCommand, vec2,
};
use mimicord::client::{self, Client};
use mimicord::http;
use tokio::runtime::Handle;

use images::Images;
use settings::Settings;
use theme::{LOGO_URI, semibold};
use tray::{Tray, TrayMsg};

const APP_NAME: &str = concat!("Mimicord ", env!("CARGO_PKG_VERSION"));
#[cfg(windows)]
const APP_ID: &str = "Mimicord";
#[cfg(target_os = "linux")]
const APP_ID: &str = "com.mimicord.desktop";
const ICON_PNG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_256.png"));

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    #[cfg(target_os = "linux")]
    if command.as_deref() == Some("--call-lab") {
        call_window::run();
        return Ok(());
    }
    let open_call = cfg!(windows) && command.as_deref() == Some("--call-lab");
    let gif_player = command.as_deref() == Some("--gif-player");
    if gif_player || command.as_deref() == Some("--video-player") {
        if let Some(source) = args.next()
            && let Err(error) = video::run(&source, gif_player)
        {
            rfd::MessageDialog::new()
                .set_title("Mimicord Video")
                .set_description(format!("Could not start the video player: {error}"))
                .show();
        }
        return Ok(());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to start async runtime");
    let handle = rt.handle().clone();
    std::thread::Builder::new()
        .name("network".into())
        .spawn(move || rt.block_on(std::future::pending::<()>()))
        .expect("failed to start network thread");

    notify::init(ICON_PNG);

    let icon = egui::IconData { rgba: theme::ICON_RGBA.to_vec(), width: 256, height: 256 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(APP_ID)
            .with_icon(Arc::new(icon))
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([780.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Mimicord",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            theme::install_logo(&cc.egui_ctx);
            Ok(Box::new(GuiApp::new(cc.egui_ctx.clone(), handle, open_call)))
        }),
    )
}

type LoginResult = Result<(String, bool, String), String>;

#[derive(Default)]
struct Login {
    token: String,
    error: String,
    pending: Option<mpsc::Receiver<LoginResult>>,
}

enum LoginAction {
    Submit(String),
    CallLab,
}

enum Screen {
    Login(Login),
    Chat(Box<chat::Chat>),
}

struct GuiApp {
    ctx: egui::Context,
    rt: Handle,
    screen: Screen,
    settings: Settings,
    settings_dirty: bool,
    images: Images,
    sound: sound::Player,
    tray: Option<Tray>,
    hidden: bool,
    /// Current window title, so we only update it when it changes.
    title: String,
    /// Whether the current login attempt may write to the encrypted store.
    remember_login: bool,
    session_token: Option<String>,
    want_logout: bool,
    /// Game / Spotify activity sync (started while logged in + enabled).
    activity: Option<activity::ActivitySync>,
    detected_activity: Vec<serde_json::Value>,
    #[cfg(windows)]
    call: call_dock::CallDock,
    #[cfg(target_os = "linux")]
    call: call_window::CallWindow,
}

impl GuiApp {
    fn new(ctx: egui::Context, rt: Handle, open_call: bool) -> Self {
        let mut settings = Settings::load();
        settings.save_token &= token::available();
        settings.apply(&ctx);
        let images = Images::new(ctx.clone(), rt.clone(), settings.load_images);
        let tray = Tray::new(theme::ICON_RGBA, 256, 256);
        updatecheck::init(&rt, &ctx, !open_call && settings.check_updates);
        let mut app = Self {
            ctx,
            rt,
            screen: Screen::Login(Login::default()),
            settings,
            settings_dirty: false,
            images,
            sound: sound::Player::default(),
            tray,
            hidden: false,
            title: APP_NAME.into(),
            remember_login: false,
            session_token: None,
            want_logout: false,
            activity: None,
            detected_activity: Vec::new(),
            #[cfg(windows)]
            call: call_dock::CallDock::default(),
            #[cfg(target_os = "linux")]
            call: call_window::CallWindow::default(),
        };
        if open_call {
            #[cfg(windows)]
            app.call.open();
            return app;
        }
        // Auto-login: env var wins, otherwise a saved token if enabled.
        if let Ok(t) = std::env::var("DISCORD_TOKEN")
            && !t.trim().is_empty()
        {
            app.start_login(t, false);
        } else if app.settings.save_token
            && let Some(t) = token::load()
        {
            app.start_login(t, true);
        }
        app
    }

    fn start_login(&mut self, raw: String, remember: bool) {
        let Screen::Login(login) = &mut self.screen else { return };
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let raw2 = raw.clone();
        self.rt.spawn(async move {
            let result = http::resolve(&raw2).await.map_err(|e| e.to_string());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        login.error.clear();
        login.pending = Some(rx);
        self.remember_login = remember;
    }

    fn poll_login(&mut self) {
        let Screen::Login(login) = &mut self.screen else { return };
        let Some(rx) = &login.pending else { return };
        let Ok(result) = rx.try_recv() else { return };
        login.pending = None;
        match result {
            Err(e) => {
                login.error = e;
                self.remember_login = false;
            }
            Ok((tok, bot, _name)) => {
                let ctx = self.ctx.clone();
                let (tx, rx) = client::channel(Some(Arc::new(move || ctx.request_repaint())));
                match Client::start(tok.clone(), bot, tx, self.rt.clone()) {
                    Ok(client) => {
                        self.session_token = Some(tok);
                        if self.remember_login {
                            self.sync_saved_token();
                        }
                        self.screen = Screen::Chat(Box::new(chat::Chat::new(client, rx)));
                    }
                    Err(e) => login.error = e.to_string(),
                }
            }
        }
    }

    fn show_window(&mut self) {
        self.hidden = false;
        self.ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn hide_window(&mut self) {
        self.hidden = true;
        self.ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn sync_saved_token(&self) {
        if self.settings.save_token {
            if let Some(token) = &self.session_token {
                token::save(token);
            }
        } else {
            token::clear();
        }
    }

    fn logout(&mut self) {
        self.call.close();
        token::clear();
        self.session_token = None;
        self.remember_login = false;
        // Dropping the Chat drops the Client, whose dropped receiver stops the
        // gateway task on its next send.
        self.images.stop_audio();
        self.screen = Screen::Login(Login::default());
        self.images.set_enabled(false);
        self.images.set_enabled(self.settings.load_images);
        self.set_title(APP_NAME);
    }

    fn set_title(&mut self, title: &str) {
        if self.title != title {
            self.title = title.to_string();
            self.ctx.send_viewport_cmd(ViewportCommand::Title(title.to_string()));
        }
    }
}

impl eframe::App for GuiApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_login();
        self.images.pump();
        // "Update now"/"Restart now" quit for real, even with close-to-tray on.
        if updatecheck::take_quit_request() {
            self.settings.save();
            self.settings_dirty = false;
            self.tray = None;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }

        let focused = ctx.input(|i| i.focused);
        let mut typing_active = false;
        let mut badge = 0usize;
        // Stop activity sync when logged out.
        if !matches!(self.screen, Screen::Chat(_)) {
            self.activity = None;
            self.detected_activity.clear();
        }
        if let Screen::Chat(chat) = &mut self.screen {
            chat.client.focused = focused && !self.hidden;
            chat.pump();

            // Sync this PC's game / Spotify activity to Discord (user accounts).
            let want_activity = self.settings.share_activity && !chat.client.bot;
            if want_activity && self.activity.is_none() {
                self.activity = Some(activity::ActivitySync::start(&self.rt, ctx));
            } else if !want_activity && self.activity.is_some() {
                self.activity = None; // Drop stops the poll task.
                self.detected_activity.clear();
            }
            if let Some(sync) = &self.activity
                && let Some(acts) = sync.take()
            {
                self.detected_activity = acts;
            }
            let mut activities = self.detected_activity.clone();
            let name = self.settings.custom_activity.trim();
            if !name.is_empty() && self.settings.custom_activity_owner.as_deref() == chat.client.store.my_id() {
                let name: String = name.chars().take(80).collect();
                activities.retain(|activity| activity["type"] != 0);
                activities.insert(0, serde_json::json!({"name": name, "type": 0}));
            }
            chat.client.set_activities(activities);

            // Fire notifications and flash the taskbar for DMs/mentions.
            let notes = std::mem::take(&mut chat.client.notifications);
            if !notes.is_empty() {
                if self.settings.notifications {
                    for n in &notes {
                        notify::show(&self.rt, n);
                    }
                }
                if !chat.client.focused {
                    ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
                }
            }
            let alerts = std::mem::take(&mut chat.client.alerts);
            self.sound.alert(&self.settings.sounds, &alerts);
            badge = chat.client.store.mentioned.len();
            typing_active = chat.client.store.typing.values().flatten().count() > 0;
        }

        // Title badge like "(3) Mimicord".
        let title = if badge > 0 { format!("({badge}) {APP_NAME}") } else { APP_NAME.to_string() };
        self.set_title(&title);

        // Tray actions.
        if let Some(tray) = &self.tray {
            match tray.poll() {
                Some(TrayMsg::Show) => self.show_window(),
                Some(TrayMsg::Quit) => {
                    self.tray = None;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                None => {}
            }
        }

        // Close button: hide to tray instead of quitting (when enabled & tray up).
        if ctx.input(|i| i.viewport().close_requested()) {
            let logged_in = matches!(self.screen, Screen::Chat(_));
            if self.settings.close_to_tray && self.tray.is_some() && logged_in {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide_window();
            }
        }

        // Keep processing while hidden (to catch tray clicks) and while people
        // are typing (so the indicator expires). Otherwise stay event-driven.
        if self.hidden || (cfg!(target_os = "linux") && self.tray.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(300));
        } else if typing_active {
            ctx.request_repaint_after(Duration::from_millis(900));
        }

        if self.settings_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.settings.save();
            self.settings_dirty = false;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Skip drawing entirely while hidden in the tray.
        if self.hidden {
            return;
        }

        // "Update available" banner across the top.
        updatecheck::banner(ui);

        #[cfg(windows)]
        let at_login = matches!(self.screen, Screen::Login(_));
        #[cfg(windows)]
        let call_area = self.call.panel(ui, at_login);
        #[cfg(windows)]
        let cover_login = at_login && self.call.expanded();
        #[cfg(not(windows))]
        let cover_login = false;

        let before = self.settings.clone();
        match &mut self.screen {
            Screen::Chat(chat) => {
                chat.ui(ui, &mut self.settings, &mut self.images);
                if chat.call_lab_requested() {
                    self.call.open();
                    ui.ctx().request_repaint();
                }
                if chat.logout_requested() {
                    self.want_logout = true;
                }
            }
            Screen::Login(login) if !cover_login => {
                if let Some(action) = login_ui(ui, login, &mut self.settings.save_token) {
                    match action {
                        LoginAction::Submit(tok) => self.start_login(tok, true),
                        LoginAction::CallLab => {
                            self.call.open();
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            Screen::Login(_) => {}
        }
        if self.want_logout {
            self.want_logout = false;
            self.logout();
        }
        #[cfg(windows)]
        {
            let modal = ui.ctx().memory(|memory| memory.top_modal_layer().is_some())
                || egui::Popup::is_any_open(ui.ctx())
                || matches!(&self.screen, Screen::Chat(chat) if chat.call_lab_obscured());
            self.call.sync(_frame, ui.ctx(), call_area.filter(|_| !modal));
        }
        if self.settings != before {
            self.settings.apply(ui.ctx());
            if self.settings.load_images != before.load_images {
                self.images.set_enabled(self.settings.load_images);
            }
            if self.settings.save_token != before.save_token {
                self.sync_saved_token();
                self.settings.save();
                self.settings_dirty = false;
            } else {
                self.settings_dirty = true;
            }
        }
    }
}

/// Draws the login card. Returns an action when the user submits or grabs.
fn login_ui(ui: &mut egui::Ui, login: &mut Login, keep: &mut bool) -> Option<LoginAction> {
    let p = theme::p();
    let mut action = None;
    egui::CentralPanel::default().frame(Frame::new().fill(p.rail)).show(ui, |ui| {
        // Soft accent glow behind the card: a radial gradient (no banding).
        let center = ui.max_rect().center() - vec2(0.0, 30.0);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(center, p.accent.linear_multiply(0.16));
        let n = 96u32;
        for i in 0..=n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(center + vec2(a.cos(), a.sin()) * 560.0, Color32::TRANSPARENT);
        }
        for i in 1..=n {
            mesh.add_triangle(0, i, i + 1);
        }
        ui.painter().add(egui::Shape::mesh(mesh));

        ui.add_space((ui.available_height() / 2.0 - 250.0).max(20.0));
        ui.vertical_centered(|ui| {
            Frame::new()
                .fill(p.bg)
                .corner_radius(20)
                .inner_margin(Margin::same(36))
                .shadow(Shadow { offset: [0, 18], blur: 60, spread: 0, color: Color32::from_black_alpha(150) })
                .show(ui, |ui| {
                    ui.set_width(380.0);
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        ui.add(egui::Image::from_uri(LOGO_URI).fit_to_exact_size(vec2(92.0, 92.0)).corner_radius(22));
                        ui.add_space(14.0);
                        ui.label(RichText::new("Welcome to Mimicord").size(25.0).family(semibold()).color(p.strong));
                        ui.label(RichText::new("yes discord but no suck").color(p.muted));
                    });
                    ui.add_space(24.0);
                    let busy = login.pending.is_some();

                    ui.label(RichText::new("TOKEN").size(11.5).family(semibold()).color(p.faint));
                    ui.add_space(4.0);
                    let mut resp = None;
                    Frame::new().fill(p.input).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                        resp = Some(ui.add_enabled(
                            !busy,
                            TextEdit::singleline(&mut login.token)
                                .password(true)
                                .hint_text(RichText::new("Paste your account or bot token").color(p.faint))
                                .desired_width(f32::INFINITY)
                                .frame(Frame::NONE),
                        ));
                    });
                    let resp = resp.expect("token field");
                    if !busy && login.token.is_empty() && !resp.has_focus() {
                        resp.request_focus();
                    }
                    let pressed_enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));

                    ui.add_space(10.0);
                    ui.add_enabled(token::available(), egui::Checkbox::new(keep, "Keep me signed in on this device"));

                    ui.add_space(14.0);
                    let label = if busy { "Checking…" } else { "Log in" };
                    let can_submit = !busy && !login.token.trim().is_empty();
                    let clicked = ui
                        .add_enabled(
                            can_submit,
                            Button::new(RichText::new(label).family(semibold()).color(Color32::WHITE))
                                .fill(p.accent)
                                .corner_radius(10)
                                .min_size(vec2(ui.available_width(), 44.0)),
                        )
                        .clicked();
                    if (clicked || pressed_enter) && can_submit {
                        action = Some(LoginAction::Submit(login.token.clone()));
                    }
                    if !login.error.is_empty() {
                        ui.add_space(10.0);
                        ui.colored_label(p.red, &login.error);
                    }
                    ui.add_space(16.0);
                    let saved_note = if *keep || !token::available() {
                        token::storage_note()
                    } else {
                        "Your token stays in memory only and is never saved."
                    };
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        ui.label(RichText::new(saved_note).small().color(p.faint));
                        ui.add_space(8.0);
                        if ui.small_button("Call Lab").clicked() {
                            action = Some(LoginAction::CallLab);
                        }
                    });
                });
        });
    });
    action
}
