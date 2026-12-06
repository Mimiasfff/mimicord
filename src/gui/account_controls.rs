use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Button, Modal, RichText, ScrollArea, TextEdit, Ui};
use mimicord::{client::Client, group_dm::GroupAction, model::Channel};

use crate::theme;

#[derive(Default)]
pub struct AccountControls {
    tags_open: bool,
    group: Option<GroupPanel>,
    icon_picker: Option<(String, Receiver<Option<PathBuf>>)>,
}

enum GroupPanel {
    New { filter: String, people: HashSet<String> },
    Existing {
        id: String,
        name: String,
        filter: String,
        removal: Option<(String, String)>,
        leaving: bool,
    },
}

impl AccountControls {
    pub fn is_open(&self) -> bool {
        self.tags_open || self.group.is_some()
    }

    pub fn open_tags(&mut self, client: &mut Client) {
        self.tags_open = true;
        self.group = None;
        client.server_tag_feedback = None;
        client.fetch_server_tag_choices();
    }

    pub fn new_group(&mut self, client: &mut Client) {
        self.tags_open = false;
        self.group = Some(GroupPanel::New { filter: String::new(), people: HashSet::new() });
        client.group_feedback = None;
    }

    pub fn open_group(&mut self, client: &mut Client, id: &str) {
        let Some(group) = client.store.group_dm(id) else { return };
        self.tags_open = false;
        self.group = Some(GroupPanel::Existing {
            id: id.to_owned(),
            name: if group.generated_name { String::new() } else { group.label().to_owned() },
            filter: String::new(),
            removal: None,
            leaving: false,
        });
        client.group_feedback = None;
    }

    pub fn close_group(&mut self) {
        self.group = None;
    }

    pub fn show(&mut self, ctx: &egui::Context, client: &mut Client) {
        if let Some((channel, picker)) = &self.icon_picker
            && let Ok(file) = picker.try_recv()
        {
            if let Some(file) = file
                && matches!(&self.group, Some(GroupPanel::Existing { id, .. }) if id == channel)
            {
                client.change_group(GroupAction::Icon { channel: channel.clone(), file: Some(file) });
            }
            self.icon_picker = None;
        }
        if self.tags_open {
            self.show_tags(ctx, client);
        }
        if self.group.is_some() {
            self.show_group(ctx, client);
        }
    }

