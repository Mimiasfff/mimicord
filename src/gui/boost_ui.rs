use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Button, RichText, Ui};
use mimicord::boosts::{BoostSlot, BoostStatus};
use mimicord::client::Client;
use mimicord::server_admin::{GUILD, ServerAccess, ServerAction};
use mimicord::store::DM_ID;

use crate::{
    settings::{hint, primary_button, setting_row},
    theme,
};

const HELP: &str = "https://support.discord.com/hc/en-us/articles/360028038352-Server-Boosting-FAQ";

#[derive(Default)]
pub struct MyBoosts {
    slots: Option<Result<Vec<BoostSlot>, String>>,
    job: Option<Receiver<Reply>>,
    selected: Option<(String, String)>,
    feedback: Option<(bool, String)>,
}

enum Reply {
    Slots(Result<Vec<BoostSlot>, String>),
    Applied(Result<(), String>),
}

impl MyBoosts {
    pub fn show(&mut self, ui: &mut Ui, client: &Client) {
        if client.bot {
            ui.label("Server boosts are available to Discord user accounts.");
            return;
        }
        if let Some(reply) = self.job.as_ref().and_then(|job| job.try_recv().ok()) {
            self.job = None;
            match reply {
                Reply::Slots(result) => self.slots = Some(result),
                Reply::Applied(result) => match result {
                    Ok(()) => {
                        self.selected = None;
                        self.feedback = Some((true, "Boost applied.".into()));
                        self.request(ui, client, None);
                    }
                    Err(error) => {
                        self.feedback = Some((false, error));
                        self.selected = None;
                        self.request(ui, client, None);
                    }
                },
            }
        }
        if self.slots.is_none() && self.job.is_none() {
            self.request(ui, client, None);
        }
        let busy = self.job.is_some();
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            refresh = ui.add_enabled(!busy, Button::new("Refresh")).clicked();
            ui.hyperlink_to("Manage on Discord", "https://discord.com/channels/@me");
            ui.hyperlink_to("Boost help", HELP);
        });
        hint(
            ui,
            "In Discord, open User Settings → Server Boost to transfer boosts or manage subscriptions.",
        );
        if busy {
            ui.spinner();
        }
        if let Some((success, message)) = &self.feedback {
            ui.label(RichText::new(message).color(if *success {
                theme::p().green
            } else {
                theme::p().red
            }));
        }

        let mut apply = None;
        let mut clear = false;
        let now = chrono::Utc::now();
        match &self.slots {
            Some(Ok(slots)) if slots.is_empty() => {
                ui.label("Discord returned no boosts for this account.");
            }
            Some(Ok(slots)) => {
                let available = slots.iter().filter(|slot| slot.available(now)).count();
                ui.label(
                    RichText::new(format!("{available} available · {} total", slots.len()))
                        .strong(),
                );
                for (index, slot) in slots.iter().enumerate() {
                    ui.push_id(&slot.id, |ui| {
                        let guild = slot
                            .premium_guild_subscription
                            .as_ref()
                            .map(|boost| boost.guild_id.as_str());
                        let assigned = guild
                            .and_then(|id| client.store.guilds.iter().find(|guild| guild.id == id));
                        let absent = if guild.is_some() {
                            "Server unavailable"
                        } else {
                            "Unassigned"
                        };
                        let detail = format!(
                            "Boost {} · {}",
                            index + 1,
                            assigned.map_or(absent, |guild| guild.name.as_str())
                        );
                        let status = slot_status(slot, now);
                        setting_row(ui, &detail, &status, |ui| {
                            if slot.available(now) {
                                if ui
                                    .add_enabled(!busy, Button::new("Choose server"))
                                    .clicked()
                                {
                                    self.selected = Some((slot.id.clone(), String::new()));
                                }
                            } else if let Some(guild) = assigned {
                                ui.hyperlink_to("View server in Discord", server_url(guild));
                            }
                        });
                    });
                }
                if let Some((slot, destination)) = &mut self.selected
                    && slots
                        .iter()
                        .any(|entry| entry.id == *slot && entry.available(now))
                {
                    setting_row(
                        ui,
                        "Apply an available boost",
                        "Uses one boost you already have.",
                        |ui| {
                            let servers: Vec<_> = client
                                .store
                                .guilds
                                .iter()
                                .filter(|guild| guild.id != DM_ID)
                                .collect();
                            if servers.is_empty() {
                                ui.label("Join a server before applying a boost.");
                                return;
                            }
                            let label = servers
                                .iter()
                                .find(|guild| guild.id == *destination)
                                .map_or("Select server", |guild| guild.name.as_str());
                            egui::ComboBox::from_id_salt("boost_destination")
                                .selected_text(label)
                                .width(ui.available_width().min(240.0))
                                .show_ui(ui, |ui| {
                                    for guild in &servers {
                                        ui.selectable_value(
                                            destination,
                                            guild.id.clone(),
                                            &guild.name,
                                        );
                                    }
                                });
                            ui.horizontal_wrapped(|ui| {
                                if primary_button(
                                    ui,
                                    !busy && servers.iter().any(|guild| guild.id == *destination),
                                    "Confirm boost",
                                )
                                .clicked()
                                {
                                    apply = Some((destination.clone(), slot.clone()));
                                }
                                clear = ui.add_enabled(!busy, Button::new("Cancel")).clicked();
                            });
                        },
                    );
                }
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(theme::p().red));
            }
            None => {}
        }
        if clear {
            self.selected = None;
        }
        if refresh {
            self.feedback = None;
            self.request(ui, client, None);
        }
        if let Some(apply) = apply {
            self.feedback = None;
            self.request(ui, client, Some(apply));
        }
    }

    fn request(&mut self, ui: &Ui, client: &Client, apply: Option<(String, String)>) {
        let ctx = ui.ctx().clone();
        let (http, rt) = client.server_transport();
        let (send, receive) = mpsc::channel();
        self.job = Some(receive);
        rt.spawn(async move {
            let reply = match apply {
                Some((guild, slot)) => Reply::Applied(
                    http.apply_existing_boost(&guild, &slot)
                        .await
                        .map_err(|error| error.to_string()),
                ),
                None => Reply::Slots(http.boost_slots().await.map_err(|error| error.to_string())),
            };
            let _ = send.send(reply);
            ctx.request_repaint();
        });
    }
}

