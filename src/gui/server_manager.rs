use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Button, Context, Modal, RichText, ScrollArea, Ui};
use mimicord::client::Client;
use mimicord::model::{Channel, sf};
use mimicord::server_admin::{
    BAN, BanEntry, CHANNELS, GUILD, KICK, MESSAGES, ROLES, ServerAccess, ServerAction, TIMEOUT,
};
use serde_json::Value;

use crate::images::Images;
use crate::server_branding::Branding;
use crate::settings::{action_row, choice, primary_button, row_surface, setting_row};
use crate::theme;

#[derive(Default)]
pub struct ServerManager {
    access: HashMap<String, Result<ServerAccess, String>>,
    access_job: Option<(String, Receiver<Result<ServerAccess, String>>)>,
    job: Option<Receiver<Update>>,
    panel: Option<Panel>,
    confirmation: Option<Confirmation>,
    feedback: Option<(bool, String)>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Page {
    Overview,
    Branding,
    Boosts,
    Channels,
    Roles,
    Permissions,
    Audit,
    Bans,
}

struct Panel {
    guild: String,
    page: Page,
    query: String,
    overview: Option<Overview>,
    branding: Branding,
    boosters: Option<Vec<(String, usize)>>,
    powerups: crate::boost_ui::Powerups,
    edit: Option<Edit>,
    channels: Option<Vec<Channel>>,
    permissions: crate::server_permissions::Editor,
    audit: Option<Vec<(String, String)>>,
    audit_before: Option<String>,
    bans: Option<Vec<BanEntry>>,
    after: Option<String>,
}

struct Overview {
    name: String,
    description: String,
    verification: u8,
}

struct Edit {
    id: Option<String>,
    name: String,
    kind: u8,
}

pub enum Target {
    Member {
        id: String,
        name: String,
        action: Option<MemberAction>,
    },
    Message {
        channel: String,
        id: String,
        author: String,
        own: bool,
    },
    Banned {
        id: String,
        name: String,
    },
}

struct Confirmation {
    guild: String,
    target: Target,
    reason: String,
    minutes: u32,
    purge_days: u32,
    selected: Option<MemberAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MemberAction {
    Timeout,
    RemoveTimeout,
    Kick,
    Ban,
}

impl MemberAction {
    fn label(self) -> &'static str {
        match self {
            Self::Timeout => "Timeout",
            Self::RemoveTimeout => "Remove timeout",
            Self::Kick => "Kick",
            Self::Ban => "Ban",
        }
    }

    fn permission(self) -> u128 {
        match self {
            Self::Timeout | Self::RemoveTimeout => TIMEOUT,
            Self::Kick => KICK,
            Self::Ban => BAN,
        }
    }
}

enum Update {
    Audit(String, Result<mimicord::server_admin::AuditLog, String>),
    Boosters(String, Result<Vec<mimicord::boosts::GuildBooster>, String>),
    Channels(String, Result<Vec<Channel>, String>),
    Bans(String, Result<Vec<BanEntry>, String>),
    Saved {
        guild: String,
        action: ServerAction,
        result: Result<Value, String>,
    },
    OwnDelete {
        channel: String,
        message: String,
        result: Result<(), String>,
    },
}

impl ServerManager {
    pub fn is_open(&self) -> bool {
        self.panel.is_some() || self.confirmation.is_some()
    }

    pub fn ensure_access(&mut self, ctx: &Context, client: &Client, guild: &str) {
        if self.access_job.is_some() || self.access.contains_key(guild) || sf(guild) == 0 {
            return;
        }
        let Some(actor) = client.store.my_id().map(str::to_owned) else {
            return;
        };
        let guild = guild.to_owned();
        let requested = guild.clone();
        let wake = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let (http, rt) = client.server_transport();
        rt.spawn(async move {
            let _ = tx.send(
                http.server_access(&requested, &actor)
                    .await
                    .map_err(|error| error.to_string()),
            );
            wake.request_repaint();
        });
        self.access_job = Some((guild, rx));
    }

    pub fn open(&mut self, ctx: &Context, client: &Client, guild: String) {
        self.feedback = None;
        if self.access.get(&guild).is_some_and(Result::is_err) {
            self.access.remove(&guild);
        }
        self.ensure_access(ctx, client, &guild);
        self.panel = Some(Panel {
            guild,
            page: Page::Overview,
            query: String::new(),
            overview: None,
            branding: Branding::default(),
            boosters: None,
            powerups: Default::default(),
            edit: None,
            channels: None,
            permissions: crate::server_permissions::Editor::default(),
            audit: None,
            audit_before: None,
            bans: None,
            after: None,
        });
    }

    pub fn open_boosts(&mut self, ctx: &Context, client: &Client, guild: String) {
        self.open(ctx, client, guild);
        if let Some(panel) = &mut self.panel {
            panel.page = Page::Boosts;
        }
    }

