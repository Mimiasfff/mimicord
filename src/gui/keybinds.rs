use eframe::egui::{self, Event, Key, Modifiers, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    EditLast,
    Switcher,
    Settings,
    FocusComposer,
    Newest,
    Older,
    PreviousChannel,
    NextChannel,
    PreviousServer,
    NextServer,
    Members,
    Gif,
    Upload,
    ReadAll,
    Bold,
    Italic,
    Underline,
    InlineCode,
    Emoji,
    PageUp,
    PageDown,
}

impl Action {
    const ALL: [Self; 21] = [
        Self::EditLast,
        Self::Switcher,
        Self::Settings,
        Self::FocusComposer,
        Self::Newest,
        Self::Older,
        Self::PreviousChannel,
        Self::NextChannel,
        Self::PreviousServer,
        Self::NextServer,
        Self::Members,
        Self::Gif,
        Self::Upload,
        Self::ReadAll,
        Self::Bold,
        Self::Italic,
        Self::Underline,
        Self::InlineCode,
        Self::Emoji,
        Self::PageUp,
        Self::PageDown,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::EditLast => "Edit last message",
            Self::Switcher => "Quick switcher",
            Self::Settings => "Open settings",
            Self::FocusComposer => "Focus message box",
            Self::Newest => "Jump to latest message",
            Self::Older => "Load older messages",
            Self::PreviousChannel => "Previous channel",
            Self::NextChannel => "Next channel",
            Self::PreviousServer => "Previous server",
            Self::NextServer => "Next server",
            Self::Members => "Show or hide members",
            Self::Gif => "Open GIF picker",
            Self::Upload => "Upload a file",
            Self::ReadAll => "Mark all servers and DMs as read",
            Self::Bold => "Bold text",
            Self::Italic => "Italic text",
            Self::Underline => "Underline text",
            Self::InlineCode => "Inline code",
            Self::Emoji => "Open emoji picker",
            Self::PageUp => "Scroll up in chat",
            Self::PageDown => "Scroll down in chat",
        }
    }

    pub fn delimiter(self) -> Option<&'static str> {
        match self {
            Self::Bold => Some("**"),
            Self::Italic => Some("*"),
            Self::Underline => Some("__"),
            Self::InlineCode => Some("`"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    action: Action,
    key: String,
    command: bool,
    alt: bool,
    shift: bool,
}

impl Binding {
    fn new(action: Action, key: Key, command: bool, alt: bool, shift: bool) -> Self {
        Self {
            action,
            key: key.name().to_owned(),
            command,
            alt,
            shift,
        }
    }

    fn same_key(&self, other: &Self) -> bool {
        self.key == other.key
            && self.command == other.command
            && self.alt == other.alt
            && self.shift == other.shift
    }

    fn chord(&self) -> String {
        format!(
            "{}{}{}{}",
            if self.command { "Ctrl+" } else { "" },
            if self.alt { "Alt+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            self.key
        )
    }
}

pub fn defaults() -> Vec<Binding> {
    use Action::*;
    [
        (EditLast, Key::ArrowUp, false, false, false),
        (EditLast, Key::ArrowUp, false, false, true),
        (Switcher, Key::K, true, false, false),
        (Settings, Key::Comma, true, false, false),
        (Settings, Key::Slash, true, false, false),
        (FocusComposer, Key::Escape, false, false, false),
        (Newest, Key::End, true, false, false),
        (Older, Key::Home, true, false, false),
        (PreviousChannel, Key::ArrowUp, false, true, false),
        (NextChannel, Key::ArrowDown, false, true, false),
        (PreviousServer, Key::ArrowLeft, true, true, false),
        (NextServer, Key::ArrowRight, true, true, false),
        (Members, Key::U, true, true, false),
        (Gif, Key::G, true, false, false),
        (Emoji, Key::E, true, false, false),
        (PageUp, Key::PageUp, false, false, false),
        (PageDown, Key::PageDown, false, false, false),
        (Upload, Key::U, true, false, true),
        (ReadAll, Key::Escape, false, false, true),
        (Bold, Key::B, true, false, false),
        (Italic, Key::I, true, false, false),
        (Underline, Key::U, true, false, false),
        (InlineCode, Key::M, true, false, true),
    ]
    .into_iter()
    .map(|(action, key, cmd, alt, shift)| Binding::new(action, key, cmd, alt, shift))
    .collect()
}

pub fn shortcut_label(bindings: &[Binding], action: Action) -> Option<String> {
    bindings.iter().find(|binding| binding.action == action).map(Binding::chord)
}

pub fn pressed(ui: &Ui, bindings: &[Binding], can_run: impl Fn(Action) -> bool) -> Option<Action> {
    ui.input_mut(|input| {
        for binding in bindings {
            if !can_run(binding.action) { continue; }
            let Some(key) = Key::from_name(&binding.key) else { continue };
            let found = input.events.iter().position(|event| matches!(event,
                Event::Key { key: pressed, pressed: true, repeat: false, modifiers: m, .. }
                if *pressed == key && m.command == binding.command && m.alt == binding.alt && m.shift == binding.shift));
            if let Some(index) = found {
                input.events.remove(index);
                return Some(binding.action);
            }
        }
        None
    })
}

pub fn settings(ui: &mut Ui, bindings: &mut Vec<Binding>) {
    let recording_id = ui.make_persistent_id("recording_shortcut");
    let warning_id = ui.make_persistent_id("shortcut_warning");
    let mut recording = ui.data(|data| data.get_temp::<usize>(recording_id));
    let mut warning = ui
        .data(|data| data.get_temp::<String>(warning_id))
        .unwrap_or_default();
    let mut remove = None;
    for (index, binding) in bindings.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("action")
                    .selected_text(binding.action.label())
                    .show_ui(ui, |ui| {
                        for action in Action::ALL {
                            ui.selectable_value(&mut binding.action, action, action.label());
                        }
                    });
                let label = if recording == Some(index) {
                    "Press a shortcut…".into()
                } else if binding.key.is_empty() {
                    "Record shortcut".into()
                } else {
                    binding.chord()
                };
                if ui.button(label).clicked() {
                    recording = Some(index);
                    warning.clear();
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        bindings.remove(index);
        recording = None;
    }
    ui.horizontal(|ui| {
        if ui.button("Add shortcut").clicked() {
            bindings.push(Binding {
                action: Action::FocusComposer,
                key: String::new(),
                command: false,
                alt: false,
                shift: false,
            });
            recording = Some(bindings.len() - 1);
        }
        if ui.button("Restore default shortcuts").clicked() {
            *bindings = defaults();
            recording = None;
            warning.clear();
        }
    });
    if let Some(index) = recording
        && let Some((
            key,
            Modifiers {
                command,
                alt,
                shift,
                ..
            },
        )) = ui.input_mut(|input| {
            let (index, key, modifiers) =
                input
                    .events
                    .iter()
                    .enumerate()
                    .find_map(|(index, event)| match event {
                        Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } => Some((index, *key, *modifiers)),
                        _ => None,
                    })?;
            input.events.remove(index);
            Some((key, modifiers))
        })
        && let Some(target) = bindings.get(index)
    {
        let binding = Binding::new(target.action, key, command, alt, shift);
        if !command
            && !alt
            && !matches!(
                key,
                Key::Escape
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown
                    | Key::F1
                    | Key::F2
                    | Key::F3
                    | Key::F4
                    | Key::F5
                    | Key::F6
                    | Key::F7
                    | Key::F8
                    | Key::F9
                    | Key::F10
                    | Key::F11
                    | Key::F12
            )
        {
            warning = "Use Ctrl or Alt with a printable key.".into();
        } else if bindings
            .iter()
            .enumerate()
            .any(|(i, other)| index != i && binding.same_key(other))
        {
            warning = "That shortcut is already assigned.".into();
        } else {
            bindings[index] = binding;
            recording = None;
            warning.clear();
        }
    }
    if !warning.is_empty() {
        ui.label(warning.as_str());
    }
    if recording.is_some() && ui.small_button("Cancel recording").clicked() {
        recording = None;
        warning.clear();
    }
    ui.data_mut(|data| {
        if let Some(index) = recording {
            data.insert_temp(recording_id, index);
        } else {
            data.remove::<usize>(recording_id);
        }
        data.insert_temp(warning_id, warning);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_unique_chords_and_allow_aliases_for_an_action() {
        let bindings = defaults();
        for (index, binding) in bindings.iter().enumerate() {
            assert!(Key::from_name(&binding.key).is_some());
            assert!(
                !bindings[..index]
                    .iter()
                    .any(|other| binding.same_key(other))
            );
        }
        assert_eq!(
            bindings
                .iter()
                .filter(|binding| binding.action == Action::EditLast)
                .count(),
            2
        );
        let restored: Vec<Binding> =
            serde_json::from_str(&serde_json::to_string(&bindings).unwrap()).unwrap();
        assert_eq!(bindings, restored);
    }
}
