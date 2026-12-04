//! Desktop app built with egui/eframe.
//!
//! `App` owns the state and the actions (turn on/off, copy, settings, logs);
//! `screens` only lays things out.

mod instance;
mod screens;
mod theme;
mod tray;
mod widgets;
mod yourfile_panel;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};

use crate::config::{
    default_config_path, generate_password, Config, Field, LanPeers, User, GENERATED_PASSWORD_LEN,
};
use crate::controller::{Controller, Status};
use crate::info::ServerInfo;
use crate::logging::{self, LogLine};
use crate::net::{self, LocalAddress};
use crate::server::{format_bytes, format_duration};
use crate::yourfile::{normalize_app_url, DEFAULT_APP_URL};
use crate::{APP_NAME, VERSION};

use theme::{regular, semibold, Palette};

const ICON_PNG: &[u8] = include_bytes!("../../assets/icon-256.png");
const NOTICE_DURATION: Duration = Duration::from_millis(1800);
const DEFAULT_RELAY_RANGE: (u16, u16) = (49152, 65535);
/// How often the address preview is refreshed while the server is off. (A
/// running server follows the network by itself.)
const NETWORK_REFRESH: Duration = Duration::from_secs(5);
/// Changed settings are written to the settings file this long after the
/// last change, so that nothing is lost if the app does not get to close
/// properly.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(1500);
/// Most sessions listed on the home screen.
const MAX_SESSION_ROWS: usize = 30;

