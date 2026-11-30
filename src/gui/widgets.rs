//! Custom-painted widgets shared by the screens.

use std::f32::consts::PI;

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Button, Color32, CornerRadius, Frame, Layout, Margin, Painter,
    Pos2, Rect, Response, RichText, Sense, Shadow, Shape, Stroke, StrokeKind, Ui, Vec2,
};

use super::theme::{regular, semibold, Palette};

// ------------------------------------------------------------------ layout

/// A rounded surface around a group of widgets.
pub fn card<R>(ui: &mut Ui, p: &Palette, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    card_with(ui, p, p.surface, 16, add_contents)
}

pub fn card_with<R>(
    ui: &mut Ui,
    p: &Palette,
    fill: Color32,
    margin: i8,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let shadow = if p.dark {
        Shadow::NONE
    } else {
        Shadow {
            offset: [0, 2],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(14),
        }
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(margin))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// Reserves exactly `width × height` and lays `add_contents` out inside it
/// (left-aligned, clipped), so columns line up across rows.
pub fn fixed_cell(ui: &mut Ui, width: f32, height: f32, add_contents: impl FnOnce(&mut Ui)) {
    fixed_cell_with(
        ui,
        width,
        height,
        Layout::left_to_right(Align::Center),
        add_contents,
    );
}

/// Like [`fixed_cell`] with a custom layout for the contents.
pub fn fixed_cell_with(
    ui: &mut Ui,
    width: f32,
    height: f32,
    layout: Layout,
    add_contents: impl FnOnce(&mut Ui),
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // A child Ui (unlike `scope_builder`) does not allocate space in the
    // parent again, so the parent cursor stays after the reserved rect.
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    cell.set_clip_rect(rect.intersect(ui.clip_rect()));
    add_contents(&mut cell);
}

// ----------------------------------------------------------------- buttons

pub fn primary_button(ui: &mut Ui, p: &Palette, text: &str, full_width: bool) -> Response {
    if full_width {
        return ui
            .with_layout(Layout::top_down_justified(Align::Center), |ui| {
                primary_button(ui, p, text, false)
            })
            .inner;
    }
    let b = Button::new(RichText::new(text).font(semibold(14.0)).color(p.on_accent))
        .fill(p.accent)
        .corner_radius(CornerRadius::same(10))
        .min_size(vec2(0.0, 38.0));
    ui.add(b)
}

pub fn secondary_button(ui: &mut Ui, p: &Palette, text: &str, full_width: bool) -> Response {
    if full_width {
        return ui
            .with_layout(Layout::top_down_justified(Align::Center), |ui| {
                secondary_button(ui, p, text, false)
            })
            .inner;
    }
    let b = Button::new(RichText::new(text).font(semibold(14.0)).color(p.text))
        .fill(p.surface_alt)
        .corner_radius(CornerRadius::same(10))
        .min_size(vec2(0.0, 38.0));
    ui.add(b)
}

/// Small square button with a painted icon.
pub fn icon_button(ui: &mut Ui, p: &Palette, icon: Icon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let response = response.on_hover_text(tooltip);
    let painter = ui.painter_at(rect);
    let fill = if response.is_pointer_button_down_on() {
        p.border
    } else if response.hovered() {
        p.surface_alt
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    let color = if response.hovered() {
        p.accent
    } else {
        p.muted
    };
    paint_icon(
        &painter,
        Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
        icon,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Big round power button.
pub fn power_button(ui: &mut Ui, p: &Palette, diameter: f32, on: bool, busy: bool) -> Response {
    let ring = 14.0;
    let size = vec2(diameter + ring * 2.0, diameter + ring * 2.0);
    let sense = if busy { Sense::hover() } else { Sense::click() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter_at(rect);
    let c = rect.center();
    let r = diameter / 2.0;
    let t = ui.ctx().animate_bool_responsive(response.id, on);
    let hovered = response.hovered() && !busy;

    // Soft halo while running.
    if t > 0.0 {
        let pulse = ((ui.input(|i| i.time) * 2.0).sin() as f32 * 0.5 + 0.5) * t;
        painter.circle_filled(
            c,
            r + ring * (0.55 + 0.45 * pulse),
            p.accent.gamma_multiply(0.10 + 0.06 * pulse),
        );
        painter.circle_filled(c, r + ring * 0.45, p.accent.gamma_multiply(0.14 * t));
        ui.ctx().request_repaint();
    }

    let off_fill = p.surface;
    let fill = lerp_color(off_fill, p.accent, t);
    painter.circle_filled(
        pos2(c.x, c.y + 3.0),
        r,
        Color32::from_black_alpha(if p.dark { 40 } else { 18 }),
    );
    painter.circle_filled(c, r, fill);
    let border = if hovered && !on { p.accent } else { p.border };
    painter.circle_stroke(c, r, Stroke::new(if on { 0.0 } else { 2.0 }, border));

    let symbol = lerp_color(if hovered { p.accent } else { p.muted }, p.on_accent, t);
    if busy {
        let time = ui.input(|i| i.time) as f32;
        let start = time * 4.0;
        arc(
            &painter,
            c,
            r * 0.36,
            start,
            start + PI * 1.3,
            Stroke::new(r * 0.07, symbol),
        );
        ui.ctx().request_repaint();
    } else {
        power_symbol(&painter, c, r * 0.34, Stroke::new(r * 0.075, symbol));
    }
    response.on_hover_cursor(if busy {
        egui::CursorIcon::Wait
    } else {
        egui::CursorIcon::PointingHand
    })
}

// ------------------------------------------------------------- small parts

pub fn stat_tile(ui: &mut Ui, p: &Palette, label: &str, value: &str, width: f32, fill: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
    let painter = ui.painter_at(rect.expand(1.0));
    painter.rect_filled(rect, CornerRadius::same(12), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
    painter.text(
        pos2(rect.left() + 14.0, rect.top() + 14.0),
        Align2::LEFT_TOP,
        label,
        regular(12.0),
        p.muted,
    );
    let galley = painter.layout_no_wrap(value.to_owned(), semibold(18.0), p.text);
    let clip = Rect::from_min_max(
        pos2(rect.left() + 14.0, rect.top() + 32.0),
        pos2(rect.right() - 8.0, rect.bottom()),
    );
    ui.painter_at(clip).galley(clip.min, galley, p.text);
}

pub fn pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), semibold(12.0), fg);
    let size = galley.size() + vec2(26.0, 10.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same((size.y / 2.0) as u8), bg);
    painter.circle_filled(pos2(rect.left() + 11.0, rect.center().y), 3.5, fg);
    painter.galley(pos2(rect.left() + 19.0, rect.top() + 5.0), galley, fg);
    response
}

pub fn section_title(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).font(semibold(15.0)).color(p.text));
}

/// `label  value…  [eye] [copy]` row. Returns (copy clicked, eye clicked).
pub fn kv_row(
    ui: &mut Ui,
    p: &Palette,
    label: &str,
    value: &str,
    secret: Option<bool>,
    label_width: f32,
) -> (bool, bool) {
    let height = 30.0;
    let shown = match secret {
        Some(false) => "•".repeat(value.chars().count().min(14)),
        _ => value.to_owned(),
    };
    let mut copy = false;
    let mut eye = false;
    ui.horizontal(|ui| {
        fixed_cell(ui, label_width, height, |ui| {
            ui.label(RichText::new(label).font(regular(13.0)).color(p.muted));
        });
        let buttons = if secret.is_some() { 2.0 } else { 1.0 };
        let spacing = ui.spacing().item_spacing.x;
        let value_width = (ui.available_width() - buttons * (30.0 + spacing)).max(40.0);
        fixed_cell(ui, value_width, height, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&shown).monospace().color(p.text))
                    .truncate()
                    .selectable(secret.is_none()),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            copy =
                icon_button(ui, p, Icon::Copy, &format!("Copy {}", label.to_lowercase())).clicked();
            if let Some(visible) = secret {
                let (icon, tip) = if visible {
                    (Icon::EyeOff, "Hide")
                } else {
                    (Icon::Eye, "Show")
                };
                eye = icon_button(ui, p, icon, tip).clicked();
            }
        });
    });
    (copy, eye)
}