    fn show_tags(&mut self, ctx: &egui::Context, client: &mut Client) {
        let mut selected = None;
        let mut refresh = false;
        let mut done = false;
        let response = Modal::new(egui::Id::unique("server_tag_settings")).show(ctx, |ui| {
            ui.set_width(384.0);
            ui.heading("Server tag");
            let current = client.store.my_id().and_then(|id| client.store.server_identity(id));
            if let Some(tag) = current.and_then(|identity| identity.active_tag()) {
                ui.label(format!("Current tag  [{tag}]"));
                if ui.add_enabled(!client.server_tag_saving, Button::new("Hide tag")).clicked() {
                    selected = Some(None);
                }
            } else {
                ui.label("Your tag is hidden.");
            }
            ui.separator();
            if client.server_tags_loading {
                ui.horizontal(|ui| { ui.spinner(); ui.label("Finding your eligible servers…"); });
            } else if let Some(choices) = &client.server_tag_choices {
                match choices {
                    Ok(choices) if choices.is_empty() => { ui.label("Discord returned no servers with an available tag."); }
                    Ok(choices) => {
                        ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                            for choice in choices {
                                let label = choice.tag.as_ref().map_or_else(|| choice.name.clone(), |tag| {
                                    format!("[{tag}]  {}", choice.name)
                                });
                                let active = current.is_some_and(|identity| {
                                    identity.active_tag().is_some() && identity.identity_guild_id.as_deref() == Some(&choice.id)
                                });
                                if ui.add_enabled(!client.server_tag_saving && !active, Button::new(label)).clicked() {
                                    selected = Some(Some(choice.id.clone()));
                                }
                            }
                        });
                    }
                    Err(error) => { ui.label(RichText::new(error).color(theme::p().red)); }
                }
            }
            if client.server_tag_saving {
                ui.spinner();
            }
            if let Some(feedback) = &client.server_tag_feedback {
                ui.label(feedback);
            }
            ui.horizontal(|ui| {
                refresh = ui.add_enabled(!client.server_tag_saving && !client.server_tags_loading, Button::new("Refresh")).clicked();
                done = ui.button("Done").clicked();
            });
        });
        if let Some(selection) = selected { client.change_server_tag(selection); }
        if refresh { client.fetch_server_tag_choices(); }
        if done || response.should_close() { self.tags_open = false; }
    }

    fn show_group(&mut self, ctx: &egui::Context, client: &mut Client) {
        let Some(panel) = self.group.as_mut() else { return };
        let mut action = None;
        let mut choose_icon = None;
        let mut done = false;
        let response = Modal::new(egui::Id::unique("group_settings")).show(ctx, |ui| {
            ui.set_width(424.0);
            match panel {
                GroupPanel::New { filter, people } => {
                    ui.heading("New group DM");
                    ui.label(format!("{} selected · choose 2–9 friends", people.len()));
                    ui.add(TextEdit::singleline(filter).hint_text("Find friends").desired_width(f32::INFINITY));
                    ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for (id, name) in friends(client, filter) {
                            let selected = people.contains(&id);
                            if ui.add_enabled(!client.group_busy, egui::Button::selectable(selected, name)).clicked()
                            {
                                if selected { people.remove(&id); }
                                else if people.len() < 9 { people.insert(id); }
                            }
                        }
                    });
                    if ui.add_enabled(!client.group_busy && (2..=9).contains(&people.len()), Button::new("Create group")).clicked() {
                        let mut ids: Vec<_> = people.iter().cloned().collect();
                        ids.sort_unstable();
                        action = Some(GroupAction::Create(ids));
                    }
                }
                GroupPanel::Existing { id, name, filter, removal, leaving } => {
                    ui.heading("Group settings");
                    if let Some(group) = client.store.group_dm(id) {
                        ScrollArea::vertical().max_height(470.0).show(ui, |ui| {
                            let managed = group.managed || group.application_id.is_some();
                            ui.add_enabled_ui(!client.group_busy && !managed, |ui| {
                                ui.add(TextEdit::singleline(name).char_limit(100).hint_text("Group name").desired_width(f32::INFINITY));
                                if ui.add_enabled(!name.trim().is_empty() && name.trim() != group.label(), Button::new("Save name")).clicked() {
                                    action = Some(GroupAction::Rename { channel: id.clone(), name: name.trim().to_owned() });
                                }
                                ui.horizontal(|ui| {
                                    if ui.add_enabled(self.icon_picker.is_none(), Button::new("Change icon")).clicked() {
                                        choose_icon = Some(id.clone());
                                    }
                                    if ui.add_enabled(group.icon.is_some(), Button::new("Remove icon")).clicked() {
                                        action = Some(GroupAction::Icon { channel: id.clone(), file: None });
                                    }
                                });
                            });

                            ui.separator();
                            ui.label(RichText::new("Participants").strong());
                            let me = client.store.my_id();
                            let owner = group.owner_id.as_deref();
                            let member_list = participants(client, group);
                            for (user, display) in &member_list {
                                ui.horizontal(|ui| {
                                    ui.label(if owner == Some(user) { format!("{display} · Owner") } else { display.clone() });
                                    if !managed && owner == me && owner.is_some() && me != Some(user)
                                        && ui.add_enabled(!client.group_busy, Button::new("Remove")).clicked()
                                    {
                                        *removal = Some((user.clone(), display.clone()));
                                    }
                                });
                            }
                            if let Some((member, display)) = removal.clone() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(format!("Remove {display} from this group?"));
                                    if ui.add_enabled(!client.group_busy, Button::new("Confirm removal")).clicked() {
                                        action = Some(GroupAction::Remove { channel: id.clone(), user: member });
                                        *removal = None;
                                    }
                                    if ui.button("Cancel").clicked() { *removal = None; }
                                });
                            }
                            if !managed && member_list.len() < 10 {
                                ui.separator();
                                ui.label(RichText::new("Add a friend").strong());
                                ui.add(TextEdit::singleline(filter).hint_text("Find friends").desired_width(f32::INFINITY));
                                let available = friends(client, filter).into_iter().filter(|(friend, _)| {
                                    !member_list.iter().any(|(member, _)| member == friend)
                                });
                                for (friend, display) in available {
                                    ui.horizontal(|ui| {
                                        ui.label(display);
                                        if ui.add_enabled(!client.group_busy, Button::new("Add to group")).clicked() {
                                            action = Some(GroupAction::Add { channel: id.clone(), user: friend });
                                        }
                                    });
                                }
                            }
                            if managed { ui.label("This group is managed by a Discord application."); }
                            ui.separator();
                            if *leaving {
                                ui.label("You’ll need a new invitation to rejoin this group.");
                                ui.horizontal(|ui| {
                                    if ui.add_enabled(!client.group_busy, Button::new("Confirm leave")).clicked() {
                                        action = Some(GroupAction::Leave(id.clone()));
                                        *leaving = false;
                                    }
                                    if ui.button("Stay").clicked() { *leaving = false; }
                                });
                            } else if ui.add_enabled(!client.group_busy, Button::new("Leave group")).clicked() {
                                *leaving = true;
                            }
                        });
                    } else {
                        ui.label("This conversation is no longer available.");
                    }
                }
            }
            if client.group_busy { ui.spinner(); }
            if let Some(feedback) = &client.group_feedback {
                ui.label(feedback);
            }
            done = ui.button("Done").clicked();
        });
        if let Some(action) = action { client.change_group(action); }
        if let Some(channel) = choose_icon { self.choose_icon(ctx, channel); }
        if done || response.should_close() { self.close_group(); }
    }

    fn choose_icon(&mut self, ctx: &egui::Context, channel: String) {
        let (send, receive) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let file = rfd::FileDialog::new().set_title("Choose a group icon")
                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]).pick_file();
            let _ = send.send(file);
            wake.request_repaint();
        });
        self.icon_picker = Some((channel, receive));
    }
}