    pub fn member_menu(
        &self,
        ui: &mut Ui,
        guild: &str,
        user: &str,
        name: &str,
        me: Option<&str>,
    ) -> Option<Target> {
        if me == Some(user) || sf(user) == 0 || sf(guild) == 0 {
            return None;
        }
        let mut chosen = None;
        if let Some(Ok(access)) = self.access.get(guild) {
            if access.server.owner_id == user
                || ![KICK, BAN, TIMEOUT]
                    .into_iter()
                    .any(|flag| access.allows(flag))
            {
                return None;
            }
            ui.menu_button("Moderate member", |ui| {
                for action in [
                    MemberAction::Timeout,
                    MemberAction::RemoveTimeout,
                    MemberAction::Kick,
                    MemberAction::Ban,
                ] {
                    if access.allows(action.permission()) && ui.button(action.label()).clicked() {
                        chosen = Some(Target::Member {
                            id: user.to_owned(),
                            name: name.to_owned(),
                            action: Some(action),
                        });
                        ui.close_kind(egui::UiKind::Menu);
                    }
                }
            });
        } else if ui.button("Moderate member").clicked() {
            ui.close();
            chosen = Some(Target::Member {
                id: user.to_owned(),
                name: name.to_owned(),
                action: None,
            });
        }
        chosen
    }

    pub fn can_offer_delete(&self, guild: &str, channel: Option<&Channel>) -> bool {
        if sf(guild) == 0 {
            return false;
        }
        if let Some(flags) = channel
            .and_then(|channel| channel.permissions.as_deref())
            .and_then(|raw| raw.parse::<u128>().ok())
        {
            return flags & MESSAGES != 0;
        }
        self.access
            .get(guild)
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|access| {
                channel.map_or_else(
                    || access.allows(MESSAGES),
                    |channel| access.channel_allows(&channel.permission_overwrites, MESSAGES),
                )
            })
    }

    pub fn confirm(&mut self, ctx: &Context, client: &Client, guild: String, target: Target) {
        if self.job.is_some() {
            return;
        }
        self.feedback = None;
        let selected = if let Target::Member { action, .. } = &target {
            self.ensure_access(ctx, client, &guild);
            *action
        } else {
            None
        };
        self.confirmation = Some(Confirmation {
            guild,
            target,
            reason: String::new(),
            minutes: 10,
            purge_days: 0,
            selected,
        });
    }

    pub fn show(&mut self, ctx: &Context, client: &mut Client, images: &mut Images) {
        self.poll(client);
        if let Some(guild) = self
            .confirmation
            .as_ref()
            .map(|c| c.guild.clone())
            .or_else(|| self.panel.as_ref().map(|p| p.guild.clone()))
        {
            self.ensure_access(ctx, client, &guild);
        }
        self.show_settings(ctx, client, images);
        self.show_confirmation(ctx, client);
    }

