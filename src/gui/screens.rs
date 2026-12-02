//! The screens: a header, the Home / Settings / Logs pages and a bottom tab
//! bar. Home has the big round power button, live numbers and the
//! connection details.

use eframe::egui::{
    self, pos2, vec2, Align, Align2, CornerRadius, Frame, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui,
};

use super::theme::{regular, semibold};
use super::widgets::{self, Icon};
use super::{App, Page};
use crate::controller::Status;

pub fn show(app: &mut App, ui: &mut Ui, status: &Status) {
    let p = app.palette;

    egui::Panel::top("header")
        .show_separator_line(false)
        .frame(Frame::new().fill(p.bg).inner_margin(Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 10,
        }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::logo(ui, 30.0);
                let title = match app.page {
                    Page::Home => "YourTURN",
                    Page::Settings => "Settings",
                    Page::Logs => "Logs",
                };
                ui.label(RichText::new(title).font(semibold(18.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    app.notice_label(ui)
                });
            });
        });

    egui::Panel::bottom("tabs")
        .exact_size(66.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border))
                .inner_margin(Margin::symmetric(8, 6)),
        )
        .show(ui, |ui| tab_bar(app, ui));

    egui::CentralPanel::default_margins()
        .frame(Frame::new().fill(p.bg).inner_margin(Margin {
            left: 20,
            right: 8,
            top: 4,
            bottom: 16,
        }))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .content_margin(Margin {
                    left: 0,
                    right: 12,
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| match app.page {
                    Page::Home => home(app, ui, status),
                    Page::Settings => app.settings_form(ui, status),
                    Page::Logs => {
                        let height = (ui.available_height() - 60.0).max(280.0);
                        widgets::card(ui, &p, |ui| {
                            ui.horizontal(|ui| {
                                widgets::section_title(ui, &p, "Activity");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    app.logs_actions(ui)
                                });
                            });
                            app.logs_view(ui, height);
                        });
                    }
                });
        });
}

fn tab_bar(app: &mut App, ui: &mut Ui) {
    let p = app.palette;
    let tabs = [
        (Icon::Home, "Home", Page::Home),
        (Icon::Settings, "Settings", Page::Settings),
        (Icon::Logs, "Logs", Page::Logs),
    ];
    let width = ui.available_width() / tabs.len() as f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (icon, label, page) in tabs {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
            let selected = app.page == page;
            let color = if selected {
                p.accent
            } else if response.hovered() {
                p.text
            } else {
                p.muted
            };
            let painter = ui.painter_at(rect);
            let icon_center = pos2(rect.center().x, rect.top() + 16.0);
            if selected {
                let pill = Rect::from_center_size(icon_center, vec2(56.0, 28.0));
                painter.rect_filled(pill, CornerRadius::same(14), p.accent_soft);
            }
            widgets::paint_icon(
                &painter,
                Rect::from_center_size(icon_center, vec2(18.0, 18.0)),
                icon,
                color,
            );
            let font = if selected {
                semibold(12.0)
            } else {
                regular(12.0)
            };
            painter.text(
                pos2(rect.center().x, rect.top() + 42.0),
                Align2::CENTER_CENTER,
                label,
                font,
                color,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.page = page;
            }
        }
    });
}

fn home(app: &mut App, ui: &mut Ui, status: &Status) {
    let p = app.palette;
    let view = app.status_view(status);

    ui.add_space(6.0);
    ui.vertical_centered(|ui| {
        let hint = if status.is_running() {
            "Turn off"
        } else {
            "Turn on"
        };
        if widgets::power_button(ui, &p, 148.0, status.is_running(), status.is_busy())
            .on_hover_text(hint)
            .clicked()
        {
            app.toggle_server(status);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(&view.title)
                .font(semibold(21.0))
                .color(p.text),
        );
        let sub_color = if matches!(status, Status::Failed(_)) {
            p.danger
        } else {
            p.muted
        };
        ui.label(
            RichText::new(&view.subtitle)
                .font(regular(13.5))
                .color(sub_color),
        );
    });

    ui.add_space(18.0);
    let values = app.stat_values(status);
    let gap = 10.0;
    let tile = (ui.available_width() - 2.0 * gap) / 3.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (label, value) in ["Uptime", "Sessions", "Traffic"].iter().zip(values.iter()) {
            widgets::stat_tile(ui, &p, label, value, tile, p.surface);
        }
    });

    ui.add_space(14.0);
    let (info, live) = app.info(status);
    widgets::card(ui, &p, |ui| {
        ui.horizontal(|ui| {
            widgets::section_title(ui, &p, "Connection");
            if !live {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::pill(ui, "Preview", p.muted, p.surface_alt);
                });
            }
        });
        ui.add_space(4.0);
        let Some(info) = info else {
            ui.label(
                RichText::new("Fix the settings to see the connection details.").color(p.warning),
            );
            return;
        };
        app.connection_rows(ui, &info, 86.0);
        app.other_networks(ui, &info);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let half = (ui.available_width() - 8.0) / 2.0;
            ui.allocate_ui(vec2(half, 38.0), |ui| {
                if widgets::primary_button(ui, &p, "Copy iceServers", true).clicked() {
                    app.copy(ui.ctx(), "iceServers JSON", info.ice_servers_json());
                }
            });
            ui.allocate_ui(vec2(half, 38.0), |ui| {
                if widgets::secondary_button(ui, &p, "Copy JavaScript", true).clicked() {
                    app.copy(ui.ctx(), "JavaScript snippet", info.js_snippet());
                }
            });
        });
        ui.add_space(8.0);
        if widgets::secondary_button(ui, &p, "yourfile.here", true)
            .on_hover_text("Set up yourfile.here to use this relay with a link or QR code")
            .clicked()
        {
            app.yourfile_open = true;
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(App::network_hint(&info))
                .font(regular(12.0))
                .color(p.muted),
        );
        if let Some(hint) = info.port_forwarding_hint(&app.addresses) {
            ui.add_space(4.0);
            ui.label(RichText::new(hint).font(regular(12.0)).color(p.warning));
        }
    });

    if status.is_running() {
        ui.add_space(14.0);
        app.sessions_card(ui, status);
    }
}