/// Opens the desktop app and blocks until it quits. If it already runs (maybe
/// hidden in the tray), its window is shown instead.
pub fn run(config_path: Option<PathBuf>) -> anyhow::Result<()> {
    logging::init(false, false);

    let config_path = config_path.or_else(default_config_path);
    let listener = match instance::claim(config_path.as_deref()) {
        instance::Claim::First(listener) => Some(listener),
        instance::Claim::AlreadyRunning => {
            eprintln!("{APP_NAME} is already running; its window has been brought up.");
            return Ok(());
        }
        instance::Claim::Unknown => None,
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("yourturn")
        .with_inner_size([440.0, 800.0])
        .with_min_inner_size([360.0, 560.0]);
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
            theme::install(&cc.egui_ctx);
            if let Some(listener) = listener {
                instance::serve(listener, cc.egui_ctx.clone());
            }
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

/// Screens of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Home,
    Settings,
    Logs,
}

/// Plain-language description of the current status.
pub(crate) struct StatusView {
    pub title: String,
    pub subtitle: String,
}

pub(crate) struct App {
    controller: Controller,
    config: Config,
    saved_config: Config,
    config_path: Option<PathBuf>,
    addresses: Vec<LocalAddress>,
    lan_ip: Option<IpAddr>,
    network_checked: Instant,
    show_password: bool,
    show_secret: bool,
    public_ip_job: Option<Receiver<Result<IpAddr, String>>>,
    notice: Option<Notice>,
    logs: Vec<LogLine>,
    logs_generation: u64,
    /// Colors for the current (system) theme.
    palette: Palette,
    page: Page,
    /// The yourfile.here panel is open.
    yourfile_open: bool,
    /// The additional user the yourfile.here link is for (`None` = the
    /// main user).
    link_user: Option<String>,
    /// QR code texture for the current yourfile.here link.
    qr_cache: Option<(String, egui::TextureHandle)>,
    /// Tray (menu bar) icon, if the desktop has a tray.
    tray: Option<tray::Tray>,
    /// Quit was chosen: let the window close even with the server on.
    quitting: bool,
    /// The settings as last seen changed, and when that was.
    edited: Option<(Config, Instant)>,
    /// The lists of peers that are always and never reachable, as typed.
    allowed_peers_text: String,
    denied_peers_text: String,
}

impl App {
    fn new(ctx: &egui::Context, config_path: Option<PathBuf>) -> anyhow::Result<Self> {
        let repaint = ctx.clone();
        logging::set_listener(move || repaint.request_repaint());

        let repaint = ctx.clone();
        let controller = Controller::new(move || repaint.request_repaint())?;

        let mut load_warning = None;
        let config = match &config_path {
            // A settings file with mistakes is repaired here: there is
            // nobody to edit it by hand before the app opens.
            Some(path) => match Config::load_or_repair(path) {
                Ok(outcome) => {
                    if let Some(w) = outcome.warning {
                        log::warn!("{w}");
                        load_warning = Some("Settings file repaired: see Logs");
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
            network_checked: Instant::now(),
            show_password: false,
            show_secret: false,
            public_ip_job: None,
            notice: None,
            logs: Vec::new(),
            logs_generation: u64::MAX,
            palette: Palette::for_theme(ctx.theme()),
            page: Page::Home,
            yourfile_open: false,
            link_user: None,
            qr_cache: None,
            tray: tray::Tray::new(ctx, ICON_PNG),
            quitting: false,
            edited: None,
            allowed_peers_text: String::new(),
            denied_peers_text: String::new(),
        };
        app.allowed_peers_text = app.config.allowed_peers.join(", ");
        app.denied_peers_text = app.config.denied_peers.join(", ");
        if let Some(warning) = load_warning {
            app.page = Page::Settings;
            app.notify(NoticeKind::Error, warning);
        }
        app.refresh_network();
        let log_dir = app.config.log_dir.trim();
        if !log_dir.is_empty() {
            match logging::set_log_dir(Some(std::path::Path::new(log_dir))) {
                Ok(()) => log::info!("Writing the log to a file per day in {log_dir}"),
                Err(e) => log::warn!("Could not write log files in {log_dir}: {e}"),
            }
        }
        log::info!("{APP_NAME} {VERSION} ready.");
        Ok(app)
    }

    // ---------------------------------------------------------------- actions

    fn refresh_network(&mut self) {
        self.addresses = net::local_addresses();
        self.lan_ip = net::detect_local_ip(false);
        self.network_checked = Instant::now();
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

    /// Writes changed settings to the file a moment after the last change.
    /// Settings that do not make sense yet (an address typed half-way)
    /// wait until they do.
    fn autosave(&mut self, ctx: &egui::Context) {
        if self.config == self.saved_config {
            self.edited = None;
            return;
        }
        let changed_at = match &self.edited {
            Some((seen, at)) if *seen == self.config => *at,
            _ => {
                let now = Instant::now();
                self.edited = Some((self.config.clone(), now));
                now
            }
        };
        let waited = changed_at.elapsed();
        if waited < AUTOSAVE_DELAY {
            ctx.request_repaint_after(AUTOSAVE_DELAY - waited);
        } else if self.config.validate().is_ok() {
            self.save_config();
        }
    }

    /// Starts or stops the server depending on its state.
    pub(crate) fn toggle_server(&mut self, status: &Status) {
        match status {
            Status::Running { .. } => self.controller.stop(),
            Status::Stopped | Status::Failed(_) => self.turn_on(),
            Status::Starting | Status::Stopping => {}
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
                self.page = Page::Settings;
                self.notify(NoticeKind::Error, e.message);
            }
        }
    }

    fn notify(&mut self, kind: NoticeKind, text: impl Into<String>) {
        let factor = if kind == NoticeKind::Error { 3 } else { 1 };
        self.notice = Some(Notice {
            text: text.into(),
            kind,
            until: Instant::now() + NOTICE_DURATION * factor,
        });
    }

    pub(crate) fn copy(&mut self, ctx: &egui::Context, what: &str, text: String) {
        ctx.copy_text(text);
        self.notify(NoticeKind::Info, format!("Copied {what}"));
    }

    fn poll_background(&mut self, status: &Status) {
        if !status.is_running() && self.network_checked.elapsed() >= NETWORK_REFRESH {
            self.refresh_network();
        }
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
            let delta = logging::since(self.logs_generation);
            if delta.reset {
                self.logs = delta.lines;
            } else {
                self.logs.extend(delta.lines);
                let excess = self.logs.len().saturating_sub(logging::MAX_LINES);
                self.logs.drain(..excess);
            }
            self.logs_generation = delta.generation;
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|n| Instant::now() >= n.until)
        {
            self.notice = None;
        }
    }

    // ------------------------------------------------------------ view models

    /// Connection info of the running server, or a preview of the settings.
    pub(crate) fn info(&self, status: &Status) -> (Option<Arc<ServerInfo>>, bool) {
        match status {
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
        }
    }

    pub(crate) fn status_view(&self, status: &Status) -> StatusView {
        let (title, subtitle) = match status {
            Status::Stopped => (
                "Server is off".to_owned(),
                "Tap the button to start".to_owned(),
            ),
            Status::Starting => ("Starting…".into(), "Opening the port".into()),
            Status::Stopping => ("Stopping…".into(), "Closing sessions".into()),
            Status::Failed(message) => ("Could not start".into(), message.clone()),
            Status::Running { info, .. } => (
                "Server is running".into(),
                format!("{} · {}", info.address(), info.transports()),
            ),
        };
        StatusView { title, subtitle }
    }

    /// Uptime, active sessions, relayed traffic.
    pub(crate) fn stat_values(&self, status: &Status) -> [String; 3] {
        match status {
            Status::Running { since, stats, .. } => {
                let s = stats.get();
                [
                    format_duration(since.elapsed()),
                    s.active_allocations.to_string(),
                    format_bytes(s.relayed_bytes),
                ]
            }
            _ => ["—".into(), "—".into(), "—".into()],
        }
    }

    /// Connection info the current settings would give (while stopped).
    fn preview_info(&self) -> Option<ServerInfo> {
        let lan_ip = self.lan_ip;
        self.config
            .resolve_with(|_| lan_ip)
            .ok()
            .map(|rc| ServerInfo::preview(&rc))
    }

    pub(crate) fn network_hint(info: &ServerInfo) -> String {
        if net::is_private(&info.relay_ip) || info.relay_ip.is_loopback() {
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
        }
    }

    // ------------------------------------------------------- shared sections

    /// The transient "Copied …" / error message, if any.
    pub(crate) fn notice_label(&self, ui: &mut Ui) {
        if let Some(notice) = &self.notice {
            let color = match notice.kind {
                NoticeKind::Info => self.palette.success,
                NoticeKind::Error => self.palette.danger,
            };
            ui.label(
                RichText::new(&notice.text)
                    .font(semibold(13.0))
                    .color(color),
            );
        }
    }

    /// TURN / STUN / username / password rows with copy buttons.
    pub(crate) fn connection_rows(&mut self, ui: &mut Ui, info: &ServerInfo, label_width: f32) {
        let p = self.palette;
        let ctx = ui.ctx().clone();
        let rows = [
            Some(("TURN URL", info.turn_url())),
            info.turn_tcp_url().map(|url| ("TURN (TCP)", url)),
            info.turns_url().map(|url| ("TURN (TLS)", url)),
            Some(("STUN URL", info.stun_url())),
            Some(("Username", info.username.clone())),
        ];
        for (label, value) in rows.into_iter().flatten() {
            if widgets::kv_row(ui, &p, label, &value, None, label_width).0 {
                self.copy(&ctx, &label.to_lowercase(), value);
            }
        }
        let (copy, eye) = widgets::kv_row(
            ui,
            &p,
            "Password",
            &info.password,
            Some(self.show_password),
            label_width,
        );
        if copy {
            self.copy(&ctx, "password", info.password.clone());
        }
        if eye {
            self.show_password = !self.show_password;
        }
    }

    /// The other networks a running server is reachable on, if any.
    pub(crate) fn other_networks(&self, ui: &mut Ui, info: &ServerInfo) {
        if info.extra_ips.is_empty() {
            return;
        }
        let ips: Vec<String> = info.extra_ips.iter().map(ToString::to_string).collect();
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "Also on {}: each device is served on the network it is on.",
                ips.join(", ")
            ))
            .font(regular(12.0))
            .color(self.palette.muted),
        );
    }

    /// The devices using the relay right now, each with a way to end its
    /// session.
    pub(crate) fn sessions_card(&mut self, ui: &mut Ui, status: &Status) {
        let Status::Running { stats, .. } = status else {
            return;
        };
        let p = self.palette;
        let sessions = stats.sessions();
        let mut disconnect = None;
        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "Sessions");
            ui.add_space(4.0);
            if sessions.is_empty() {
                ui.label(
                    RichText::new("No device is using the relay right now.")
                        .font(regular(13.0))
                        .color(p.muted),
                );
                return;
            }
            for (i, s) in sessions.iter().take(MAX_SESSION_ROWS).enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    let text_width = (ui.available_width() - 104.0).max(80.0);
                    ui.allocate_ui(egui::vec2(text_width, 38.0), |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            let who =
                                format!("{} · {}", logging::printable(&s.user), s.client.ip());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(who).font(semibold(13.0)).color(p.text),
                                )
                                .truncate(),
                            );
                            let detail = format!(
                                "{} · {} · sent {} · received {}",
                                s.transport.as_str(),
                                format_duration(Duration::from_secs(s.seconds)),
                                format_bytes(s.sent),
                                format_bytes(s.received)
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(detail).font(regular(12.0)).color(p.muted),
                                )
                                .truncate(),
                            );
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Disconnect")
                            .on_hover_text(
                                "End this session. The device can connect again; to keep it \
                                 out, remove its user or change the password.",
                            )
                            .clicked()
                        {
                            disconnect = Some(s.id);
                        }
                    });
                });
            }
            if sessions.len() > MAX_SESSION_ROWS {
                ui.label(
                    RichText::new(format!("and {} more", sessions.len() - MAX_SESSION_ROWS))
                        .font(regular(12.0))
                        .color(p.muted),
                );
            }
        });
        if let Some(id) = disconnect {
            if stats.disconnect(id) {
                self.notify(NoticeKind::Info, "Session ended");
            }
        }
    }

    /// The additional users: a name and a password each.
    fn users_editor(&mut self, ui: &mut Ui) {
        let p = self.palette;
        field_label(
            ui,
            &p,
            "More users (optional)",
            "Give each device or person a name and a password of their own. \
             Removing one takes the relay away from that device only.",
        );
        let show = self.show_password;
        let mut remove = None;
        for (i, user) in self.config.users.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut user.name)
                        .hint_text("name")
                        .desired_width(108.0)
                        .margin(egui::vec2(8.0, 6.0)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.add(
                        TextEdit::singleline(&mut user.password)
                            .password(!show)
                            .hint_text("password")
                            .desired_width(ui.available_width())
                            .margin(egui::vec2(8.0, 6.0)),
                    );
                });
            });
        }
        if let Some(i) = remove {
            self.config.users.remove(i);
        }
        if ui
            .button("Add user")
            .on_hover_text("A new user with a random password")
            .clicked()
        {
            let name = (self.config.users.len() + 1..)
                .map(|n| format!("device{n}"))
                .find(|name| self.config.users.iter().all(|u| u.name.trim() != name))
                .unwrap_or_default();
            self.config.users.push(User {
                name,
                password: generate_password(GENERATED_PASSWORD_LEN),
            });
        }
    }

    /// All settings, grouped into cards. Disabled while the server runs.
    pub(crate) fn settings_form(&mut self, ui: &mut Ui, status: &Status) {
        let p = self.palette;
        let editable = matches!(status, Status::Stopped | Status::Failed(_));
        if !editable {
            widgets::card_with(ui, &p, p.accent_soft, 12, |ui| {
                ui.label(
                    RichText::new("Turn the server off to change settings.")
                        .font(semibold(13.0))
                        .color(p.accent),
                );
            });
            ui.add_space(10.0);
        }
        ui.add_enabled_ui(editable, |ui| self.settings_fields(ui));
    }

    fn settings_fields(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let error = self.config.validate().err();
        let invalid = |field: Field| error.as_ref().is_some_and(|e| e.field == field);

        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "Network");
            ui.add_space(4.0);

            field_label(
                ui,
                &p,
                "Listen on",
                "Local IP address to listen on. 0.0.0.0 = all network interfaces.",
            );
            field_row(ui, |ui| {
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
                        if ui.button(address_label(a)).clicked() {
                            self.config.listen_address = a.ip.to_string();
                            ui.close();
                        }
                    }
                });
                text_field(
                    ui,
                    &p,
                    &mut self.config.listen_address,
                    "0.0.0.0",
                    invalid(Field::ListenAddress),
                );
            });

            field_label(
                ui,
                &p,
                "Port",
                "Port for STUN/TURN over UDP (and TCP). The standard port is 3478.",
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut self.config.port)
                        .range(1..=65535)
                        .speed(1.0),
                );
                ui.checkbox(&mut self.config.tcp, "Also over TCP")
                    .on_hover_text(
                        "Accept TURN over TCP on the same port, for networks that block UDP.",
                    );
            });

            field_label(
                ui,
                &p,
                "Public IP",
                "Address announced to clients. Empty = your LAN IP (auto-detected). \
                 Use your public IP when the server is behind a router with port forwarding.",
            );
            field_row(ui, |ui| {
                if self.public_ip_job.is_some() {
                    ui.spinner();
                } else if ui
                    .button("Detect")
                    .on_hover_text("Ask public STUN servers for this network's public IP")
                    .clicked()
                {
                    self.public_ip_job = Some(self.controller.detect_public_ip());
                }
                ui.menu_button("Choose", |ui| {
                    if ui.button("Auto-detect (LAN IP)").clicked() {
                        self.config.public_ip.clear();
                        ui.close();
                    }
                    for a in &self.addresses {
                        if ui.button(address_label(a)).clicked() {
                            self.config.public_ip = a.ip.to_string();
                            ui.close();
                        }
                    }
                });
                let hint = match self.lan_ip {
                    Some(ip) => format!("auto ({ip})"),
                    None => "auto".to_owned(),
                };
                text_field(
                    ui,
                    &p,
                    &mut self.config.public_ip,
                    &hint,
                    invalid(Field::PublicIp),
                );
            });

            field_label(
                ui,
                &p,
                "Relay ports",
                "UDP ports used for relayed media. Limit them to open fewer ports in a firewall.",
            );
            ui.horizontal(|ui| {
                let mut limited =
                    self.config.relay_port_min != 0 || self.config.relay_port_max != 0;
                if ui.checkbox(&mut limited, "Limit to").changed() {
                    (self.config.relay_port_min, self.config.relay_port_max) =
                        if limited { DEFAULT_RELAY_RANGE } else { (0, 0) };
                }
                if limited {
                    ui.add(egui::DragValue::new(&mut self.config.relay_port_min).range(1..=65535));
                    ui.label("–");
                    ui.add(egui::DragValue::new(&mut self.config.relay_port_max).range(1..=65535));
                } else {
                    ui.label(RichText::new("any port").color(p.muted));
                }
            });
            field_label(
                ui,
                &p,
                "Reach devices on a local network",
                "Whether devices that use the relay may reach addresses on a local network \
                 through it.",
            );
            ui.horizontal_wrapped(|ui| {
                for choice in LanPeers::ALL {
                    ui.radio_value(&mut self.config.lan_peers, choice, choice.label());
                }
            });
            ui.label(
                RichText::new(self.config.lan_peers.description())
                    .font(regular(12.0))
                    .color(p.muted),
            );

            for (label, help, hint, text, list) in [
                (
                    "Always reachable (optional)",
                    "Addresses devices may always reach through the relay, whatever is chosen \
                     above. An IP address or a network, with ports if you like; separate \
                     several with commas. Example: 192.168.7.0/24, 203.0.113.9:10000-20000",
                    "e.g. 192.168.7.0/24, 203.0.113.9:10000-20000",
                    &mut self.allowed_peers_text,
                    &mut self.config.allowed_peers,
                ),
                (
                    "Never reachable (optional)",
                    "Addresses devices may never reach through the relay. Same form as above.",
                    "e.g. 198.51.100.0/24",
                    &mut self.denied_peers_text,
                    &mut self.config.denied_peers,
                ),
            ] {
                *list = split_list(text);
                let problem = net::parse_peer_ranges(list).err();
                field_label(ui, &p, label, help);
                text_field(ui, &p, text, hint, problem.is_some());
                if let Some(problem) = problem {
                    ui.label(RichText::new(problem).font(regular(12.0)).color(p.danger));
                }
            }

            // Behind a router, random relay ports can't be forwarded.
            if let Some(hint) = self
                .preview_info()
                .and_then(|i| i.port_forwarding_hint(&self.addresses))
            {
                ui.add_space(4.0);
                ui.label(RichText::new(hint).font(regular(12.0)).color(p.warning));
            }
        });

        ui.add_space(12.0);
        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "TURN over TLS (optional)");
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "For networks that only let HTTPS through. Needs a certificate for your \
                     domain, e.g. from Let's Encrypt: browsers refuse self-signed ones.",
                )
                .font(regular(12.0))
                .color(p.muted),
            );

            field_label(
                ui,
                &p,
                "Certificate file (PEM)",
                "Certificate chain, e.g. fullchain.pem.",
            );
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.tls_cert,
                    "/path/to/fullchain.pem",
                    invalid(Field::Tls),
                );
            });
            field_label(
                ui,
                &p,
                "Private key file (PEM)",
                "The certificate's key, e.g. privkey.pem.",
            );
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.tls_key,
                    "/path/to/privkey.pem",
                    invalid(Field::Tls),
                );
            });
            field_label(
                ui,
                &p,
                "Domain",
                "Name in the turns: URL; it must match the certificate. Empty = the relay IP.",
            );
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.domain,
                    "turn.example.com",
                    invalid(Field::Domain),
                );
            });
            field_label(
                ui,
                &p,
                "TLS port",
                "TCP port for TURN over TLS. Standard: 5349; 443 passes most firewalls.",
            );
            ui.add(
                egui::DragValue::new(&mut self.config.tls_port)
                    .range(1..=65535)
                    .speed(1.0),
            );
        });

        ui.add_space(12.0);
        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "Authentication");
            ui.add_space(4.0);

            field_label(
                ui,
                &p,
                "Username",
                "TURN username clients authenticate with.",
            );
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.username,
                    "username",
                    invalid(Field::Username),
                );
            });

            field_label(
                ui,
                &p,
                "Password",
                "TURN password clients authenticate with.",
            );
            field_row(ui, |ui| {
                if ui
                    .button("Generate")
                    .on_hover_text("Create a new random password")
                    .clicked()
                {
                    self.config.password = generate_password(GENERATED_PASSWORD_LEN);
                }
                let eye = if self.show_password { "Hide" } else { "Show" };
                if ui.button(eye).clicked() {
                    self.show_password = !self.show_password;
                }
                ui.add(
                    TextEdit::singleline(&mut self.config.password)
                        .password(!self.show_password)
                        .desired_width(ui.available_width())
                        .margin(egui::vec2(8.0, 6.0))
                        .text_color_opt(invalid(Field::Password).then_some(p.danger)),
                );
            });

            self.users_editor(ui);

            field_label(
                ui,
                &p,
                "Realm",
                "Authentication realm (rarely needs changing).",
            );
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.realm,
                    "yourturn",
                    invalid(Field::Realm),
                );
            });

            field_label(
                ui,
                &p,
                "Shared secret (optional)",
                "Also accept time-limited credentials made with this secret \
                 (TURN REST API, compatible with coturn's use-auth-secret).",
            );
            field_row(ui, |ui| {
                let eye = if self.show_secret { "Hide" } else { "Show" };
                if ui.button(eye).clicked() {
                    self.show_secret = !self.show_secret;
                }
                ui.add(
                    TextEdit::singleline(&mut self.config.shared_secret)
                        .password(!self.show_secret)
                        .hint_text("disabled")
                        .desired_width(ui.available_width())
                        .margin(egui::vec2(8.0, 6.0))
                        .text_color_opt(invalid(Field::SharedSecret).then_some(p.danger)),
                );
            });
        });

        ui.add_space(12.0);
        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "This app");
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.config.background,
                "Keep the server running when the window is closed",
            )
            .on_hover_text(if cfg!(any(windows, target_os = "macos")) {
                "The window goes to the tray; open it or quit from the tray icon."
            } else {
                "The window is minimized; turn the server off to quit."
            });
        });

        ui.add_space(12.0);
        widgets::card(ui, &p, |ui| {
            widgets::section_title(ui, &p, "yourfile.here");
            ui.add_space(4.0);
            field_label(
                ui,
                &p,
                "App address",
                "Used in yourfile.here setup links. Change it only for a self-hosted copy.",
            );
            let bad_url = normalize_app_url(&self.config.yourfile_url).is_err();
            field_row(ui, |ui| {
                text_field(
                    ui,
                    &p,
                    &mut self.config.yourfile_url,
                    DEFAULT_APP_URL,
                    bad_url,
                );
            });
            if bad_url {
                ui.label(
                    RichText::new("Use an address that starts with https://")
                        .font(regular(12.0))
                        .color(p.danger),
                );
            }
        });

        if let Some(e) = &error {
            ui.add_space(8.0);
            ui.label(RichText::new(&e.message).color(p.danger));
        }

        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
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
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Saved automatically in {}", path.display()))
                    .font(regular(12.0))
                    .color(p.muted),
            );
        }
    }

    /// The log lines, newest at the bottom, wrapped to the width.
    pub(crate) fn logs_view(&mut self, ui: &mut Ui, height: f32) {
        let p = self.palette;
        ScrollArea::vertical()
            .id_salt("logs")
            .max_height(height)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for line in &self.logs {
                    let color = match line.level {
                        log::Level::Error => p.danger,
                        log::Level::Warn => p.warning,
                        log::Level::Info => p.text,
                        _ => p.muted,
                    };
                    let mut job = egui::text::LayoutJob::default();
                    let mono = egui::FontId::monospace(12.0);
                    job.append(
                        &line.time,
                        0.0,
                        egui::TextFormat::simple(mono.clone(), p.muted),
                    );
                    job.append(&line.message, 10.0, egui::TextFormat::simple(mono, color));
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                }
            });
    }

    pub(crate) fn logs_actions(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if widgets::icon_button(ui, &p, widgets::Icon::Copy, "Copy all logs").clicked() {
            self.copy(ui.ctx(), "logs", logging::text());
        }
        if ui.small_button("Clear").clicked() {
            logging::clear();
        }
    }
}