    fn poll(&mut self, client: &mut Client) {
        if let Some((guild, receiver)) = &self.access_job
            && let Ok(result) = receiver.try_recv()
        {
            if let Ok(access) = &result
                && let Some(server) = client
                    .store
                    .guilds
                    .iter_mut()
                    .find(|server| server.id == *guild)
            {
                server.boosts.level = server.boosts.level.or(access.server.boosts.level);
                server.boosts.count = server.boosts.count.or(access.server.boosts.count);
                server.boosts.show_in_header = server
                    .boosts
                    .show_in_header
                    .or(access.server.boosts.show_in_header);
            }
            self.access.insert(guild.clone(), result);
            self.access_job = None;
        }
        let Some(update) = self
            .job
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        else {
            return;
        };
        self.job = None;
        match update {
            Update::Audit(guild, result) => match result {
                Ok(log) => {
                    if let Some(panel) = &mut self.panel
                        && panel.guild == guild
                    {
                        panel.audit_before = (log.audit_log_entries.len() == 50)
                            .then(|| log.audit_log_entries.last().map(|entry| entry.id.clone()))
                            .flatten();
                        let rows = panel.audit.get_or_insert_default();
                        for entry in log.audit_log_entries {
                            let actor = entry
                                .user_id
                                .as_deref()
                                .map(|id| {
                                    log.users
                                        .iter()
                                        .find(|user| user.id == id)
                                        .map(|user| user.display())
                                        .or_else(|| client.store.users.get(id).map(String::as_str))
                                        .unwrap_or(id)
                                })
                                .unwrap_or("Discord");
                            let when = chrono::DateTime::from_timestamp_millis(
                                ((sf(&entry.id) >> 22) + 1_420_070_400_000) as i64,
                            )
                            .map(|date| {
                                date.with_timezone(&chrono::Local)
                                    .format("%d %b %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                            let target = entry
                                .target_id
                                .as_deref()
                                .map_or(String::new(), |id| format!(" · Target {id}"));
                            let reason = entry
                                .reason
                                .as_deref()
                                .map_or(String::new(), |reason| format!(" · {reason}"));
                            rows.push((
                                format!("{} · {actor}", entry.label()),
                                format!("{when}{target}{reason}"),
                            ));
                        }
                    }
                }
                Err(error) => self.feedback = Some((false, error)),
            },
            Update::Boosters(guild, result) => match result {
                Ok(boosters) => {
                    if let Some(panel) = &mut self.panel
                        && panel.guild == guild
                    {
                        let mut roster = HashMap::new();
                        for booster in boosters
                            .into_iter()
                            .filter(|entry| !entry.ended && entry.pause_ends_at.is_none())
                        {
                            let name = booster
                                .user
                                .as_ref()
                                .map(|user| user.display())
                                .filter(|name| !name.is_empty())
                                .or_else(|| {
                                    client.store.users.get(&booster.user_id).map(String::as_str)
                                })
                                .unwrap_or("Unknown member");
                            let entry = roster
                                .entry(booster.user_id)
                                .or_insert((name.to_owned(), 0));
                            entry.1 += 1;
                        }
                        let mut roster: Vec<_> = roster.into_values().collect();
                        roster.sort_by_cached_key(|(name, count)| {
                            (std::cmp::Reverse(*count), name.to_lowercase())
                        });
                        panel.boosters = Some(roster);
                    }
                }
                Err(error) => self.feedback = Some((false, error)),
            },
            Update::Channels(guild, result) => match result {
                Ok(mut channels) => {
                    channels.sort_by_key(|channel| (channel.position, sf(&channel.id)));
                    if let Some(panel) = &mut self.panel
                        && panel.guild == guild
                    {
                        panel.channels = Some(channels);
                    }
                }
                Err(error) => self.feedback = Some((false, error)),
            },
            Update::Bans(guild, result) => match result {
                Ok(bans) => {
                    if let Some(panel) = &mut self.panel
                        && panel.guild == guild
                    {
                        panel.after =
                            (bans.len() == 50).then(|| bans.last().unwrap().user.id.clone());
                        panel.bans.get_or_insert_default().extend(bans);
                    }
                }
                Err(error) => self.feedback = Some((false, error)),
            },
            Update::Saved {
                guild,
                action,
                result,
            } => match result {
                Ok(value) => {
                    match &action {
                        ServerAction::Overview { .. }
                        | ServerAction::BrandImage { .. }
                        | ServerAction::BoostHeader { .. } => {
                            client.store.on_guild_update(&value);
                        }
                        ServerAction::CreateChannel { .. } | ServerAction::RenameChannel { .. } => {
                            client.store.upsert_channel(&value);
                        }
                        ServerAction::DeleteMessage {
                            channel, message, ..
                        } => {
                            client.store.delete_messages(channel, &[message]);
                        }
                        _ => {}
                    }
                    if let Some(panel) = &mut self.panel
                        && panel.guild == guild
                    {
                        panel.edit = None;
                        panel.branding.saved(&action);
                        match &action {
                            ServerAction::CreateChannel { .. }
                            | ServerAction::RenameChannel { .. } => panel.channels = None,
                            ServerAction::ChannelOverride { .. } => {
                                panel.channels = None;
                                panel.permissions = Default::default();
                            }
                            ServerAction::RolePermissions { .. } => {
                                panel.permissions = Default::default();
                            }
                            ServerAction::Unban { user } => {
                                if let Some(bans) = &mut panel.bans {
                                    bans.retain(|ban| ban.user.id != *user);
                                }
                            }
                            _ => {}
                        }
                    }
                    if matches!(
                        action,
                        ServerAction::Overview { .. }
                            | ServerAction::BrandImage { .. }
                            | ServerAction::Vanity { .. }
                            | ServerAction::BoostHeader { .. }
                            | ServerAction::RolePermissions { .. }
                            | ServerAction::CreateRole { .. }
                            | ServerAction::RenameRole { .. }
                    ) {
                        self.access.remove(&guild);
                    }
                    self.confirmation = None;
                    self.feedback = Some((true, "Saved to Discord.".into()));
                    client.status = "Server action completed.".into();
                }
                Err(error) => self.feedback = Some((false, error)),
            },
            Update::OwnDelete {
                channel,
                message,
                result,
            } => match result {
                Ok(()) => {
                    client.store.delete_messages(&channel, &[&message]);
                    self.confirmation = None;
                    client.status = "Message deleted.".into();
                }
                Err(error) => self.feedback = Some((false, error)),
            },
        }
    }

    fn submit(
        &mut self,
        ctx: &Context,
        client: &Client,
        guild: String,
        action: ServerAction,
        reason: String,
    ) {
        if self.job.is_some() {
            return;
        }
        let Some(actor) = client.store.my_id().map(str::to_owned) else {
            return;
        };
        let (http, rt) = client.server_transport();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.feedback = None;
        rt.spawn(async move {
            let event = if let ServerAction::DeleteMessage {
                channel,
                message,
                own: true,
            } = action
            {
                let result = http
                    .delete_message(&channel, &message)
                    .await
                    .map_err(|error| error.to_string());
                Update::OwnDelete {
                    channel,
                    message,
                    result,
                }
            } else {
                let result = http
                    .server_action(&guild, &actor, action.clone(), &reason)
                    .await
                    .map_err(|error| error.to_string());
                Update::Saved {
                    guild,
                    action,
                    result,
                }
            };
            let _ = tx.send(event);
            wake.request_repaint();
        });
        self.job = Some(rx);
    }

    fn load_page(
        &mut self,
        ctx: &Context,
        client: &Client,
        guild: String,
        page: Page,
        after: Option<String>,
    ) {
        if self.job.is_some() {
            return;
        }
        let (http, rt) = client.server_transport();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.feedback = None;
        rt.spawn(async move {
            let event = if page == Page::Audit {
                let result = http
                    .audit_log(&guild, after.as_deref())
                    .await
                    .map_err(|error| error.to_string());
                Update::Audit(guild, result)
            } else if page == Page::Boosts {
                let result = http
                    .guild_boosters(&guild)
                    .await
                    .map_err(|error| error.to_string());
                Update::Boosters(guild, result)
            } else if page == Page::Channels {
                let result = http
                    .server_channels(&guild)
                    .await
                    .map_err(|error| error.to_string());
                Update::Channels(guild, result)
            } else {
                let result = http
                    .server_bans(&guild, after.as_deref())
                    .await
                    .map_err(|error| error.to_string());
                Update::Bans(guild, result)
            };
            let _ = tx.send(event);
            wake.request_repaint();
        });
        self.job = Some(rx);
    }

    fn show_settings(&mut self, ctx: &Context, client: &Client, images: &mut Images) {
        let Some(panel) = &mut self.panel else { return };
        let guild = panel.guild.clone();
        let access = self.access.get(&guild);
        let mut close = false;
        let mut load = None;
        let mut submit = None;
        let mut unban = None;
        let mut refresh = false;
        let busy = self.job.is_some();
        let response = Modal::new(egui::Id::NULL.with("server_manager")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(240.0, 680.0));
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.heading("Server settings");
            match access {
                Some(Ok(access)) => {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&access.server.name).color(theme::p().muted),
                        )
                        .truncate(),
                    );
                    ui.add_space(4.0);
                    let (searching, selected) = server_search(ui, panel, access);
                    if let Some(page) = selected
                        && ((page == Page::Channels && panel.channels.is_none())
                            || (page == Page::Bans && panel.bans.is_none()))
                    {
                        load = Some((page, None));
                    }
                    if !searching {
                        ui.horizontal_wrapped(|ui| {
                            for (page, label) in [
                                (Page::Overview, "Overview"),
                                (Page::Branding, "Branding"),
                                (Page::Boosts, "Boosts"),
                                (Page::Channels, "Channels"),
                                (Page::Roles, "Roles"),
                                (Page::Permissions, "Permissions"),
                                (Page::Audit, "Audit Log"),
                                (Page::Bans, "Bans"),
                            ] {
                                if (page == Page::Bans && !access.allows(BAN))
                                    || (page == Page::Audit
                                        && !access.allows(mimicord::server_admin::VIEW_AUDIT_LOG))
                                    || (page == Page::Permissions && !access.allows(ROLES))
                                {
                                    continue;
                                }
                                let previous = panel.page;
                                if choice(ui, &mut panel.page, page, label).clicked()
                                    && page != previous
                                {
                                    panel.edit = None;
                                    if (page == Page::Channels && panel.channels.is_none())
                                        || (page == Page::Bans && panel.bans.is_none())
                                    {
                                        load = Some((page, None));
                                    }
                                }
                            }
                        });
                        ui.separator();

                        ScrollArea::vertical()
                            .id_salt(("server_settings", &panel.guild, panel.page))
                            .auto_shrink([false, true])
                            .max_height((ctx.content_rect().height() - 260.0).clamp(120.0, 500.0))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                match panel.page {
                                    Page::Overview => {
                                        submit =
                                            overview_page(ui, &mut panel.overview, access, busy)
                                    }
                                    Page::Branding => {
                                        submit = panel.branding.show(ui, access, images, busy);
                                    }
                                    Page::Boosts => {
                                        let server = client
                                            .store
                                            .guilds
                                            .iter()
                                            .find(|server| server.id == guild);
                                        let status = server.map_or_else(
                                            || access.server.boosts.clone(),
                                            |gateway| {
                                                let mut stats = access.server.boosts.clone();
                                                stats.level = gateway.boosts.level.or(stats.level);
                                                stats.count = gateway.boosts.count.or(stats.count);
                                                stats.show_in_header = gateway
                                                    .boosts
                                                    .show_in_header
                                                    .or(stats.show_in_header);
                                                stats
                                            },
                                        );
                                        let url = server.map_or_else(
                                            || format!("https://discord.com/channels/{guild}"),
                                            crate::boost_ui::server_url,
                                        );
                                        let (action, branding) = crate::boost_ui::server_page(
                                            ui, access, &status, &url, busy,
                                        );
                                        submit = action;
                                        if branding {
                                            panel.page = Page::Branding;
                                        }
                                        if !client.bot {
                                            panel.powerups.show(ui, client, access);
                                            ui.separator();
                                            if ui
                                                .add_enabled(
                                                    !busy,
                                                    Button::new(if panel.boosters.is_some() {
                                                        "Refresh boosters"
                                                    } else {
                                                        "Show boosters"
                                                    }),
                                                )
                                                .clicked()
                                            {
                                                load = Some((Page::Boosts, None));
                                            }
                                            if let Some(boosters) = &panel.boosters {
                                                if boosters.is_empty() {
                                                    ui.label("No active boosters reported.");
                                                }
                                                for (name, count) in boosters {
                                                    row_surface(ui, |ui| {
                                                        ui.label(format!(
                                                            "{name} · {count} {}",
                                                            if *count == 1 {
                                                                "boost"
                                                            } else {
                                                                "boosts"
                                                            }
                                                        ));
                                                    });
                                                }
                                            }
                                        }
                                    }
                                    Page::Channels => {
                                        action_row(ui, |ui| {
                                            if primary_button(
                                                ui,
                                                access.allows(CHANNELS) && !busy,
                                                "Create channel",
                                            )
                                            .clicked()
                                            {
                                                panel.edit = Some(new_edit());
                                            }
                                        });
                                        show_editor(
                                            ui,
                                            &mut panel.edit,
                                            None,
                                            true,
                                            busy,
                                            &mut submit,
                                        );
                                        if let Some(channels) = &panel.channels {
                                            if channels.is_empty() {
                                                ui.label("No channels to show.");
                                            }
                                            for channel in channels {
                                                ui.push_id(&channel.id, |ui| {
                                                    let kind = match channel.kind {
                                                        0 => "Text channel",
                                                        2 => "Voice channel",
                                                        4 => "Category",
                                                        5 => "Announcement channel",
                                                        13 => "Stage channel",
                                                        15 => "Forum",
                                                        16 => "Media channel",
                                                        _ => "Channel",
                                                    };
                                                    if record_row(
                                                        ui,
                                                        channel.label(),
                                                        Some(kind),
                                                        "Rename",
                                                        access.allows(CHANNELS) && !busy,
                                                    ) {
                                                        panel.edit = Some(Edit {
                                                            id: Some(channel.id.clone()),
                                                            name: channel.label().to_owned(),
                                                            kind: channel.kind,
                                                        });
                                                    }
                                                    show_editor(
                                                        ui,
                                                        &mut panel.edit,
                                                        Some(&channel.id),
                                                        true,
                                                        busy,
                                                        &mut submit,
                                                    );
                                                });
                                            }
                                        } else if !busy && ui.button("Load channels").clicked() {
                                            load = Some((Page::Channels, None));
                                        }
                                    }
                                    Page::Roles => {
                                        action_row(ui, |ui| {
                                            if primary_button(
                                                ui,
                                                access.allows(ROLES) && !busy,
                                                "Create role",
                                            )
                                            .clicked()
                                            {
                                                panel.edit = Some(new_edit());
                                            }
                                        });
                                        show_editor(
                                            ui,
                                            &mut panel.edit,
                                            None,
                                            false,
                                            busy,
                                            &mut submit,
                                        );
                                        let mut roles: Vec<_> =
                                            access.server.roles.iter().collect();
                                        roles.sort_by_key(|role| {
                                            (std::cmp::Reverse(role.position), sf(&role.id))
                                        });
                                        for role in roles {
                                            ui.push_id(&role.id, |ui| {
                                                let detail = if role.managed {
                                                    Some("Managed role")
                                                } else if role.id == access.server.id {
                                                    Some("Default role")
                                                } else {
                                                    None
                                                };
                                                if record_row(
                                                    ui,
                                                    &role.name,
                                                    detail,
                                                    "Rename",
                                                    access.can_edit_role(role) && !busy,
                                                ) {
                                                    panel.edit = Some(Edit {
                                                        id: Some(role.id.clone()),
                                                        name: role.name.clone(),
                                                        kind: 0,
                                                    });
                                                }
                                                show_editor(
                                                    ui,
                                                    &mut panel.edit,
                                                    Some(&role.id),
                                                    false,
                                                    busy,
                                                    &mut submit,
                                                );
                                            });
                                        }
                                    }
                                    Page::Permissions => {
                                        submit = panel.permissions.show(
                                            ui,
                                            access,
                                            panel.channels.as_deref(),
                                            busy,
                                        );
                                        if panel.channels.is_none()
                                            && ui
                                                .add_enabled(!busy, Button::new("Load channels"))
                                                .clicked()
                                        {
                                            load = Some((Page::Channels, None));
                                        }
                                    }
                                    Page::Audit => {
                                        if let Some(rows) = &panel.audit {
                                            if rows.is_empty() {
                                                ui.label("No audit entries.");
                                            }
                                            for (title, detail) in rows {
                                                row_surface(ui, |ui| {
                                                    ui.label(RichText::new(title).strong());
                                                    ui.label(
                                                        RichText::new(detail)
                                                            .small()
                                                            .color(theme::p().muted),
                                                    );
                                                });
                                            }
                                            if let Some(before) = &panel.audit_before
                                                && ui
                                                    .add_enabled(
                                                        !busy,
                                                        Button::new("Load older entries"),
                                                    )
                                                    .clicked()
                                            {
                                                load = Some((Page::Audit, Some(before.clone())));
                                            }
                                        } else if ui
                                            .add_enabled(!busy, Button::new("Load audit log"))
                                            .clicked()
                                        {
                                            load = Some((Page::Audit, None));
                                        }
                                    }
                                    Page::Bans => {
                                        if let Some(bans) = &panel.bans {
                                            if bans.is_empty() {
                                                ui.label("No banned users.");
                                            }
                                            for ban in bans {
                                                ui.push_id(&ban.user.id, |ui| {
                                                    if record_row(
                                                        ui,
                                                        ban.user.display(),
                                                        ban.reason.as_deref(),
                                                        "Unban",
                                                        !busy,
                                                    ) {
                                                        unban = Some(Target::Banned {
                                                            id: ban.user.id.clone(),
                                                            name: ban.user.display().to_owned(),
                                                        });
                                                    }
                                                });
                                            }
                                            if let Some(after) = &panel.after
                                                && ui
                                                    .add_enabled(!busy, Button::new("Load more"))
                                                    .clicked()
                                            {
                                                load = Some((Page::Bans, Some(after.clone())));
                                            }
                                        } else if !busy && ui.button("Load bans").clicked() {
                                            load = Some((Page::Bans, None));
                                        }
                                    }
                                }
                            });
                    }
                }
                Some(Err(error)) => {
                    ui.label(RichText::new(error).color(theme::p().red));
                }
                None => {
                    ui.spinner();
                }
            }
            feedback(ui, &self.feedback, busy);
            ui.separator();
            action_row(ui, |ui| {
                close = ui.button("Done").clicked();
                refresh = ui.add_enabled(!busy, Button::new("Refresh")).clicked();
            });
        });
        if let Some((page, after)) = load {
            self.load_page(ctx, client, guild.clone(), page, after);
        }
        if let Some(action) = submit {
            self.submit(ctx, client, guild.clone(), action, String::new());
        }
        if let Some(target) = unban {
            self.confirm(ctx, client, guild.clone(), target);
        }
        if refresh {
            self.access.remove(&guild);
            self.feedback = None;
            if let Some(panel) = &mut self.panel {
                panel.overview = None;
                panel.permissions = crate::server_permissions::Editor::default();
                panel.audit = None;
                panel.audit_before = None;
                panel.branding = Branding::default();
                panel.boosters = None;
                panel.channels = None;
                panel.bans = None;
                panel.after = None;
            }
            self.ensure_access(ctx, client, &guild);
        }
        if close || response.should_close() {
            self.panel = None;
        }
    }

    fn show_confirmation(&mut self, ctx: &Context, client: &Client) {
        let Some(confirmation) = &mut self.confirmation else {
            return;
        };
        let guild = confirmation.guild.clone();
        let mut close = false;
        let mut action = None;
        let busy = self.job.is_some();
        let response = Modal::new(egui::Id::NULL.with("moderate_member")).show(ctx, |ui| {
            ui.set_width(405.0);
            let mut candidate = None;
            let mut confirm_label = "Confirm";
            match &confirmation.target {
                Target::Member { id, name, .. } => {
                    ui.heading(format!("Moderate {name}"));
                    match self.access.get(&guild) {
                        Some(Ok(access)) => {
                            ui.horizontal_wrapped(|ui| {
                                for option in [
                                    MemberAction::Timeout,
                                    MemberAction::RemoveTimeout,
                                    MemberAction::Kick,
                                    MemberAction::Ban,
                                ] {
                                    if access.allows(option.permission())
                                        && access.server.owner_id != *id
                                    {
                                        ui.selectable_value(
                                            &mut confirmation.selected,
                                            Some(option),
                                            option.label(),
                                        );
                                    }
                                }
                            });
                            if ![KICK, BAN, TIMEOUT]
                                .into_iter()
                                .any(|flag| access.allows(flag))
                            {
                                ui.label("You don’t have permission to moderate members here.");
                            }
                        }
                        Some(Err(error)) => {
                            ui.label(RichText::new(error).color(theme::p().red));
                        }
                        None => {
                            ui.spinner();
                        }
                    }
                    if let Some(selected) = confirmation.selected {
                        confirm_label = selected.label();
                        candidate = Some(match selected {
                            MemberAction::Kick => ServerAction::Kick { user: id.clone() },
                            MemberAction::Ban => {
                                egui::ComboBox::from_id_salt("ban_history")
                                    .selected_text(match confirmation.purge_days {
                                        1 => "Past day",
                                        7 => "Past week",
                                        _ => "Keep message history",
                                    })
                                    .show_ui(ui, |ui| {
                                        for (days, label) in [
                                            (0, "Keep message history"),
                                            (1, "Past day"),
                                            (7, "Past week"),
                                        ] {
                                            ui.selectable_value(
                                                &mut confirmation.purge_days,
                                                days,
                                                label,
                                            );
                                        }
                                    });
                                ServerAction::Ban {
                                    user: id.clone(),
                                    delete_seconds: confirmation.purge_days * 86_400,
                                }
                            }
                            MemberAction::Timeout => {
                                let durations = [
                                    (1, "1 minute"),
                                    (5, "5 minutes"),
                                    (10, "10 minutes"),
                                    (60, "1 hour"),
                                    (1440, "1 day"),
                                    (10080, "1 week"),
                                ];
                                let label = durations
                                    .iter()
                                    .find(|(minutes, _)| *minutes == confirmation.minutes)
                                    .map_or("10 minutes", |(_, label)| *label);
                                egui::ComboBox::from_id_salt("timeout_duration")
                                    .selected_text(label)
                                    .show_ui(ui, |ui| {
                                        for (minutes, label) in durations {
                                            ui.selectable_value(
                                                &mut confirmation.minutes,
                                                minutes,
                                                label,
                                            );
                                        }
                                    });
                                ServerAction::Timeout {
                                    user: id.clone(),
                                    minutes: Some(confirmation.minutes),
                                }
                            }
                            MemberAction::RemoveTimeout => ServerAction::Timeout {
                                user: id.clone(),
                                minutes: None,
                            },
                        });
                    }
                }
                Target::Message {
                    channel,
                    id,
                    author,
                    own,
                } => {
                    ui.heading("Delete message?");
                    ui.label(format!(
                        "This will delete the message from {author} for everyone."
                    ));
                    candidate = Some(ServerAction::DeleteMessage {
                        channel: channel.clone(),
                        message: id.clone(),
                        own: *own,
                    });
                    confirm_label = "Delete message";
                }
                Target::Banned { id, name } => {
                    ui.heading(format!("Unban {name}?"));
                    candidate = Some(ServerAction::Unban { user: id.clone() });
                    confirm_label = "Unban";
                }
            }
            if candidate.is_some()
                && !matches!(confirmation.target, Target::Message { own: true, .. })
            {
                ui.add(
                    egui::TextEdit::singleline(&mut confirmation.reason)
                        .hint_text("Audit log reason (optional)")
                        .char_limit(512)
                        .desired_width(f32::INFINITY),
                );
            }
            feedback(ui, &self.feedback, busy);
            ui.horizontal(|ui| {
                close = ui.button("Cancel").clicked();
                if ui
                    .add_enabled(
                        candidate.is_some() && !busy,
                        Button::new(RichText::new(confirm_label).color(theme::p().red)),
                    )
                    .clicked()
                {
                    action = candidate.map(|action| (action, confirmation.reason.clone()));
                }
            });
        });
        if close || response.should_close() {
            self.confirmation = None;
        }
        if let Some((action, reason)) = action {
            self.submit(ctx, client, guild, action, reason);
        }
    }
}