fn slot_status(slot: &BoostSlot, now: chrono::DateTime<chrono::Utc>) -> String {
    let date = |raw: &str| {
        chrono::DateTime::parse_from_rfc3339(raw).ok().map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%d %b %Y, %H:%M")
                .to_string()
        })
    };
    if let Some(ends) = slot
        .premium_guild_subscription
        .as_ref()
        .and_then(|boost| boost.ends_at.as_deref())
        .and_then(date)
    {
        return format!("Expires {ends}");
    }
    if slot.canceled {
        return "Cancelled".into();
    }
    if let Some(boost) = &slot.premium_guild_subscription {
        if boost.ended {
            return "Ended".into();
        }
        if let Some(until) = boost.pause_ends_at.as_deref().and_then(date) {
            return format!("Paused until {until}");
        }
    }
    if let Some(until) = slot
        .cooldown_ends_at
        .as_deref()
        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .filter(|until| *until > now)
    {
        return format!(
            "Cooldown until {}",
            until
                .with_timezone(&chrono::Local)
                .format("%d %b %Y, %H:%M")
        );
    }
    if slot.available(now) {
        "Available".into()
    } else if slot.premium_guild_subscription.is_some() {
        "Applied".into()
    } else {
        "Unavailable".into()
    }
}

pub fn server_url(guild: &mimicord::store::Guild) -> String {
    if let Some(channel) = guild.channels.first() {
        format!("https://discord.com/channels/{}/{}", guild.id, channel.id)
    } else {
        format!("https://discord.com/channels/{}", guild.id)
    }
}

pub fn server_page(
    ui: &mut Ui,
    access: &ServerAccess,
    status: &BoostStatus,
    guild_url: &str,
    busy: bool,
) -> (Option<ServerAction>, bool) {
    let summary = status.summary();
    let mut action = None;
    setting_row(ui, "Boost status", &summary, |ui| {
        let visible = status.show_in_header.unwrap_or(false);
        let mut value = visible;
        let response = ui.add_enabled(
            access.allows(GUILD) && !busy,
            egui::Checkbox::new(&mut value, "Show in the server header"),
        );
        if response.changed() {
            action = Some(ServerAction::BoostHeader { show: value });
        }
    });

    let mut branding = false;
    for (name, detail, flags) in [
        (
            "Server banner",
            "Customize the artwork above the channel list.",
            &["BANNER", "ANIMATED_BANNER"][..],
        ),
        (
            "Invite background",
            "Add artwork to the invite screen.",
            &["INVITE_SPLASH"][..],
        ),
        (
            "Vanity link",
            "Use a custom invite address.",
            &["VANITY_URL"][..],
        ),
        (
            "Server tags",
            "Let members display your server tag on their profiles.",
            &["GUILD_TAGS", "CLAN"][..],
        ),
        (
            "Enhanced role styles",
            "Use gradient and holographic role colors.",
            &["ENHANCED_ROLE_COLORS"][..],
        ),
    ] {
        let active = flags.iter().any(|flag| access.server.has_feature(flag));
        setting_row(ui, name, detail, |ui| {
            ui.label(
                RichText::new(if active {
                    "Enabled on this server"
                } else {
                    "Not enabled"
                })
                .small()
                .color(theme::p().muted),
            );
            if active
                && access.allows(GUILD)
                && matches!(name, "Server banner" | "Invite background" | "Vanity link")
                && ui.button("Edit branding").clicked()
            {
                branding = true;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.hyperlink_to("Open server in Discord", guild_url);
        ui.hyperlink_to("Boost perks", HELP);
    });
    hint(
        ui,
        "Open the server’s Boosts tab in Discord to allocate boosts between levels and additional perks.",
    );
    (action, branding)
}
