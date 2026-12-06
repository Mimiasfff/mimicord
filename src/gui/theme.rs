//! Color palettes, fonts and global style. The active palette can be
//! switched at runtime from the settings window.

#[cfg(windows)]
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, TextStyle, Theme,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    /// Window background behind the cards, and the server rail.
    pub rail: Color32,
    pub sidebar: Color32,
    pub bg: Color32,
    pub input: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub icon: Color32,
    pub user_bar: Color32,
    pub accent: Color32,
    /// Normal message text.
    pub text: Color32,
    /// Headings, names, selected items.
    pub strong: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub red: Color32,
    pub green: Color32,
    pub yellow: Color32,
    pub link: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const DARK: Palette = Palette {
    light: false,
    rail: rgb(16, 15, 21),
    sidebar: rgb(24, 23, 32),
    bg: rgb(30, 29, 39),
    input: rgb(38, 36, 49),
    hover: rgb(39, 37, 51),
    selected: rgb(53, 49, 69),
    icon: rgb(42, 39, 55),
    user_bar: rgb(20, 19, 27),
    accent: rgb(88, 101, 242),
    text: rgb(228, 225, 239),
    strong: rgb(249, 247, 255),
    muted: rgb(177, 171, 194),
    faint: rgb(155, 149, 174),
    red: rgb(242, 63, 67),
    green: rgb(35, 165, 90),
    yellow: rgb(240, 178, 50),
    link: rgb(124, 181, 255),
};

const MIDNIGHT: Palette = Palette {
    rail: rgb(0, 0, 0),
    sidebar: rgb(11, 11, 13),
    bg: rgb(16, 16, 19),
    input: rgb(28, 28, 33),
    hover: rgb(23, 23, 27),
    selected: rgb(36, 36, 43),
    icon: rgb(20, 20, 24),
    user_bar: rgb(6, 6, 8),
    ..DARK
};

const LIGHT: Palette = Palette {
    light: true,
    rail: rgb(225, 227, 232),
    sidebar: rgb(243, 244, 247),
    bg: rgb(255, 255, 255),
    input: rgb(236, 238, 242),
    hover: rgb(236, 238, 242),
    selected: rgb(222, 225, 231),
    icon: rgb(255, 255, 255),
    user_bar: rgb(232, 234, 239),
    text: rgb(46, 51, 56),
    strong: rgb(6, 6, 7),
    muted: rgb(92, 94, 102),
    faint: rgb(128, 132, 142),
    link: rgb(0, 103, 224),
    ..DARK
};

const OCEAN: Palette = Palette {
    rail: rgb(11, 17, 31),
    sidebar: rgb(18, 27, 47),
    bg: rgb(23, 34, 58),
    input: rgb(33, 47, 77),
    hover: rgb(29, 42, 69),
    selected: rgb(40, 56, 91),
    icon: rgb(23, 34, 58),
    user_bar: rgb(14, 22, 39),
    text: rgb(218, 227, 240),
    muted: rgb(140, 156, 182),
    faint: rgb(104, 120, 146),
    ..DARK
};

const FOREST: Palette = Palette {
    rail: rgb(15, 22, 17),
    sidebar: rgb(22, 32, 25),
    bg: rgb(28, 40, 32),
    input: rgb(39, 54, 43),
    hover: rgb(34, 48, 38),
    selected: rgb(47, 64, 51),
    icon: rgb(28, 40, 32),
    user_bar: rgb(18, 26, 20),
    text: rgb(222, 232, 222),
    muted: rgb(146, 164, 148),
    faint: rgb(110, 128, 112),
    ..DARK
};

pub const CAMPFIRE_ACCENT: [u8; 3] = [255, 184, 119];

const CAMPFIRE: Palette = Palette {
    light: false,
    rail: rgb(18, 31, 37),
    sidebar: rgb(27, 43, 49),
    bg: rgb(36, 54, 59),
    input: rgb(48, 67, 74),
    hover: rgb(44, 65, 72),
    selected: rgb(65, 63, 56),
    icon: rgb(41, 59, 64),
    user_bar: rgb(24, 39, 44),
    accent: rgb(CAMPFIRE_ACCENT[0], CAMPFIRE_ACCENT[1], CAMPFIRE_ACCENT[2]),
    text: rgb(240, 222, 197),
    strong: rgb(255, 241, 219),
    muted: rgb(201, 185, 157),
    faint: rgb(170, 178, 173),
    red: rgb(236, 138, 120),
    green: rgb(146, 186, 149),
    yellow: rgb(240, 197, 117),
    link: rgb(249, 197, 128),
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeName {
    #[default]
    Dark,
    Midnight,
    Light,
    Ocean,
    Forest,
    Campfire,
}

impl ThemeName {
    pub const ALL: [ThemeName; 6] = [
        Self::Dark, Self::Midnight, Self::Light, Self::Ocean, Self::Forest, Self::Campfire,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Midnight => "Midnight",
            Self::Light => "Light",
            Self::Ocean => "Ocean",
            Self::Forest => "Forest",
            Self::Campfire => "Campfire",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            Self::Dark => DARK,
            Self::Midnight => MIDNIGHT,
            Self::Light => LIGHT,
            Self::Ocean => OCEAN,
            Self::Forest => FOREST,
            Self::Campfire => CAMPFIRE,
        }
    }
}

impl Palette {
    pub fn border(self) -> Color32 {
        mix(self.bg, self.strong, 0.11)
    }