fn server_search(ui: &mut Ui, panel: &mut Panel, access: &ServerAccess) -> (bool, Option<Page>) {
    let response = ui.add(
        egui::TextEdit::singleline(&mut panel.query)
            .hint_text("Search server settings")
            .char_limit(80)
            .desired_width(f32::INFINITY),
    );
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
        response.request_focus();
    }
    if panel.query.trim().is_empty() {
        return (false, None);
    }
    let matches = [
        (Page::Overview, "Server name", "overview rename"),
        (Page::Overview, "Description", "overview about"),
        (Page::Overview, "Verification level", "overview security"),
        (Page::Branding, "Server icon", "branding logo"),
        (Page::Branding, "Server banner", "branding artwork"),
        (Page::Branding, "Invite background", "branding splash"),
        (Page::Branding, "Vanity link", "branding custom invite code"),
        (
            Page::Boosts,
            "Boost status",
            "level boosters header progress",
        ),
        (Page::Boosts, "Server tags", "boost perks powerups badge"),
        (
            Page::Boosts,
            "Enhanced role styles",
            "boost perks gradient colors",
        ),
        (Page::Channels, "Channels", "create rename categories voice"),
        (Page::Roles, "Roles", "create rename hierarchy"),
        (
            Page::Permissions,
            "Permissions",
            "role channel overrides access",
        ),
        (Page::Audit, "Audit Log", "history moderation activity"),
        (Page::Bans, "Bans", "unban moderation blocked"),
    ];
    let enter = (response.has_focus() || response.lost_focus())
        && ui.input(|input| input.key_pressed(egui::Key::Enter));
    let mut found = false;
    let mut selected = None;
    ScrollArea::vertical()
        .id_salt("server_settings_search")
        .max_height(320.0)
        .show(ui, |ui| {
            for (page, label, aliases) in matches {
                if (page == Page::Bans && !access.allows(BAN))
                    || (page == Page::Permissions && !access.allows(ROLES))
                    || (page == Page::Audit
                        && !access.allows(mimicord::server_admin::VIEW_AUDIT_LOG))
                    || !crate::settings::search_matches(&panel.query, &format!("{label} {aliases}"))
                {
                    continue;
                }
                let first = !found;
                found = true;
                if ui
                    .add_sized([ui.available_width(), 32.0], Button::new(label))
                    .clicked()
                    || (enter && first)
                {
                    selected = Some((page, label));
                }
            }
            if !found {
                ui.label("No matching server settings.");
            }
        });
    if ui.small_button("Clear search").clicked() {
        panel.query.clear();
        ui.ctx().request_repaint();
    }
    if let Some((page, label)) = selected {
        panel.query.clear();
        panel.page = page;
        panel.edit = None;
        if !matches!(
            page,
            Page::Channels | Page::Roles | Page::Permissions | Page::Audit | Page::Bans
        ) {
            crate::settings::jump_to_setting(ui, label);
        }
        ui.ctx().request_repaint();
    }
    (true, selected.map(|(page, _)| page))
}

