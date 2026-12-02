//! The yourfile.here panel: choose how yourfile.here uses this relay, then
//! scan the QR code or copy the link.

use eframe::egui::{
    self, vec2, Align, Color32, ColorImage, CornerRadius, Frame, Id, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, TextureOptions, Ui,
};

use super::theme::{regular, semibold};
use super::{widgets, App};
use crate::controller::Status;
use crate::info::ServerInfo;
use crate::yourfile::{self, RelayMode, QR_QUIET_ZONE};

/// Target size of the QR code in points (rounded to whole pixels per module).
const QR_SIZE: f32 = 250.0;

pub(crate) fn show(app: &mut App, ctx: &egui::Context, status: &Status) {
    if !app.yourfile_open {
        return;
    }
    let p = app.palette;
    let max_height = (ctx.content_rect().height() - 140.0).max(240.0);
    let mut close = false;

    let modal = egui::Modal::new(Id::unique("yourfile_panel"))
        .frame(
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(20)),
        )
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Use with yourfile.here")
                        .font(semibold(18.0))
                        .color(p.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            ui.add_space(6.0);
            ScrollArea::vertical()
                .max_height(max_height)
                .min_scrolled_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| match status {
                    Status::Running { info, .. } => contents(app, ui, info),
                    _ => {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Turn the server on first.")
                                .font(regular(14.0))
                                .color(p.muted),
                        );
                        ui.add_space(8.0);
                    }
                });
        });

    if close || modal.should_close() {
        app.yourfile_open = false;
        app.qr_cache = None;
    }
}

fn contents(app: &mut App, ui: &mut Ui, info: &ServerInfo) {
    let p = app.palette;

    // How yourfile.here should use the relay.
    for mode in RelayMode::ALL {
        if mode_option(ui, app, mode) && app.config.yourfile_mode != mode {
            app.config.yourfile_mode = mode;
            app.save_config();
        }
        ui.add_space(4.0);
    }

    // The address in the link is the one the server announces.
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!(
            "Relay address: {}{}",
            info.address(),
            if info.relay_ip_auto {
                " (auto-detected)"
            } else {
                ""
            }
        ))
        .font(semibold(13.0))
        .color(p.text),
    );
    ui.label(
        RichText::new(
            "On the wrong network (VPN, Ethernet instead of Wi-Fi)? Change the Public IP in Settings.",
        )
        .font(regular(12.0))
        .color(p.muted),
    );
    ui.add_space(8.0);
    ui.label(
        RichText::new(
            "Anyone with this link or QR code can use your relay: it includes the password.",
        )
        .font(semibold(12.5))
        .color(p.warning),
    );
    ui.add_space(2.0);
    ui.label(
        RichText::new(
            "If a device can't reach it, allow YourTURN through this computer's firewall.",
        )
        .font(regular(12.5))
        .color(p.muted),
    );
    ui.add_space(12.0);

    // With several users, the link is for one of them.
    let info = link_user(app, ui, info);
    let info = &info;

    let mode = app.config.yourfile_mode;
    match yourfile::link_for(info, &app.config.yourfile_url, mode) {
        Ok(link) => {
            if let Some(texture) = qr_texture(app, ui.ctx(), &link) {
                let modules = texture.size()[0] as f32;
                let size = (QR_SIZE / modules).floor().max(3.0) * modules;
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        texture.id(),
                        vec2(size, size),
                    )));
                });
                ui.add_space(10.0);
            }
            if widgets::primary_button(ui, &p, "Copy link", true).clicked() {
                app.copy(ui.ctx(), "yourfile.here link", link);
            }
        }
        Err(e) => {
            ui.label(RichText::new(e.to_string()).color(p.danger));
        }
    }
}

/// Lets the user pick whose name and password go into the link, and
/// returns the server details for that user.
fn link_user(app: &mut App, ui: &mut Ui, info: &ServerInfo) -> ServerInfo {
    let p = app.palette;
    if app.config.users.is_empty() {
        return info.clone();
    }
    let known = |name: &str| app.config.users.iter().any(|u| u.name.trim() == name);
    if app.link_user.as_deref().is_some_and(|name| !known(name)) {
        app.link_user = None;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Link for").font(regular(13.0)).color(p.muted));
        let current = app
            .link_user
            .clone()
            .unwrap_or_else(|| info.username.clone());
        egui::ComboBox::from_id_salt("link_user")
            .selected_text(current)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.link_user, None, &info.username);
                for user in &app.config.users {
                    let name = user.name.trim().to_owned();
                    ui.selectable_value(&mut app.link_user, Some(name.clone()), name);
                }
            });
    });
    ui.label(
        RichText::new(
            "Give each device the link of its own user: removing that user in Settings \
             then takes the relay away from that device only.",
        )
        .font(regular(12.0))
        .color(p.muted),
    );
    ui.add_space(10.0);
    let selected = app
        .link_user
        .as_deref()
        .and_then(|name| app.config.users.iter().find(|u| u.name.trim() == name));
    match selected {
        Some(user) => info.for_user(user.name.trim(), &user.password),
        None => info.clone(),
    }
}

/// A selectable row with a radio dot, the mode name and its explanation.
fn mode_option(ui: &mut Ui, app: &App, mode: RelayMode) -> bool {
    let p = app.palette;
    let selected = app.config.yourfile_mode == mode;
    let fill = if selected {
        p.accent_soft
    } else {
        p.surface_alt
    };
    let stroke = if selected {
        Stroke::new(1.5, p.accent)
    } else {
        Stroke::new(1.0, Color32::TRANSPARENT)
    };
    let response = Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                let c = rect.center();
                ui.painter().circle_stroke(
                    c,
                    7.0,
                    Stroke::new(1.6, if selected { p.accent } else { p.muted }),
                );
                if selected {
                    ui.painter().circle_filled(c, 3.8, p.accent);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(mode.label())
                            .font(semibold(14.0))
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(mode.description())
                            .font(regular(12.5))
                            .color(p.muted),
                    );
                });
            });
        })
        .response;
    ui.interact(
        response.rect,
        ui.scope_id().with(mode.as_str()),
        Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

/// The QR code of `link` as a texture: dark modules on white with a quiet
/// zone, so it scans in the dark theme too. Cached until the link changes.
fn qr_texture(app: &mut App, ctx: &egui::Context, link: &str) -> Option<egui::TextureHandle> {
    if let Some((cached, texture)) = &app.qr_cache {
        if cached == link {
            return Some(texture.clone());
        }
    }
    let (size, dark) = yourfile::qr_modules(link)?;
    let total = size + 2 * QR_QUIET_ZONE;
    let mut pixels = vec![Color32::WHITE; total * total];
    for y in 0..size {
        for x in 0..size {
            if dark[y * size + x] {
                pixels[(y + QR_QUIET_ZONE) * total + x + QR_QUIET_ZONE] = Color32::BLACK;
            }
        }
    }
    let image = ColorImage::new([total, total], pixels);
    let texture = ctx.load_texture("yourfile-qr", image, TextureOptions::NEAREST);
    app.qr_cache = Some((link.to_owned(), texture.clone()));
    Some(texture)
}