/// Brings the window back (from the tray, minimized or behind others).
pub(crate) fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

impl App {
    /// Tray clicks, and closing the window while the server runs. Runs also
    /// while the window is hidden.
    fn handle_tray_and_close(&mut self, ctx: &egui::Context) {
        let status = self.controller.status();
        if let Some(tray) = &mut self.tray {
            tray.show_running(status.is_running() || status.is_busy());
            for action in tray.actions() {
                match action {
                    tray::TrayAction::Show => show_window(ctx),
                    tray::TrayAction::Toggle => self.toggle_server(&status),
                    tray::TrayAction::Quit => {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }

        let close_requested = ctx.input(|i| i.viewport().close_requested());
        let server_on = status.is_running() || status.is_busy();
        if close_requested && !self.quitting && server_on && self.config.background {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Windows and macOS always show tray icons. Linux desktops may
            // not, so there the window is minimized and stays reachable.
            if self.tray.is_some() && cfg!(any(windows, target_os = "macos")) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                log::info!(
                    "The window is closed; the server keeps running. Use the tray icon to open \
                     {APP_NAME} again or to quit."
                );
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                self.notify(
                    NoticeKind::Info,
                    "Still running. Turn the server off to quit.",
                );
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_tray_and_close(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let status = self.controller.status();
        self.poll_background(&status);
        self.palette = Palette::for_theme(ui.ctx().theme());

        screens::show(self, ui, &status);
        yourfile_panel::show(self, ui.ctx(), &status);
        self.autosave(ui.ctx());

        if status.is_running() || status.is_busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        } else {
            // Keeps the address preview current.
            ui.ctx().request_repaint_after(NETWORK_REFRESH);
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

/// The entries of a list typed with commas (or spaces, or lines) between
/// them.
fn split_list(text: &str) -> Vec<String> {
    text.split([',', ';', '\n'])
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect()
}

/// `192.168.1.5 — wlan0`, with a note for VPN and virtual interfaces.
fn address_label(a: &LocalAddress) -> String {
    let note = if a.is_virtual { " (VPN/virtual)" } else { "" };
    format!("{} — {}{note}", a.ip, a.interface)
}

fn field_label(ui: &mut Ui, p: &Palette, text: &str, help: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).font(regular(12.5)).color(p.muted))
        .on_hover_text(help);
}

/// A row whose last widget fills the remaining width. Widgets are added
/// right to left: buttons first, then the text field.
fn field_row(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 32.0),
        egui::Layout::right_to_left(egui::Align::Center),
        add_contents,
    );
}

fn text_field(ui: &mut Ui, p: &Palette, value: &mut String, hint: &str, invalid: bool) {
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(ui.available_width())
            .margin(egui::vec2(8.0, 6.0))
            .text_color_opt(invalid.then_some(p.danger)),
    );
}