fn overview_page(
    ui: &mut Ui,
    draft: &mut Option<Overview>,
    access: &ServerAccess,
    busy: bool,
) -> Option<ServerAction> {
    let draft = draft.get_or_insert_with(|| Overview {
        name: access.server.name.clone(),
        description: access.server.description.clone().unwrap_or_default(),
        verification: access.server.verification_level,
    });
    let can_edit = access.allows(GUILD);
    ui.add_enabled_ui(can_edit && !busy, |ui| {
        setting_row(
            ui,
            "Server name",
            "Appears in the server list and channel sidebar.",
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.name)
                        .char_limit(100)
                        .desired_width(f32::INFINITY),
                );
            },
        );
        setting_row(ui, "Description", "A short summary of the server.", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut draft.description)
                    .char_limit(120)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
        });
        setting_row(
            ui,
            "Verification level",
            "Requirements members must meet before they can participate.",
            |ui| {
                let levels = ["None", "Low", "Medium", "High", "Highest"];
                egui::ComboBox::from_id_salt("verification")
                    .width(ui.available_width().min(230.0))
                    .selected_text(
                        levels
                            .get(usize::from(draft.verification))
                            .copied()
                            .unwrap_or("Unknown"),
                    )
                    .show_ui(ui, |ui| {
                        for (index, label) in levels.into_iter().enumerate() {
                            ui.selectable_value(&mut draft.verification, index as u8, label);
                        }
                    });
            },
        );
    });
    if !can_edit {
        super::settings::hint(
            ui,
            "Manage Server permission is required to edit these settings.",
        );
    }
    let name = draft.name.trim();
    let description =
        (!draft.description.trim().is_empty()).then(|| draft.description.trim().to_owned());
    let changed = name != access.server.name
        || description != access.server.description
        || draft.verification != access.server.verification_level;
    action_row(ui, |ui| {
        primary_button(
            ui,
            can_edit && !busy && changed && name.chars().count() >= 2,
            "Save changes",
        )
        .clicked()
    })
    .inner
    .then(|| ServerAction::Overview {
        name: name.to_owned(),
        description,
        verification: draft.verification,
    })
}

