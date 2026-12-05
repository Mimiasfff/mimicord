//! System tray icon. Closing the window hides it here and keeps the
//! connection alive; the tray menu (or a click) brings it back.

#[cfg(target_os = "linux")]
fn has_tray_host() -> bool {
    std::process::Command::new("gdbus")
        .args([
            "call", "--session", "--timeout", "2", "--dest", "org.freedesktop.DBus",
            "--object-path", "/org/freedesktop/DBus",
            "--method", "org.freedesktop.DBus.NameHasOwner", "org.kde.StatusNotifierWatcher",
        ])
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.starts_with(b"(true,"))
}

use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayMsg {
    Show,
    Quit,
}

pub struct Tray {
    // Kept alive so the icon stays in the tray.
    _icon: TrayIcon,
    show_id: String,
    quit_id: String,
}

impl Tray {
    /// Builds the tray icon from the 256px RGBA app icon. Must run on the
    /// main thread (where the event loop lives).
    pub fn new(rgba: &[u8], width: u32, height: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !has_tray_host() || gtk::init().is_err() {
            return None;
        }
        let icon = Icon::from_rgba(rgba.to_vec(), width, height).ok()?;
        let menu = Menu::new();
        let open = MenuItem::new("Open Mimicord", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let (show_id, quit_id) = (open.id().0.clone(), quit.id().0.clone());
        menu.append_items(&[&open, &quit]).ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Mimicord")
            .with_icon(icon)
            .build()
            .ok()?;
        Some(Self { _icon: tray, show_id, quit_id })
    }

    /// Returns a pending tray action, if any. Call once per frame.
    pub fn poll(&self) -> Option<TrayMsg> {
        #[cfg(target_os = "linux")]
        for _ in 0..12 {
            if !gtk::events_pending() {
                break;
            }
            gtk::main_iteration_do(false);
        }
        // A left click on the tray icon reopens the window.
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::DoubleClick { .. } = ev {
                return Some(TrayMsg::Show);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id.0 == self.show_id {
                return Some(TrayMsg::Show);
            }
            if ev.id.0 == self.quit_id {
                return Some(TrayMsg::Quit);
            }
        }
        None
    }
}
