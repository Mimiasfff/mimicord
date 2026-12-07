use crate::settings::{action_row, choice, primary_button, setting_row};
use eframe::egui::{self, Ui};
use mimicord::{
    model::Channel,
    server_admin::{CHANNEL_FLAGS, OverwriteBits, ROLE_FLAGS, ServerAccess, ServerAction},
};

#[derive(Default)]
pub struct Editor {
    channel_mode: bool,
    role: String,
    channel: String,
    state: Option<(OverwriteBits, OverwriteBits)>,
}

impl Editor {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        access: &ServerAccess,
        channels: Option<&[Channel]>,
        busy: bool,
    ) -> Option<ServerAction> {
        ui.horizontal_wrapped(|ui| {
            let previous = self.channel_mode;
            choice(ui, &mut self.channel_mode, false, "Role permissions");
            choice(ui, &mut self.channel_mode, true, "Channel overrides");
            if previous != self.channel_mode {
                self.state = None;
            }
        });
        let role = access.server.roles.iter().find(|role| role.id == self.role);
        let mut reset = false;
        egui::ComboBox::from_id_salt("permissions_role")
            .selected_text(role.map_or("Choose role", |role| role.name.as_str()))
            .show_ui(ui, |ui| {
                for role in access
                    .server
                    .roles
                    .iter()
                    .filter(|role| access.can_edit_permissions(role))
                {
                    if ui
                        .selectable_value(&mut self.role, role.id.clone(), &role.name)
                        .changed()
                    {
                        reset = true;
                    }
                }
            });
        if self.channel_mode {
            let Some(channels) = channels else {
                ui.label("Load channels to edit their overrides.");
                return None;
            };
            let previous = self.channel.clone();
            egui::ComboBox::from_id_salt("permissions_channel")
                .selected_text(
                    channels
                        .iter()
                        .find(|channel| channel.id == self.channel)
                        .map_or("Choose channel", Channel::label),
                )
                .show_ui(ui, |ui| {
                    for channel in channels {
                        ui.selectable_value(&mut self.channel, channel.id.clone(), channel.label());
                    }
                });
            reset |= previous != self.channel;
        }
        if reset {
            self.state = None;
        }
        let role = access
            .server
            .roles
            .iter()
            .find(|role| role.id == self.role && access.can_edit_permissions(role))?;
        let channel = if self.channel_mode {
            Some(
                channels?
                    .iter()
                    .find(|channel| channel.id == self.channel)?,
            )
        } else {
            None
        };
        let base = if let Some(channel) = channel {
            if !access.channel_allows(
                &channel.permission_overwrites,
                mimicord::server_admin::ROLES,
            ) {
                ui.label("Manage Permissions is required in this channel.");
                return None;
            }
            OverwriteBits::current(channel, &role.id)
        } else {
            OverwriteBits {
                allow: role.permissions.parse().ok()?,
                deny: 0,
            }
        };
        let (original, value) = self.state.get_or_insert((base, base));
        ui.add_enabled_ui(!busy, |ui| {
            for &(label, flag) in if self.channel_mode {
                CHANNEL_FLAGS
            } else {
                ROLE_FLAGS
            } {
                let permitted = access.allows(flag)
                    || channel.is_some_and(|channel| {
                        access.channel_allows(&channel.permission_overwrites, flag)
                    });
                let current = if value.allow & flag != 0 {
                    1
                } else if value.deny & flag != 0 {
                    -1
                } else {
                    0
                };
                let detail = if !permitted {
                    "Your role cannot change this permission."
                } else if self.channel_mode {
                    "Inherit the server role unless explicitly allowed or denied."
                } else {
                    "Applies to this role across the server."
                };
                setting_row(ui, label, detail, |ui| {
                    ui.add_enabled_ui(permitted, |ui| {
                        if self.channel_mode {
                            let mut choice_value = current;
                            ui.horizontal_wrapped(|ui| {
                                for (state, text) in [(0, "Inherit"), (1, "Allow"), (-1, "Deny")] {
                                    choice(ui, &mut choice_value, state, text);
                                }
                            });
                            value.allow &= !flag;
                            value.deny &= !flag;
                            if choice_value == 1 {
                                value.allow |= flag;
                            }
                            if choice_value == -1 {
                                value.deny |= flag;
                            }
                        } else {
                            let mut enabled = current == 1;
                            if ui.checkbox(&mut enabled, "Allowed").changed() {
                                if enabled {
                                    value.allow |= flag;
                                } else {
                                    value.allow &= !flag;
                                }
                            }
                        }
                    });
                });
            }
        });
        let mut saved = None;
        let mut discard = false;
        action_row(ui, |ui| {
            let changed = original != value;
            if primary_button(ui, changed && !busy, "Save permissions").clicked() {
                saved = Some(if let Some(channel) = channel {
                    ServerAction::ChannelOverride {
                        channel: channel.id.clone(),
                        role: role.id.clone(),
                        original: *original,
                        value: *value,
                    }
                } else {
                    ServerAction::RolePermissions {
                        id: role.id.clone(),
                        original: original.allow,
                        value: value.allow,
                    }
                });
            }
            discard = ui
                .add_enabled(changed && !busy, egui::Button::new("Discard"))
                .clicked();
        });
        if discard {
            self.state = None;
        }
        saved
    }
}
