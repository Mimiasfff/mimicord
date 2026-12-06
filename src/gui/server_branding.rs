use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Button, RichText, Ui};
use mimicord::model::sf;
use mimicord::server_admin::{
    BrandImage, CREATE_INVITE, GUILD, ServerAccess, ServerAction, vanity_code,
};

use crate::images::Images;
use crate::settings::{primary_button, setting_row};
use crate::theme;

#[derive(Default)]
pub struct Branding {
    vanity: Option<String>,
    clear_vanity: bool,
    pending: Option<(BrandImage, Option<PathBuf>)>,
    picker: Option<(BrandImage, Receiver<Option<PathBuf>>)>,
}

impl Branding {
    pub fn saved(&mut self, action: &ServerAction) {
        match action {
            ServerAction::BrandImage { .. } => self.pending = None,
            ServerAction::Vanity { .. } => {
                self.vanity = None;
                self.clear_vanity = false;
            }
            _ => {}
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        access: &ServerAccess,
        images: &mut Images,
        busy: bool,
    ) -> Option<ServerAction> {
        if let Some((image, picker)) = &self.picker {
            match picker.try_recv() {
                Ok(file) => {
                    if let Some(file) = file {
                        self.pending = Some((*image, Some(file)));
                    }
                    self.picker = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.picker = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        let can_manage = access.allows(GUILD);
        let mut action = None;
        for image in BrandImage::ALL {
            ui.push_id(image.field(), |ui| {
                let detail = match image {
                    BrandImage::Icon => "Square image shown in the server list.",
                    BrandImage::Banner => "16:9 image shown above the channel list.",
                    BrandImage::InviteBackground => {
                        "1920 × 1080 PNG or JPEG shown behind the invite."
                    }
                };
                let current = image.hash(&access.server);
                let available = image.permitted(&access.server);
                setting_row(ui, image.label(), detail, |ui| {
                    if let Some(hash) = current {
                        preview(ui, access, image, hash, images);
                    } else {
                        ui.label(
                            RichText::new("No image set")
                                .small()
                                .color(theme::p().muted),
                        );
                    }

                    if !available {
                        let label = match image {
                            BrandImage::Banner => {
                                "Discord’s Server Banner perk is required for uploads."
                            }
                            BrandImage::InviteBackground => {
                                "Discord’s Invite Background perk is required for uploads."
                            }
                            BrandImage::Icon => "",
                        };
                        ui.label(RichText::new(label).small().color(theme::p().muted));
                    }

                    if let Some((_, file)) =
                        self.pending.as_ref().filter(|(kind, _)| *kind == image)
                    {
                        let label = if let Some(file) = file {
                            ui.add(
                                egui::Label::new(
                                    file.file_name().unwrap_or_default().to_string_lossy(),
                                )
                                .truncate(),
                            );
                            "Upload image"
                        } else {
                            ui.label("Remove the current image?");
                            "Remove image"
                        };
                        let enabled = can_manage && !busy && (file.is_none() || available);
                        let mut cancel = false;
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(ui, enabled, label).clicked() {
                                action = Some(ServerAction::BrandImage {
                                    image,
                                    file: file.clone(),
                                });
                            }
                            cancel = ui.add_enabled(!busy, Button::new("Cancel")).clicked();
                        });
                        if cancel {
                            self.pending = None;
                        }
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    can_manage && !busy && available && self.picker.is_none(),
                                    Button::new("Choose image"),
                                )
                                .clicked()
                            {
                                self.choose_image(ui, image, image.animated(&access.server));
                            }
                            if current.is_some()
                                && ui
                                    .add_enabled(
                                        can_manage && !busy && self.picker.is_none(),
                                        Button::new("Remove"),
                                    )
                                    .clicked()
                            {
                                self.pending = Some((image, None));
                            }
                        });
                    }
                });
            });
        }

