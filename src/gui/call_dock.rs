//! Keeps one Windows call view attached to the main viewport.

use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align, Frame, Layout, Margin, Rect, RichText, Sense, Stroke};
use wry::dpi::{PhysicalPosition, PhysicalSize};

use crate::{theme, web_window};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Ready,
    Connecting,
    Connected,
    Reconnecting,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Connecting => "Connecting",
            Self::Connected => "Connected",
            Self::Reconnecting => "Reconnecting",
        }
    }

    fn from_message(body: &str) -> Option<Self> {
        match body {
            "call-ready" => Some(Self::Ready),
            "call-connecting" => Some(Self::Connecting),
            "call-connected" => Some(Self::Connected),
            "call-reconnecting" => Some(Self::Reconnecting),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Bounds {
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
}

impl Bounds {
    fn from_rect(rect: Rect, pixels_per_point: f32) -> Self {
        let left = (rect.left() * pixels_per_point).round() as i32;
        let top = (rect.top() * pixels_per_point).round() as i32;
        let right = (rect.right() * pixels_per_point).round() as i32;
        let bottom = (rect.bottom() * pixels_per_point).round() as i32;
        Self {
            position: PhysicalPosition::new(left, top),
            size: PhysicalSize::new((right - left).max(1) as u32, (bottom - top).max(1) as u32),
        }
    }

    fn native(self) -> wry::Rect {
        wry::Rect { position: self.position.into(), size: self.size.into() }
    }
}

struct AttachedCall {
    view: wry::WebView,
    events: Receiver<Status>,
    bounds: Bounds,
    visible: bool,
}

#[derive(Default)]
pub struct CallDock {
    open: bool,
    expanded: bool,
    attached: Option<AttachedCall>,
    status: Status,
    error: Option<String>,
}

impl CallDock {
    pub fn open(&mut self) {
        self.open = true;
        self.expanded = true;
    }

    pub fn expanded(&self) -> bool {
        self.open && self.expanded
    }

    pub fn close(&mut self) {
        if let Some(attached) = self.attached.take() {
            let _ = attached.view.focus_parent();
        }
        *self = Self::default();
    }

    pub fn panel(&mut self, ui: &mut egui::Ui, at_login: bool) -> Option<Rect> {
        if !self.open {
            return None;
        }
        if let Some(attached) = &self.attached {
            for status in attached.events.try_iter() {
                self.status = status;
            }
        }

        let palette = theme::p();
        let height = if !self.expanded {
            48.0
        } else if at_login {
            ui.available_height().max(48.0)
        } else {
            (ui.available_height() * 0.55).min(520.0)
        };
        egui::Panel::bottom("call_dock")
            .exact_size(height)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(palette.sidebar).stroke(Stroke::new(1.0, palette.border())))
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Call Lab").family(theme::semibold()).color(palette.strong));
                        ui.label(RichText::new(self.status.label()).color(if self.status == Status::Connected {
                            palette.green
                        } else {
                            palette.muted
                        }));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let close = if self.status == Status::Ready { "Close" } else { "End call" };
                            if ui.button(close).clicked() {
                                self.close();
                                ui.ctx().request_repaint();
                            } else if ui.button(if self.expanded { "Minimize" } else { "Show call" }).clicked() {
                                self.expanded = !self.expanded;
                                ui.ctx().request_repaint();
                            }
                        });
                    });
                });

                if !self.expanded() {
                    return None;
                }
                if let Some(error) = &self.error {
                    ui.colored_label(palette.red, error);
                    return None;
                }
                let rect = ui.available_rect_before_wrap();
                if rect.height() < 24.0 {
                    return None;
                }
                ui.allocate_rect(rect, Sense::hover());
                Some(rect)
            })
            .inner
    }

    /// Called after the rest of the native UI so its dialogs can take precedence.
    pub fn sync(&mut self, frame: &eframe::Frame, ctx: &egui::Context, area: Option<Rect>) {
        let result = self.sync_view(frame, ctx, area);
        if let Err(error) = result {
            self.attached = None;
            self.status = Status::Ready;
            self.error = Some(format!("Could not open the Call Lab. {error}"));
            ctx.request_repaint();
        }
    }

    fn sync_view(&mut self, frame: &eframe::Frame, ctx: &egui::Context, area: Option<Rect>) -> wry::Result<()> {
        let Some(rect) = area.filter(|_| self.expanded()) else {
            if let Some(attached) = &mut self.attached
                && attached.visible
            {
                attached.view.set_visible(false)?;
                let _ = attached.view.evaluate_script("window.dispatchEvent(new Event('call-dock-hidden'))");
                attached.visible = false;
            }
            return Ok(());
        };
        let bounds = Bounds::from_rect(rect, ctx.pixels_per_point());
        if let Some(attached) = &mut self.attached {
            if bounds != attached.bounds {
                attached.view.set_bounds(bounds.native())?;
                attached.bounds = bounds;
            }
            if !attached.visible {
                attached.view.set_visible(true)?;
                let _ = attached.view.evaluate_script("window.dispatchEvent(new Event('call-dock-visible'))");
                attached.visible = true;
            }
            return Ok(());
        }

        let (tx, events) = mpsc::channel();
        let wake = ctx.clone();
        let view = web_window::call_page()
            .with_bounds(bounds.native())
            .with_focused(false)
            .with_ipc_handler(move |request| {
                if web_window::is_call_origin(request.uri())
                    && let Some(status) = Status::from_message(request.body())
                {
                    let _ = tx.send(status);
                    wake.request_repaint();
                }
            })
            .build_as_child(frame)?;
        self.attached = Some(AttachedCall { view, events, bounds, visible: true });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_bounds_share_the_rounded_viewport_edges() {
        let rect = Rect::from_min_max(egui::pos2(5.0, 52.0), egui::pos2(953.0, 546.0));
        let bounds = Bounds::from_rect(rect, 1.25);
        assert_eq!(bounds.position, PhysicalPosition::new(6, 65));
        assert_eq!(bounds.size, PhysicalSize::new(1185, 618));
    }

    #[test]
    fn only_call_states_can_update_the_dock() {
        assert!(matches!(Status::from_message("call-connected"), Some(Status::Connected)));
        assert!(Status::from_message("open-url").is_none());
        assert!(Status::from_message("call-connected\n").is_none());
    }
}