// ------------------------------------------------------------------- icons

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Copy,
    Eye,
    EyeOff,
    Home,
    Settings,
    Logs,
}

/// Paints a simple line icon into `rect` (designed for 16×16).
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width() / 16.0;
    let at = |x: f32, y: f32| pos2(rect.left() + x * s, rect.top() + y * s);
    let stroke = Stroke::new(1.6 * s, color);
    match icon {
        Icon::Copy => {
            let back = Rect::from_min_max(at(1.5, 1.5), at(10.5, 10.5));
            let front = Rect::from_min_max(at(5.5, 5.5), at(14.5, 14.5));
            painter.rect_stroke(
                back,
                CornerRadius::same((2.0 * s) as u8),
                stroke,
                StrokeKind::Middle,
            );
            painter.rect_filled(
                front.expand(1.0 * s),
                CornerRadius::same((2.0 * s) as u8),
                Color32::TRANSPARENT,
            );
            painter.rect_stroke(
                front,
                CornerRadius::same((2.0 * s) as u8),
                stroke,
                StrokeKind::Middle,
            );
        }
        Icon::Eye | Icon::EyeOff => {
            let c = at(8.0, 8.0);
            let mut upper = Vec::new();
            let mut lower = Vec::new();
            for i in 0..=20 {
                let x = -1.0 + 2.0 * i as f32 / 20.0;
                let y = (1.0 - x * x).max(0.0).sqrt() * 4.2 * s;
                upper.push(pos2(c.x + x * 7.0 * s, c.y - y));
                lower.push(pos2(c.x + x * 7.0 * s, c.y + y));
            }
            painter.add(Shape::line(upper, stroke));
            painter.add(Shape::line(lower, stroke));
            painter.circle_stroke(c, 2.2 * s, stroke);
            if icon == Icon::EyeOff {
                painter.line_segment([at(2.0, 14.0), at(14.0, 2.0)], stroke);
            }
        }
        Icon::Home => {
            painter.add(Shape::line(
                vec![at(1.5, 7.5), at(8.0, 2.0), at(14.5, 7.5)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![at(3.5, 6.0), at(3.5, 14.0), at(12.5, 14.0), at(12.5, 6.0)],
                stroke,
            ));
            painter.line_segment([at(6.5, 14.0), at(6.5, 10.0)], stroke);
            painter.line_segment([at(6.5, 10.0), at(9.5, 10.0)], stroke);
            painter.line_segment([at(9.5, 10.0), at(9.5, 14.0)], stroke);
        }
        Icon::Settings => {
            for (y, knob) in [(3.5, 10.5), (8.0, 5.0), (12.5, 9.0)] {
                painter.line_segment([at(1.5, y), at(14.5, y)], stroke);
                painter.circle_filled(at(knob, y), 2.4 * s, color);
            }
        }
        Icon::Logs => {
            for y in [3.5, 8.0, 12.5] {
                painter.circle_filled(at(2.5, y), 1.2 * s, color);
                painter.line_segment([at(5.5, y), at(14.5, y)], stroke);
            }
        }
    }
}

