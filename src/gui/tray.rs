//! The tray icon (menu bar icon on macOS): open the window, turn the server
//! on or off, or quit, also while the window is closed.
//!
//! Clicks arrive on other threads; they are queued here and the app is woken
//! up, so they are handled even while the window is hidden.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// What the user picked in the tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayAction {
    Show,
    Toggle,
    Quit,
}

pub(crate) struct Tray {
    icon: TrayIcon,
    toggle: MenuItem,
    actions: Receiver<TrayAction>,
    /// The state the menu and tooltip show.
    shown_running: Option<bool>,
}

impl Tray {
    /// Creates the icon, or `None` if the desktop has no tray.
    pub(crate) fn new(ctx: &egui::Context, png: &[u8]) -> Option<Self> {
        let open = MenuItem::new("Open YourTURN", true, None);
        let toggle = MenuItem::new("Turn on", true, None);
        let quit = MenuItem::new("Quit YourTURN", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &toggle, &PredefinedMenuItem::separator(), &quit])
            .ok()?;

        let icon = tray_icon_image(png)?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("YourTURN")
            .with_icon(icon)
            .build()
            .map_err(|e| log::warn!("No tray icon: {e}"))
            .ok()?;

        let (tx, actions) = mpsc::channel();
        let (open_id, toggle_id, quit_id) =
            (open.id().clone(), toggle.id().clone(), quit.id().clone());
        let (menu_tx, menu_ctx) = (tx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let action = if event.id == open_id {
                TrayAction::Show
            } else if event.id == toggle_id {
                TrayAction::Toggle
            } else if event.id == quit_id {
                TrayAction::Quit
            } else {
                return;
            };
            let _ = menu_tx.send(action);
            menu_ctx.request_repaint();
        })));
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // A left click (or double click) opens the window.
            let open = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if open {
                let _ = tx.send(TrayAction::Show);
                click_ctx.request_repaint();
            }
        }));

        Some(Self {
            icon: tray,
            toggle,
            actions,
            shown_running: None,
        })
    }

    /// Clicks since the last call.
    pub(crate) fn actions(&self) -> Vec<TrayAction> {
        self.actions.try_iter().collect()
    }

    /// Updates the menu and tooltip when the server goes on or off.
    pub(crate) fn show_running(&mut self, running: bool) {
        if self.shown_running == Some(running) {
            return;
        }
        self.shown_running = Some(running);
        self.toggle
            .set_text(if running { "Turn off" } else { "Turn on" });
        let _ = self.icon.set_tooltip(Some(if running {
            "YourTURN: the server is on"
        } else {
            "YourTURN: the server is off"
        }));
    }
}

/// The app icon at 64 px, a good size for every tray.
fn tray_icon_image(png: &[u8]) -> Option<Icon> {
    let image = eframe::icon_data::from_png_bytes(png).ok()?;
    let (rgba, size) = downscale(&image.rgba, image.width as usize, 64);
    Icon::from_rgba(rgba, size as u32, size as u32).ok()
}

/// Box-filters a square RGBA image down to `target` pixels per side (or
/// keeps it if it is not larger).
fn downscale(rgba: &[u8], size: usize, target: usize) -> (Vec<u8>, usize) {
    if size <= target || !size.is_multiple_of(target) {
        return (rgba.to_vec(), size);
    }
    let factor = size / target;
    let mut out = vec![0u8; target * target * 4];
    for y in 0..target {
        for x in 0..target {
            let mut sum = [0u32; 4];
            for dy in 0..factor {
                for dx in 0..factor {
                    let i = ((y * factor + dy) * size + x * factor + dx) * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(rgba[i + c]);
                    }
                }
            }
            let n = (factor * factor) as u32;
            let o = (y * target + x) * 4;
            for c in 0..4 {
                out[o + c] = (sum[c] / n) as u8;
            }
        }
    }
    (out, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_by_averaging() {
        // 2x2 -> 1x1: the average of the four pixels.
        let rgba = [
            0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ];
        assert_eq!(downscale(&rgba, 2, 1), (vec![127, 127, 127, 255], 1));
        // Not larger: unchanged.
        assert_eq!(downscale(&rgba, 2, 4).1, 2);
    }

    #[test]
    fn app_icon_decodes() {
        let icon = include_bytes!("../../assets/icon-256.png");
        let image = eframe::icon_data::from_png_bytes(icon).unwrap();
        let (rgba, size) = downscale(&image.rgba, image.width as usize, 64);
        assert_eq!((size, rgba.len()), (64, 64 * 64 * 4));
    }
}