        setting_row(
            ui,
            "Vanity link",
            "A custom invite address for this server.",
            |ui| {
                let can_edit = can_manage && access.allows(CREATE_INVITE);
                let current = access.server.vanity_url_code.as_deref();
                if can_manage && !access.allows(CREATE_INVITE) {
                    crate::settings::hint(
                        ui,
                        "Create Invite permission is required to change this link.",
                    );
                }
                let draft = self
                    .vanity
                    .get_or_insert_with(|| current.unwrap_or_default().to_owned());
                if !access.server.can_edit_vanity(false) {
                    ui.label(
                        RichText::new("Discord’s Custom Invite Link perk is required.")
                            .small()
                            .color(theme::p().muted),
                    );
                }
                ui.add_enabled(
                    can_edit && !busy && access.server.can_edit_vanity(false),
                    egui::TextEdit::singleline(draft)
                        .hint_text("discord.gg/your-code")
                        .char_limit(96)
                        .desired_width(f32::INFINITY),
                );
                let code = vanity_code(draft);
                if !draft.is_empty() && code.is_none() {
                    ui.label(
                        RichText::new("Use 2–25 letters, numbers, or dashes.")
                            .small()
                            .color(theme::p().red),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if primary_button(
                        ui,
                        can_edit
                            && !busy
                            && access.server.can_edit_vanity(false)
                            && code.is_some()
                            && code != current,
                        "Save link",
                    )
                    .clicked()
                    {
                        action = code.map(|code| ServerAction::Vanity {
                            code: Some(code.to_owned()),
                        });
                    }
                    if let Some(current) = current {
                        if ui.button("Copy link").clicked() {
                            ui.ctx().copy_text(format!("https://discord.gg/{current}"));
                        }
                        if ui
                            .add_enabled(
                                can_edit && !busy && access.server.can_edit_vanity(true),
                                Button::new("Clear link"),
                            )
                            .clicked()
                        {
                            self.clear_vanity = true;
                        }
                    }
                });
                if self.clear_vanity {
                    ui.label("Clear the current vanity link?");
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                can_edit && !busy && access.server.can_edit_vanity(true),
                                Button::new("Confirm clear"),
                            )
                            .clicked()
                        {
                            action = Some(ServerAction::Vanity { code: None });
                        }
                        if ui.add_enabled(!busy, Button::new("Keep link")).clicked() {
                            self.clear_vanity = false;
                        }
                    });
                }
            },
        );
        if !can_manage {
            crate::settings::hint(ui, "Manage Server permission is required to edit branding.");
        }
        action
    }

    fn choose_image(&mut self, ui: &Ui, image: BrandImage, animated: bool) {
        let context = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.picker = Some((image, receive));
        std::thread::spawn(move || {
            let mut extensions = vec!["png", "jpg", "jpeg"];
            if animated {
                extensions.push("gif");
            }
            let file = rfd::FileDialog::new()
                .set_title(format!("Choose {}", image.label().to_ascii_lowercase()))
                .add_filter("Images", &extensions)
                .pick_file();
            let _ = send.send(file);
            context.request_repaint();
        });
    }
}

fn preview(ui: &mut Ui, access: &ServerAccess, image: BrandImage, hash: &str, images: &mut Images) {
    let guild = &access.server.id;
    let raw_hash = hash.strip_prefix("a_").unwrap_or(hash);
    if sf(guild) == 0
        || raw_hash.len() != 32
        || !raw_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return;
    }
    let url = format!(
        "https://cdn.discordapp.com/{}/{guild}/{hash}.webp?size=256",
        image.path()
    );
    if let Some(uri) = images.media(&url, false) {
        let size = if image == BrandImage::Icon {
            egui::vec2(48.0, 48.0)
        } else {
            egui::vec2(128.0, 72.0)
        };
        ui.add(
            egui::Image::from_uri(uri)
                .fit_to_exact_size(size)
                .corner_radius(6),
        );
    } else {
        ui.label(RichText::new("Image set").small().color(theme::p().muted));
    }
}