/// The ring-with-arrows symbol from the app icon. `size` is the side of the
/// icon square the glyph was designed in.
pub fn brand_glyph(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    const R: f32 = 0.3023;
    const W: f32 = 0.0592;
    const SHAFT_DY: f32 = 0.0712;
    const TIP_DX: f32 = -0.012;
    const LEG: f32 = 0.0583;
    const CAP_DEG: f32 = 6.0;

    let r = R * size;
    let w = W * size;
    let dy = SHAFT_DY * size;
    let a0 = CAP_DEG.to_radians();
    let a1 = PI - (dy / r).asin();
    let mut upper: Vec<Pos2> = (0..=48)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / 48.0;
            pos2(center.x + r * a.cos(), center.y - r * a.sin())
        })
        .collect();
    let tip = pos2(center.x + TIP_DX * size, center.y - dy);
    upper.push(tip);
    let leg = LEG * size;
    let chevron = vec![
        pos2(tip.x - leg, tip.y - leg),
        tip,
        pos2(tip.x - leg, tip.y + leg),
    ];
    let mirror = |q: &Pos2| pos2(2.0 * center.x - q.x, 2.0 * center.y - q.y);

    let stroke = Stroke::new(w, color);
    for line in [
        upper.clone(),
        chevron.clone(),
        upper.iter().map(mirror).collect::<Vec<_>>(),
        chevron.iter().map(mirror).collect::<Vec<_>>(),
    ] {
        // Round caps and joins at the ends and corners.
        for q in [line[0], line[line.len() - 1], line[line.len() - 2]] {
            painter.circle_filled(q, w / 2.0, color);
        }
        painter.add(Shape::line(line, stroke));
    }
}

/// The app icon (blue squircle + glyph) painted at `rect`.
pub fn app_icon(painter: &Painter, rect: Rect) {
    let side = rect.width().min(rect.height());
    let c = rect.center();
    let n = 2.65f32;
    let half = side / 2.0;
    let points: Vec<Pos2> = (0..96)
        .map(|i| {
            let t = 2.0 * PI * i as f32 / 96.0;
            let (sn, cs) = t.sin_cos();
            pos2(
                c.x + half * cs.signum() * cs.abs().powf(2.0 / n),
                c.y + half * sn.signum() * sn.abs().powf(2.0 / n),
            )
        })
        .collect();
    painter.add(Shape::convex_polygon(
        points,
        super::theme::BRAND,
        Stroke::NONE,
    ));
    brand_glyph(painter, c, side, Color32::WHITE);
}

pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    app_icon(&ui.painter_at(rect.expand(1.0)), rect);
    response
}

fn power_symbol(painter: &Painter, c: Pos2, r: f32, stroke: Stroke) {
    // Ring with a gap at the top, plus the vertical bar.
    arc(
        painter,
        c,
        r,
        -PI / 2.0 + 0.75,
        -PI / 2.0 - 0.75 + 2.0 * PI,
        stroke,
    );
    painter.line_segment(
        [pos2(c.x, c.y - r * 1.15), pos2(c.x, c.y - r * 0.25)],
        stroke,
    );
    painter.circle_filled(pos2(c.x, c.y - r * 1.15), stroke.width / 2.0, stroke.color);
    painter.circle_filled(pos2(c.x, c.y - r * 0.25), stroke.width / 2.0, stroke.color);
}

/// Arc in screen angles (0 = right, clockwise positive because y points down).
fn arc(painter: &Painter, c: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) {
    let n = 48;
    let points: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    painter.circle_filled(points[0], stroke.width / 2.0, stroke.color);
    painter.circle_filled(points[n], stroke.width / 2.0, stroke.color);
    painter.add(Shape::line(points, stroke));
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}
