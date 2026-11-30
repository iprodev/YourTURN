//! Desktop app built with egui/eframe: one big ON/OFF button, copyable
//! connection info, settings and a live log.

mod style;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Grid, Layout, RichText, ScrollArea, Sense,
    TextEdit, TextStyle, Ui, Vec2,
};

use crate::config::{
    default_config_path, generate_password, Config, Field, GENERATED_PASSWORD_LEN,
};
use crate::controller::{Controller, Status};
use crate::info::ServerInfo;
use crate::logging::{self, LogLine};
use crate::net::{self, LocalAddress};
use crate::server::{format_bytes, format_duration};
use crate::{APP_NAME, VERSION};

use style::{AMBER, GREEN, GREY, RED};

const ICON_PNG: &[u8] = include_bytes!("../../assets/icon-256.png");
const NOTICE_DURATION: Duration = Duration::from_millis(1800);
const DEFAULT_RELAY_RANGE: (u16, u16) = (49152, 65535);

/// Opens the desktop app and blocks until its window is closed.
pub fn run(config_path: Option<PathBuf>) -> anyhow::Result<()> {
    logging::init(false, false);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("yourturn")
        .with_inner_size([470.0, 760.0])
        .with_min_inner_size([380.0, 520.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, config_path)?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Info,
    Error,
}

struct Notice {
    text: String,
    kind: NoticeKind,
    until: Instant,
}

struct App {
    controller: Controller,
    config: Config,
    saved_config: Config,
    config_path: Option<PathBuf>,
    addresses: Vec<LocalAddress>,
    lan_ip: Option<IpAddr>,
    show_password: bool,
    show_secret: bool,
    settings_open: bool,
    public_ip_job: Option<Receiver<Result<IpAddr, String>>>,
    notice: Option<Notice>,
    logs: Vec<LogLine>,
    logs_generation: u64,
}

impl App {
    fn new(ctx: &egui::Context, config_path: Option<PathBuf>) -> anyhow::Result<Self> {
        let repaint = ctx.clone();
        logging::set_listener(move || repaint.request_repaint());

        let repaint = ctx.clone();
        let controller = Controller::new(move || repaint.request_repaint())?;

        let config_path = config_path.or_else(default_config_path);
        let config = match &config_path {
            Some(path) => match Config::load_or_create(path) {
                Ok(outcome) => {
                    if let Some(w) = outcome.warning {
                        log::warn!("{w}");
                    }
                    outcome.config
                }
                Err(e) => {
                    log::warn!("{e:#}; using default settings");
                    Config::default()
                }
            },
            None => {
                log::warn!("No settings directory available; settings will not be saved.");
                Config::default()
            }
        };

        let mut app = Self {
            controller,
            saved_config: config.clone(),
            config,
            config_path,
            addresses: Vec::new(),
            lan_ip: None,
            show_password: false,
            show_secret: false,
            settings_open: false,
            public_ip_job: None,
            notice: None,
            logs: Vec::new(),
            logs_generation: u64::MAX,
        };
        app.refresh_network();
        log::info!("{APP_NAME} {VERSION} ready. Press \"Turn ON\" to start the TURN server.");
        Ok(app)
    }

    fn refresh_network(&mut self) {
        self.addresses = net::local_addresses();
        self.lan_ip = net::detect_local_ip(false);
    }

    fn save_config(&mut self) {
        if self.config == self.saved_config {
            return;
        }
        if let Some(path) = &self.config_path {
            match self.config.save(path) {
                Ok(()) => self.saved_config = self.config.clone(),
                Err(e) => log::warn!("Could not save settings: {e:#}"),
            }
        }
    }

    fn turn_on(&mut self) {
        self.refresh_network();
        match self.config.resolve() {
            Ok(runtime) => {
                self.save_config();
                log::info!("Starting TURN server…");
                self.controller.start(runtime);
            }
            Err(e) => {
                log::warn!("Cannot start: {e}");
                self.settings_open = true;
                self.notify(NoticeKind::Error, e.message);
            }
        }
    }

    fn notify(&mut self, kind: NoticeKind, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            kind,
            until: Instant::now() + NOTICE_DURATION * if kind == NoticeKind::Error { 3 } else { 1 },
        });
    }

    fn copy(&mut self, ui: &Ui, what: &str, text: String) {
        ui.ctx().copy_text(text);
        self.notify(NoticeKind::Info, format!("Copied {what}"));
    }

    fn poll_background(&mut self) {
        if let Some(job) = &self.public_ip_job {
            match job.try_recv() {
                Ok(Ok(ip)) => {
                    self.public_ip_job = None;
                    self.config.public_ip = ip.to_string();
                    log::info!("Public IP detected: {ip}");
                    self.notify(NoticeKind::Info, format!("Public IP: {ip}"));
                }
                Ok(Err(e)) => {
                    self.public_ip_job = None;
                    log::warn!("{e}");
                    self.notify(NoticeKind::Error, "Could not detect the public IP");
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.public_ip_job = None,
            }
        }

        if logging::generation() != self.logs_generation {
            let (generation, lines) = logging::snapshot();
            self.logs_generation = generation;
            self.logs = lines;
        }

        if self
            .notice
            .as_ref()
            .is_some_and(|n| Instant::now() >= n.until)
        {
            self.notice = None;
        }
    }

    // ----------------------------------------------------------------- header

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(APP_NAME).size(20.0).strong());
            ui.label(RichText::new(format!("v{VERSION}")).weak().small());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(notice) = &self.notice {
                    let color = match notice.kind {
                        NoticeKind::Info => GREEN,
                        NoticeKind::Error => RED,
                    };
                    ui.label(RichText::new(&notice.text).color(color).strong());
                } else {
                    ui.label(RichText::new("WebRTC TURN server").weak());
                }
            });
        });
    }

    // ------------------------------------------------------------ power area

    fn power(&mut self, ui: &mut Ui, status: &Status) {
        ui.add_space(12.0);
        let (label, color, enabled) = match status {
            Status::Stopped | Status::Failed(_) => ("Turn ON", GREEN, true),
            Status::Running { .. } => ("Turn OFF", RED, true),
            Status::Starting => ("Starting…", GREY, false),
            Status::Stopping => ("Stopping…", GREY, false),
        };

        ui.vertical_centered(|ui| {
            let button = Button::new(
                RichText::new(label)
                    .size(24.0)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(color)
            .min_size(Vec2::new(250.0, 68.0))
            .corner_radius(CornerRadius::same(34));
            let response = ui
                .add_enabled(enabled, button)
                .on_hover_text(if status.is_running() {
                    "Stop the TURN server"
                } else {
                    "Start the TURN server with the settings below"
                });
            if response.clicked() {
                if status.is_running() {
                    self.controller.stop();
                } else {
                    self.turn_on();
                }
            }
        });

        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            let (dot, text) = match status {
                Status::Stopped => (GREY, "TURN server is off".to_owned()),
                Status::Starting => (AMBER, "Starting…".to_owned()),
                Status::Stopping => (AMBER, "Stopping…".to_owned()),
                Status::Failed(_) => (RED, "Could not start".to_owned()),
                Status::Running { since, stats, .. } => {
                    let s = stats.get();
                    (
                        GREEN,
                        format!(
                            "Online · {} · {} active session{} · {} relayed",
                            format_duration(since.elapsed()),
                            s.active_allocations,
                            if s.active_allocations == 1 { "" } else { "s" },
                            format_bytes(s.relayed_bytes)
                        ),
                    )
                }
            };
            ui.horizontal(|ui| {
                // Center the dot + text pair.
                let text_width = ui.fonts_mut(|f| {
                    f.layout_no_wrap(
                        text.clone(),
                        TextStyle::Body.resolve(ui.style()),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                });
                let total = 14.0 + text_width;
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                status_dot(ui, dot);
                ui.label(text);
            });
            if let Status::Failed(message) = status {
                ui.label(RichText::new(message).color(RED));
            }
        });
        ui.add_space(12.0);
    }

    // -------------------------------------------------------- connection card

    fn connection(&mut self, ui: &mut Ui, status: &Status) {
        let (info, live) = match status {
            Status::Running { info, .. } => (Some(Arc::clone(info)), true),
            _ => {
                let lan_ip = self.lan_ip;
                let preview = self
                    .config
                    .resolve_with(|ipv6| {
                        if ipv6 {
                            net::detect_local_ip(true)
                        } else {
                            lan_ip
                        }
                    })
                    .ok()
                    .map(|rc| Arc::new(ServerInfo::preview(&rc)));
                (preview, false)
            }
        };

        style::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Connection").strong().size(16.0));
                if !live {
                    ui.label(RichText::new("preview — server is off").weak().small());
                }
            });
            ui.add_space(4.0);

            let Some(info) = info else {
                ui.label(
                    RichText::new("Fix the settings below to see the connection details.")
                        .color(AMBER),
                );
                return;
            };

            self.info_row(ui, "TURN URL", &info.turn_url(), false);
            self.info_row(ui, "STUN URL", &info.stun_url(), false);
            self.info_row(ui, "Username", &info.username, false);
            self.info_row(ui, "Password", &info.password, true);

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Copy iceServers JSON")
                    .on_hover_text("For RTCPeerConnection({ iceServers: … })")
                    .clicked()
                {
                    self.copy(ui, "iceServers JSON", info.ice_servers_json());
                }
                if ui.button("Copy JS snippet").clicked() {
                    self.copy(ui, "JavaScript snippet", info.js_snippet());
                }
                if ui.button("Copy all").clicked() {
                    self.copy(ui, "connection details", info.summary());
                }
            });

            ui.add_space(4.0);
            let hint = if net::is_private(&info.relay_ip) || info.relay_ip.is_loopback() {
                format!(
                    "Reachable from your local network. For internet clients, forward UDP port {} \
                     (and the relay ports) on your router and set the Public IP in Settings.",
                    info.port()
                )
            } else {
                format!(
                    "Make sure UDP port {} and the relay ports are allowed by your firewall.",
                    info.port()
                )
            };
            ui.label(RichText::new(hint).weak().small());
        });
    }

    /// `label   value………………   [Show] [Copy]` with the value taking the free
    /// width. Secret values are masked until "Show" is pressed.
    fn info_row(&mut self, ui: &mut Ui, label: &str, value: &str, secret: bool) {
        const LABEL_WIDTH: f32 = 78.0;
        const BUTTON_WIDTH: f32 = 50.0;
        let height = ui.spacing().interact_size.y;
        let shown = if secret && !self.show_password {
            "•".repeat(value.chars().count().min(16))
        } else {
            value.to_owned()
        };
        ui.horizontal(|ui| {
            fixed_cell(ui, LABEL_WIDTH, height, |ui| {
                ui.label(RichText::new(label).weak());
            });
            let spacing = ui.spacing().item_spacing.x;
            let buttons = if secret { 2.0 } else { 1.0 };
            let value_width = (ui.available_width() - buttons * (BUTTON_WIDTH + spacing)).max(40.0);
            fixed_cell(ui, value_width, height, |ui| {
                let response = ui.add(
                    egui::Label::new(RichText::new(&shown).monospace())
                        .truncate()
                        .selectable(!secret),
                );
                if !secret {
                    response.on_hover_text(&shown);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Copy").clicked() {
                    self.copy(ui, &label.to_lowercase(), value.to_owned());
                }
                if secret {
                    let eye = if self.show_password { "Hide" } else { "Show" };
                    if ui.small_button(eye).clicked() {
                        self.show_password = !self.show_password;
                    }
                }
            });
        });
    }

    // --------------------------------------------------------------- settings

    fn settings(&mut self, ui: &mut Ui, status: &Status) {
        let editable = matches!(status, Status::Stopped | Status::Failed(_));
        let header = egui::CollapsingHeader::new(RichText::new("Settings").strong().size(16.0))
            .id_salt("settings")
            .open(Some(self.settings_open))
            .show(ui, |ui| {
                if !editable {
                    ui.label(RichText::new("Turn the server off to change settings.").color(AMBER));
                    ui.add_space(4.0);
                }
                ui.add_enabled_ui(editable, |ui| self.settings_form(ui));
            });
        if header.header_response.clicked() {
            self.settings_open = !self.settings_open;
        }
    }

    fn settings_form(&mut self, ui: &mut Ui) {
        let error = self.config.validate().err();
        let error_for = |field: Field| error.as_ref().is_some_and(|e| e.field == field);

        Grid::new("settings_grid")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                // Listen address
                field_label(ui, "Listen on", "Local IP address to listen on. 0.0.0.0 = all network interfaces.");
                ui.horizontal(|ui| {
                    text_field(ui, &mut self.config.listen_address, "0.0.0.0", 150.0, error_for(Field::ListenAddress));
                    ui.menu_button("Choose", |ui| {
                        if ui.button("0.0.0.0 — all IPv4 interfaces").clicked() {
                            self.config.listen_address = "0.0.0.0".into();
                            ui.close();
                        }
                        if ui.button(":: — all IPv6 interfaces").clicked() {
                            self.config.listen_address = "::".into();
                            ui.close();
                        }
                        for a in &self.addresses {
                            if ui.button(format!("{} — {}", a.ip, a.interface)).clicked() {
                                self.config.listen_address = a.ip.to_string();
                                ui.close();
                            }
                        }
                    });
                });
                ui.end_row();

                // Port
                field_label(ui, "Port", "UDP port for STUN/TURN. The standard port is 3478.");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.config.port).range(1..=65535).speed(1.0));
                    ui.label(RichText::new("UDP").weak());
                });
                ui.end_row();

                // Public IP
                field_label(
                    ui,
                    "Public IP",
                    "Address announced to clients. Empty = your LAN IP (auto-detected). \
                     Use your public IP when the server is behind a router with port forwarding.",
                );
                ui.horizontal(|ui| {
                    let hint = match self.lan_ip {
                        Some(ip) => format!("auto ({ip})"),
                        None => "auto".to_owned(),
                    };
                    text_field(ui, &mut self.config.public_ip, &hint, 150.0, error_for(Field::PublicIp));
                    ui.menu_button("Choose", |ui| {
                        if ui.button("Auto-detect (LAN IP)").clicked() {
                            self.config.public_ip.clear();
                            ui.close();
                        }
                        for a in &self.addresses {
                            if ui.button(format!("{} — {}", a.ip, a.interface)).clicked() {
                                self.config.public_ip = a.ip.to_string();
                                ui.close();
                            }
                        }
                    });
                    if self.public_ip_job.is_some() {
                        ui.spinner();
                    } else if ui
                        .button("Detect")
                        .on_hover_text("Ask public STUN servers for this network's public IP")
                        .clicked()
                    {
                        self.public_ip_job = Some(self.controller.detect_public_ip());
                    }
                });
                ui.end_row();

                // Credentials
                field_label(ui, "Username", "TURN username clients authenticate with.");
                text_field(ui, &mut self.config.username, "username", 220.0, error_for(Field::Username));
                ui.end_row();

                field_label(ui, "Password", "TURN password clients authenticate with.");
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.config.password)
                            .password(!self.show_password)
                            .desired_width(150.0)
                            .text_color_opt(error_for(Field::Password).then_some(RED)),
                    );
                    if ui.button("Generate").on_hover_text("Create a new random password").clicked() {
                        self.config.password = generate_password(GENERATED_PASSWORD_LEN);
                    }
                });
                ui.end_row();

                field_label(ui, "Realm", "Authentication realm (rarely needs changing).");
                text_field(ui, &mut self.config.realm, "yourturn", 220.0, error_for(Field::Realm));
                ui.end_row();

                // Relay ports
                field_label(
                    ui,
                    "Relay ports",
                    "UDP ports used for relayed media. Limit them to open fewer ports in a firewall.",
                );
                ui.horizontal(|ui| {
                    let mut limited = self.config.relay_port_min != 0 || self.config.relay_port_max != 0;
                    if ui.checkbox(&mut limited, "Limit to").changed() {
                        (self.config.relay_port_min, self.config.relay_port_max) =
                            if limited { DEFAULT_RELAY_RANGE } else { (0, 0) };
                    }
                    if limited {
                        ui.add(egui::DragValue::new(&mut self.config.relay_port_min).range(1..=65535));
                        ui.label("–");
                        ui.add(egui::DragValue::new(&mut self.config.relay_port_max).range(1..=65535));
                    } else {
                        ui.label(RichText::new("any port").weak());
                    }
                });
                ui.end_row();

                // Shared secret
                field_label(
                    ui,
                    "Shared secret",
                    "Optional. Also accept time-limited credentials made with this secret \
                     (TURN REST API, compatible with coturn's use-auth-secret).",
                );
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.config.shared_secret)
                            .password(!self.show_secret)
                            .hint_text("optional")
                            .desired_width(150.0)
                            .text_color_opt(error_for(Field::SharedSecret).then_some(RED)),
                    );
                    let eye = if self.show_secret { "Hide" } else { "Show" };
                    if ui.button(eye).clicked() {
                        self.show_secret = !self.show_secret;
                    }
                });
                ui.end_row();
            });

        if let Some(e) = &error {
            ui.add_space(4.0);
            ui.label(RichText::new(&e.message).color(RED));
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .button("Reset to defaults")
                .on_hover_text("Restore default settings with a new random password")
                .clicked()
            {
                self.config = Config::default();
                self.notify(NoticeKind::Info, "Defaults restored");
            }
            if ui
                .button("Refresh network")
                .on_hover_text("Re-scan network interfaces")
                .clicked()
            {
                self.refresh_network();
                self.notify(NoticeKind::Info, "Network interfaces refreshed");
            }
        });
        if let Some(path) = &self.config_path {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("Saved in {}", path.display()))
                    .weak()
                    .small(),
            );
        }
    }

    // ------------------------------------------------------------------- logs

    fn logs_panel(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Logs").strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Clear").clicked() {
                    logging::clear();
                }
                if ui.small_button("Copy").clicked() {
                    self.copy(ui, "logs", logging::text());
                }
            });
        });
        ui.separator();

        let row_height = ui.text_style_height(&TextStyle::Monospace);
        ScrollArea::vertical()
            .id_salt("logs_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show_rows(ui, row_height, self.logs.len(), |ui, range| {
                for line in &self.logs[range] {
                    let color = match line.level {
                        log::Level::Error => Some(RED),
                        log::Level::Warn => Some(AMBER),
                        log::Level::Info => None,
                        _ => Some(GREY),
                    };
                    let mut text = RichText::new(format!("{}  {}", line.time, line.message))
                        .monospace()
                        .size(12.0);
                    if let Some(c) = color {
                        text = text.color(c);
                    }
                    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend));
                }
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_background();
        let status = self.controller.status();

        egui::Panel::top("header")
            .frame(style::panel_frame(ui))
            .show(ui, |ui| self.header(ui));

        egui::Panel::bottom("logs")
            .resizable(true)
            .default_size(170.0)
            .min_size(80.0)
            .frame(style::panel_frame(ui))
            .show(ui, |ui| self.logs_panel(ui));

        egui::CentralPanel::default_margins().show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("main_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.power(ui, &status);
                    self.connection(ui, &status);
                    ui.add_space(8.0);
                    self.settings(ui, &status);
                    ui.add_space(8.0);
                });
        });

        // Keep the uptime/statistics ticking and let notices expire.
        if status.is_running() || status.is_busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        if let Some(notice) = &self.notice {
            ui.ctx()
                .request_repaint_after(notice.until.saturating_duration_since(Instant::now()));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_config();
        // `controller` is dropped right after this and stops the server.
    }
}

/// Reserves exactly `width × height` and lays `add_contents` out inside it
/// (left-aligned, clipped), so columns line up across rows.
fn fixed_cell(ui: &mut Ui, width: f32, height: f32, add_contents: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // A child Ui (unlike `scope_builder`) does not allocate space in the
    // parent again, so the parent cursor stays after the reserved rect.
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    cell.set_clip_rect(rect.intersect(ui.clip_rect()));
    add_contents(&mut cell);
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

fn field_label(ui: &mut Ui, text: &str, help: &str) {
    ui.label(text).on_hover_text(help);
}

fn text_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32, invalid: bool) {
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(width)
            .text_color_opt(invalid.then_some(RED)),
    );
}