fn record_row(ui: &mut Ui, name: &str, detail: Option<&str>, action: &str, enabled: bool) -> bool {
    let p = theme::p();
    let mut clicked = false;
    row_surface(ui, |ui| {
        ui.horizontal(|ui| {
            let action_width = 82.0;
            let label_width =
                (ui.available_width() - ui.spacing().item_spacing.x - action_width).max(1.0);
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, 32.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(label_width);
                    ui.add(
                        egui::Label::new(
                            RichText::new(name)
                                .family(theme::semibold())
                                .color(p.strong),
                        )
                        .truncate(),
                    );
                    if let Some(detail) = detail.filter(|detail| !detail.is_empty()) {
                        ui.add(
                            egui::Label::new(RichText::new(detail).small().color(p.muted))
                                .truncate(),
                        );
                    }
                },
            );
            clicked = ui
                .add_enabled(
                    enabled,
                    Button::new(action).min_size(egui::vec2(action_width, 32.0)),
                )
                .clicked();
        });
    });
    clicked
}

fn new_edit() -> Edit {
    Edit {
        id: None,
        name: String::new(),
        kind: 0,
    }
}

fn show_editor(
    ui: &mut Ui,
    edit: &mut Option<Edit>,
    id: Option<&str>,
    channel: bool,
    busy: bool,
    action: &mut Option<ServerAction>,
) {
    if edit.as_ref().is_some_and(|draft| draft.id.as_deref() == id)
        && editor(ui, edit, channel, busy, action)
    {
        *edit = None;
    }
}