    pub fn glass_surface(self) -> Color32 {
        let color = mix(self.sidebar, self.accent, if self.light { 0.04 } else { 0.07 });
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), if self.light { 242 } else { 230 })
    }

    pub fn glass_border(self) -> Color32 {
        mix(self.border(), self.accent, if self.light { 0.12 } else { 0.22 })
    }

    pub fn accent_text(self) -> Color32 {
        mix(self.accent, self.strong, 0.35)
    }

    pub fn accent_ink(self) -> Color32 {
        let [r, g, b, _] = self.accent.to_array();
        let luminance = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
        if luminance >= 122 { rgb(18, 15, 24) } else { Color32::WHITE }
    }
}

static ACTIVE: RwLock<Palette> = RwLock::new(DARK);

/// The palette currently in use.
pub fn p() -> Palette {
    *ACTIVE.read().unwrap_or_else(|e| e.into_inner())
}

/// The app icon (made from assets/icon.jpg by build.rs), as an egui image URI.
pub const LOGO_URI: &str = "bytes://mimicord/logo.png";
const LOGO_PNG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_256.png"));
pub const ICON_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_256.rgba"));

pub fn install_logo(ctx: &egui::Context) {
    ctx.include_bytes(LOGO_URI, LOGO_PNG);
}

/// Blends two colors: `t = 0` gives `a`, `t = 1` gives `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()), ch(a.a(), b.a()))
}

/// Font family for names and headings (Segoe UI Semibold when available).
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Name colors for message authors, picked by user id.
const NAMES: [Color32; 8] = [
    rgb(241, 196, 15),
    rgb(46, 204, 113),
    rgb(52, 152, 219),
    rgb(155, 89, 182),
    rgb(230, 126, 34),
    rgb(26, 188, 156),
    rgb(233, 30, 99),
    rgb(149, 165, 166),
];

pub fn name_color(user_id: &str) -> Color32 {
    let c = NAMES[(mimicord::model::sf(user_id) % NAMES.len() as u64) as usize];
    if p().light { c.gamma_multiply(0.8) } else { c }
}

/// Uses Windows' own Segoe UI (crisp, modern) instead of egui's bundled
/// font, with Segoe UI Symbol as a fallback for icons and symbols. Falls
/// back to the bundled fonts if they aren't installed.
#[cfg(windows)]
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    let mut load = |key: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts.font_data.insert(key.to_string(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let has_regular = load("segoe", "segoeui.ttf");
    let has_semibold = load("segoe-semibold", "seguisb.ttf");
    let has_symbol = load("segoe-symbol", "seguisym.ttf");
    let has_emoji = load("segoe-emoji", "seguiemj.ttf");

    let mut regular = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut bold = regular.clone();
    if has_regular {
        regular.insert(0, "segoe".into());
    }
    if has_semibold {
        bold.insert(0, "segoe-semibold".into());
    } else if has_regular {
        bold.insert(0, "segoe".into());
    }
    if has_emoji {
        regular.push("segoe-emoji".into());
        bold.push("segoe-emoji".into());
    }
    if has_symbol {
        regular.push("segoe-symbol".into());
        bold.push("segoe-symbol".into());
    }
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(semibold(), bold);
    ctx.set_fonts(fonts);
}

#[cfg(target_os = "linux")]
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut regular = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut bold = regular.clone();
    for (key, path, family) in [
        ("linux-regular", "/usr/share/fonts/TTF/DejaVuSans.ttf", &mut regular),
        ("linux-bold", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", &mut bold),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
            family.insert(0, key.into());
        }
    }
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(semibold(), bold);
    ctx.set_fonts(fonts);
}

/// Activates a palette (with a custom accent) and sets egui's styles.
pub fn apply(ctx: &egui::Context, theme: ThemeName, accent: [u8; 3], font_size: f32) {
    let mut pal = theme.palette();
    pal.accent = rgb(accent[0], accent[1], accent[2]);
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = pal;

    let (egui_theme, mut v) = if pal.light {
        (Theme::Light, egui::Visuals::light())
    } else {
        (Theme::Dark, egui::Visuals::dark())
    };
    let round = CornerRadius::same(8);
    v.panel_fill = pal.bg;
    v.window_fill = pal.sidebar;
    v.window_corner_radius = CornerRadius::same(14);
    v.window_stroke = egui::Stroke::new(1.0, pal.border());
    v.window_shadow = Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(110) };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(80) };
    v.menu_corner_radius = round;
    v.extreme_bg_color = pal.input;
    v.faint_bg_color = pal.hover;
    v.override_text_color = Some(pal.text);
    v.hyperlink_color = pal.link;
    v.selection.bg_fill = pal.accent.gamma_multiply(0.55);
    v.selection.stroke = egui::Stroke::new(1.0, pal.accent);
    v.text_cursor.stroke = egui::Stroke::new(2.0, pal.accent);

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, pal.selected);
    w.noninteractive.corner_radius = round;
    for (state, fill) in [
        (&mut w.inactive, pal.input),
        (&mut w.hovered, pal.selected),
        (&mut w.active, pal.accent.gamma_multiply(0.85)),
        (&mut w.open, pal.selected),
    ] {
        state.corner_radius = round;
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = egui::Stroke::NONE;
        state.expansion = 0.0;
    }
    w.hovered.fg_stroke.color = pal.strong;
    ctx.set_theme(egui_theme);
    ctx.set_visuals_of(egui_theme, v);

    let f = font_size;
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::new(f * 0.8, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(f, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(f, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(f * 1.5, semibold())),
            (TextStyle::Monospace, FontId::new(f * 0.93, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 4.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 6.0;
        s.interaction.selectable_labels = true;
    });
}