fn friends(client: &Client, filter: &str) -> Vec<(String, String)> {
    let query = filter.trim().to_lowercase();
    let mut people: Vec<_> = client.store.friends.iter().filter_map(|id| {
        let user = client.store.profiles.get(id)?;
        let name = user.display();
        (name.to_lowercase().contains(&query) || user.username.to_lowercase().contains(&query))
            .then(|| (id.clone(), name.to_owned()))
    }).collect();
    people.sort_by_cached_key(|(_, name)| name.to_lowercase());
    people
}

fn participants(client: &Client, group: &Channel) -> Vec<(String, String)> {
    let mut unique = HashSet::new();
    let mut members: Vec<_> = group.recipients.iter().map(|user| (user.id.as_str(), user.display()))
        .chain(group.recipient_ids.iter().map(|id| {
            (id.as_str(), client.store.users.get(id).map_or("Unknown user", String::as_str))
        }))
        .chain(client.store.me.iter().map(|user| (user.id.as_str(), user.display())))
        .filter(|(id, _)| unique.insert(*id))
        .map(|(id, name)| (id.to_owned(), name.to_owned())).collect();
    members.sort_by_cached_key(|(_, name)| name.to_lowercase());
    members
}

/// The small "server tag" pill shown next to a name. Hovering it reveals which
/// server the tag is from (when you share that server).
pub fn server_tag(
    ui: &mut Ui,
    images: &mut crate::images::Images,
    store: &mimicord::store::Store,
    identity: &mimicord::model::ServerIdentity,
) {
    let Some(tag) = identity.active_tag() else { return };
    let p = theme::p();
    let server = identity
        .identity_guild_id
        .as_deref()
        .and_then(|gid| store.guilds.iter().find(|g| g.id == gid))
        .map(|g| g.name.as_str());

    let resp = egui::Frame::new()
        .fill(theme::mix(p.input, p.accent, 0.14))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if let (Some(guild), Some(badge)) = (identity.identity_guild_id.as_deref(), identity.badge.as_deref())
                    && mimicord::model::sf(guild) != 0
                    && badge.len() == 32
                    && badge.bytes().all(|c| c.is_ascii_hexdigit())
                    && let Some(uri) =
                        images.media(&format!("https://cdn.discordapp.com/clan-badges/{guild}/{badge}.png?size=32"), false)
                {
                    ui.add(egui::Image::from_uri(uri).fit_to_exact_size(egui::vec2(14.0, 14.0)).show_loading_spinner(false));
                }
                ui.label(RichText::new(tag).small().strong().color(p.strong));
            });
        })
        .response
        .interact(egui::Sense::hover())
        .on_hover_cursor(egui::CursorIcon::Help);

    // Say which server the tag is from (name only when you share that server).
    match &server {
        Some(name) => resp.on_hover_text(format!("Server Tag · {name}")),
        None => resp.on_hover_text("Server Tag"),
    };
}