fn editor(
    ui: &mut Ui,
    edit: &mut Option<Edit>,
    channel: bool,
    busy: bool,
    action: &mut Option<ServerAction>,
) -> bool {
    let Some(edit) = edit else { return false };
    let mut cancel = false;
    row_surface(ui, |ui| {
        let title = match (channel, edit.id.is_some()) {
            (true, true) => "Rename channel",
            (true, false) => "Create channel",
            (false, true) => "Rename role",
            (false, false) => "Create role",
        };
        ui.label(RichText::new(title).family(theme::semibold()));
        ui.add(
            egui::TextEdit::singleline(&mut edit.name)
                .hint_text(if channel { "Channel name" } else { "Role name" })
                .char_limit(100)
                .desired_width(f32::INFINITY),
        );
        if channel && edit.id.is_none() {
            ui.horizontal_wrapped(|ui| {
                for (kind, label) in [(0, "Text"), (2, "Voice"), (4, "Category")] {
                    choice(ui, &mut edit.kind, kind, label);
                }
            });
        }
        action_row(ui, |ui| {
            let name = edit.name.trim();
            let action_label = if edit.id.is_some() {
                "Save name"
            } else {
                "Create"
            };
            let apply = primary_button(ui, !busy && !name.is_empty(), action_label).clicked();
            cancel = ui.button("Cancel").clicked();
            if apply {
                let name = name.to_owned();
                *action = Some(match (channel, &edit.id) {
                    (true, Some(id)) => ServerAction::RenameChannel {
                        id: id.clone(),
                        name,
                    },
                    (true, None) => ServerAction::CreateChannel {
                        name,
                        kind: edit.kind,
                    },
                    (false, Some(id)) => ServerAction::RenameRole {
                        id: id.clone(),
                        name,
                    },
                    (false, None) => ServerAction::CreateRole { name },
                });
            }
        });
    });
    cancel
}

