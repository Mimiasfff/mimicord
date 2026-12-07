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
    remove: Option<(String, String, String, String)>,
}

enum Reply {
    Slots(Result<Vec<BoostSlot>, String>),
    Saved(&'static str, Result<(), String>),
}

enum Change {
    Apply {
        guild: String,
        slot: String,
    },
    Remove {
        slot: String,
        guild: String,
        subscription: String,
    },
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
                Reply::Saved(message, result) => match result {
                    Ok(()) => {
                        self.selected = None;
                        self.feedback = Some((true, message.into()));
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
                                    self.remove = None;
                                    self.selected = Some((slot.id.clone(), String::new()));
                                }
                            } else if let Some(guild) = assigned {
                                ui.hyperlink_to("View server in Discord", server_url(guild));
                                if let Some(id) =
                                    slot.removable(now).and_then(|boost| boost.id.as_ref())
                                    && ui
                                        .add_enabled(!busy, Button::new("Remove boost…"))
                                        .clicked()
                                {
                                    self.selected = None;
                                    self.remove = Some((
                                        slot.id.clone(),
                                        guild.id.clone(),
                                        id.clone(),
                                        guild.name.clone(),
                                    ));
                                }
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
                                    apply = Some(Change::Apply {
                                        guild: destination.clone(),
                                        slot: slot.clone(),
                                    });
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
        if let Some((slot, guild, subscription, name)) = self.remove.clone() {
            setting_row(
                ui,
                &format!("Remove boost from {name}?"),
                "The server may lose perks. Discord controls when the boost can be applied again.",
                |ui| {
                    if ui
                        .add_enabled(!busy, Button::new("Confirm removal"))
                        .clicked()
                    {
                        apply = Some(Change::Remove {
                            slot,
                            guild,
                            subscription,
                        });
                        clear = true;
                    }
                    clear |= ui.add_enabled(!busy, Button::new("Cancel")).clicked();
                },
            );
        }
        if clear {
            self.selected = None;
            self.remove = None;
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

    fn request(&mut self, ui: &Ui, client: &Client, apply: Option<Change>) {
        let ctx = ui.ctx().clone();
        let (http, rt) = client.server_transport();
        let (send, receive) = mpsc::channel();
        self.job = Some(receive);
        rt.spawn(async move {
            let reply = match apply {
                Some(Change::Apply { guild, slot }) => Reply::Saved(
                    "Boost applied.",
                    http.apply_existing_boost(&guild, &slot)
                        .await
                        .map_err(|error| error.to_string()),
                ),
                Some(Change::Remove {
                    slot,
                    guild,
                    subscription,
                }) => Reply::Saved(
                    "Boost removed.",
                    http.remove_existing_boost(&slot, &guild, &subscription)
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
        "Use the server’s Boosts tab in Discord to manage boost levels.",
    );
    (action, branding)
}

#[derive(Default)]
pub struct Powerups {
    perks: Option<Vec<mimicord::boosts::Powerup>>,
    pending: Option<Receiver<PowerupReply>>,
    confirmation: Option<PowerupChange>,
    feedback: Option<(bool, String)>,
}

#[derive(Clone)]
struct PowerupChange {
    perk: mimicord::boosts::Powerup,
    remove: Option<String>,
}

enum PowerupReply {
    Catalog(Result<Vec<mimicord::boosts::Powerup>, String>),
    Saved(Result<(), String>),
}

impl Powerups {
    pub fn show(&mut self, ui: &mut Ui, client: &Client, access: &ServerAccess) {
        let guild = &access.server.id;
        if let Some(reply) = self
            .pending
            .as_ref()
            .and_then(|pending| pending.try_recv().ok())
        {
            self.pending = None;
            match reply {
                PowerupReply::Catalog(Ok(perks)) => self.perks = Some(perks),
                PowerupReply::Catalog(Err(error)) => {
                    self.perks = None;
                    self.feedback = Some((false, error));
                }
                PowerupReply::Saved(result) => {
                    self.feedback = Some(match result {
                        Ok(()) => (true, "Boost allocation updated.".into()),
                        Err(error) => (false, error),
                    });
                    self.request(ui, client, guild, &access.actor, None);
                }
            }
        }
        ui.separator();
        ui.heading("Boost allocation");
        let busy = self.pending.is_some();
        if ui
            .add_enabled(
                !busy,
                Button::new(if self.perks.is_some() {
                    "Refresh perks"
                } else {
                    "Load perks"
                }),
            )
            .clicked()
        {
            self.confirmation = None;
            self.feedback = None;
            self.request(ui, client, guild, &access.actor, None);
        }
        if busy {
            ui.spinner();
        }
        if let Some((success, message)) = &self.feedback {
            let color = if *success {
                theme::p().green
            } else {
                theme::p().red
            };
            ui.label(RichText::new(message).color(color));
        }
        let Some(perks) = &self.perks else {
            return;
        };
        if perks.is_empty() {
            ui.label("Discord returned no allocatable perks for this server.");
        }
        let editable = !busy && access.allows(GUILD);
        for perk in perks {
            let assigned = perk.entitlements.len();
            ui.push_id(&perk.sku, |ui| {
                let detail = format!("{} boosts per allocation · {assigned} active", perk.cost);
                setting_row(ui, &perk.name, &detail, |ui| {
                    if !access.allows(GUILD) {
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                editable && assigned < perk.limit,
                                Button::new("Allocate…"),
                            )
                            .clicked()
                        {
                            self.confirmation = Some(PowerupChange {
                                perk: perk.clone(),
                                remove: None,
                            });
                        }
                        if let Some(id) = perk.entitlements.last()
                            && ui
                                .add_enabled(editable, Button::new("Remove one…"))
                                .clicked()
                        {
                            self.confirmation = Some(PowerupChange {
                                perk: perk.clone(),
                                remove: Some(id.clone()),
                            });
                        }
                    });
                });
            });
        }
        if let Some(change) = self.confirmation.clone() {
            let (label, detail) = if change.remove.is_some() {
                (
                    "Remove allocation",
                    format!(
                        "Remove one {} allocation from this server?",
                        change.perk.name
                    ),
                )
            } else {
                (
                    "Confirm allocation",
                    format!(
                        "Allocate {} boosts to {}?",
                        change.perk.cost, change.perk.name
                    ),
                )
            };
            setting_row(ui, label, &detail, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, editable, "Confirm").clicked() {
                        self.confirmation = None;
                        self.feedback = None;
                        self.request(ui, client, guild, &access.actor, Some(change));
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirmation = None;
                    }
                });
            });
        }
    }

    fn request(
        &mut self,
        ui: &Ui,
        client: &Client,
        guild: &str,
        actor: &str,
        change: Option<PowerupChange>,
    ) {
        let (http, rt) = client.server_transport();
        let (send, receive) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let (guild, actor) = (guild.to_owned(), actor.to_owned());
        self.pending = Some(receive);
        rt.spawn(async move {
            let reply = match change {
                Some(change) => PowerupReply::Saved(
                    http.change_guild_powerup(
                        &guild,
                        &actor,
                        &change.perk.sku,
                        change.perk.cost,
                        change.remove.as_deref(),
                    )
                    .await
                    .map_err(|error| error.to_string()),
                ),
                None => PowerupReply::Catalog(
                    http.guild_powerups(&guild)
                        .await
                        .map_err(|error| error.to_string()),
                ),
            };
            let _ = send.send(reply);
            ctx.request_repaint();
        });
    }
}