fn feedback(ui: &mut Ui, feedback: &Option<(bool, String)>, busy: bool) {
    if busy {
        ui.spinner();
    }
    if let Some((success, text)) = feedback {
        ui.label(RichText::new(text).color(if *success {
            theme::p().green
        } else {
            theme::p().red
        }));
    }
}
#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn server_action_bar_stays_one_row_high_above_the_list() {
        let context = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(680.0, 680.0),
            )),
            ..Default::default()
        };
        let mut frame = context.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(480.0)
                    .show(ui, |ui| {
                        let top = ui.next_widget_position().y;
                        let right = ui.max_rect().right();
                        let button =
                            action_row(ui, |ui| primary_button(ui, true, "Create role")).inner;
                        let row_top = ui.next_widget_position().y;
                        record_row(ui, "Moderator", None, "Rename", true);
                        assert!((button.rect.right() - right).abs() < 2.0);
                        assert!(button.rect.top() - top < 8.0);
                        assert!(row_top - button.rect.bottom() < 12.0);
                        assert!(ui.next_widget_position().y - top < 115.0);
                    });
            });
        });
        frame.textures_delta.clear();
    }

    #[test]
    fn settings_stack_on_narrow_windows_and_keep_controls_aligned_on_wide_windows() {
        for width in [300.0, 680.0] {
            let context = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 440.0),
                )),
                ..Default::default()
            };
            let mut controls = Vec::new();
            let mut frame = context.run_ui(input, |ui| {
                controls.clear();
                egui::CentralPanel::default().show(ui, |ui| {
                    for (label, button) in [
                        ("Server name", "First control"),
                        ("Verification level", "Second control"),
                    ] {
                        setting_row(ui, label, "Description for this setting", |ui| {
                            controls.push(ui.button(button).rect);
                        });
                    }
                    record_row(
                        ui,
                        &"Long role name ".repeat(12),
                        Some("Managed role"),
                        "Rename",
                        false,
                    );
                    assert!(
                        ui.min_rect().right() <= width,
                        "settings must stay inside the window"
                    );
                });
            });
            frame.textures_delta.clear();
            assert_eq!(controls.len(), 2);
            assert!(controls[1].top() - controls[0].bottom() >= 12.0);
            assert!((controls[0].left() - controls[1].left()).abs() < 1.0);
            if width < 420.0 {
                assert!(controls[0].left() < 40.0);
            } else {
                assert!(controls[0].left() > 180.0);
            }
        }
    }
}
