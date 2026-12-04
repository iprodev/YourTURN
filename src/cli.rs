//! Command-line interface.

use std::io::{self, IsTerminal as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context as _};
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::config::{default_config_path, Config, LanPeers, RuntimeConfig, User};
use crate::controller::{NetworkFollower, NETWORK_CHECK_INTERVAL};
use crate::info::ServerInfo;
use crate::net::AddressBook;
use crate::server::{format_bytes, format_duration, TurnServer};
use crate::yourfile::{self, RelayMode};
use crate::{api, auth, logging, net, APP_NAME, VERSION};

/// How often a server started with `--public-ip public` asks for its
/// public address again: home connections get a new one now and then.
const PUBLIC_IP_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Set while a server runs in this process.
static SERVING: AtomicBool = AtomicBool::new(false);

/// Writes a line to standard output. When nobody reads it any more
/// (`yourturn info | head`), a command has nothing left to do and ends
/// quietly; a running server carries on.
fn out(args: std::fmt::Arguments<'_>) {
    let mut stdout = io::stdout().lock();
    if writeln!(stdout, "{args}").is_err() && !SERVING.load(Ordering::Relaxed) {
        std::process::exit(0);
    }
}

macro_rules! outln {
    () => { out(format_args!("")) };
    ($($arg:tt)*) => { out(format_args!($($arg)*)) };
}

/// Like `eprintln!`, but a closed standard error stops nothing.
macro_rules! errln {
    () => { let _ = writeln!(io::stderr()); };
    ($($arg:tt)*) => { let _ = writeln!(io::stderr(), $($arg)*); };
}

const EXAMPLES: &str = "\
Examples:
  yourturn                           Open the desktop app
  yourturn start                     Run the server with the saved settings
  yourturn start -p 3479 -u alice -P secret
  yourturn start --public-ip public  Announce the public IP (server behind NAT/cloud)
  yourturn info --format json        Print the iceServers JSON
  yourturn info --format yourfile --qr
                                     Link + QR code that sets up yourfile.here
  yourturn start --tls-cert fullchain.pem --tls-key privkey.pem --domain turn.example.com
                                     Also offer TURN over TLS (turns:) on port 5349
  yourturn credentials --secret S --ttl 12h --user bob
  yourturn start --user phone:pw1 --user laptop:pw2
                                     A password of its own for each device
  yourturn start --api 127.0.0.1:3480
                                     Turn on the local API (sessions, /metrics)
  yourturn start --deny-peer 198.51.100.0/24 --allow-peer 203.0.113.9:10000-20000
                                     Addresses sessions may never / always reach
  yourturn sessions                  Who is using the running server
  yourturn disconnect 3              End session number 3

Every server option can also be set with an environment variable,
e.g. YOURTURN_PORT=3479 or YOURTURN_PASSWORD=secret.";

#[derive(Parser, Debug)]
#[command(
    name = "yourturn",
    version,
    about = "YourTURN — a standalone WebRTC TURN/STUN server.\n\
             Run without a command to open the desktop app.",
    after_help = EXAMPLES
)]
pub struct Cli {
    /// Settings file to use [default: the same file the desktop app uses]
    #[arg(long, global = true, value_name = "FILE", env = "YOURTURN_CONFIG")]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Open the desktop app (the default when no command is given)
    Gui,
    /// Run the TURN server in this terminal until Ctrl+C
    #[command(visible_alias = "run")]
    Start(StartArgs),
    /// Print the connection info for the current settings without starting
    Info(InfoArgs),
    /// List this computer's network addresses
    #[command(visible_alias = "ips")]
    Interfaces,
    /// Find the public IP address of this network using public STUN servers
    PublicIp,
    /// Show the settings file location and its contents, or reset it
    Config(ConfigArgs),
    /// Create time-limited credentials from a shared secret (TURN REST API)
    Credentials(CredentialArgs),
    /// List the relay sessions of the running server (needs its API: --api)
    Sessions(SessionsArgs),
    /// End a relay session of the running server (needs its API: --api)
    Disconnect(DisconnectArgs),
}

/// Options that override the saved settings for one run.
#[derive(Args, Debug, Default, Clone)]
pub struct Overrides {
    /// IP address to listen on (0.0.0.0 = all IPv4 interfaces, :: = all IPv6)
    #[arg(short = 'l', long, value_name = "IP", env = "YOURTURN_LISTEN")]
    pub listen: Option<String>,

    /// UDP port to listen on [saved default: 3478]
    #[arg(short, long, env = "YOURTURN_PORT")]
    pub port: Option<u16>,

    /// IP address announced to clients: an IP, "auto" (LAN IP) or "public" (detect via STUN)
    #[arg(long, value_name = "IP|auto|public", env = "YOURTURN_PUBLIC_IP")]
    pub public_ip: Option<String>,

    /// TURN username
    #[arg(short, long, env = "YOURTURN_USERNAME")]
    pub username: Option<String>,

    /// TURN password
    #[arg(short = 'P', long, env = "YOURTURN_PASSWORD", hide_env_values = true)]
    pub password: Option<String>,

    /// Authentication realm
    #[arg(long, env = "YOURTURN_REALM")]
    pub realm: Option<String>,

    /// UDP port range for relayed traffic, e.g. 49152-65535 ("any" = no limit)
    #[arg(long, value_name = "MIN-MAX|any", env = "YOURTURN_RELAY_PORTS")]
    pub relay_ports: Option<String>,

    /// Shared secret that also accepts time-limited credentials ("none" disables)
    #[arg(long, env = "YOURTURN_SECRET", hide_env_values = true)]
    pub secret: Option<String>,

    /// Also accept TURN over TCP on the same port [saved default: on]
    #[arg(long, value_name = "on|off", env = "YOURTURN_TCP", value_parser = parse_on_off)]
    pub tcp: Option<bool>,

    /// Certificate (chain) PEM file: turns on TURN over TLS ("none" turns it off)
    #[arg(long, value_name = "FILE", env = "YOURTURN_TLS_CERT")]
    pub tls_cert: Option<String>,

    /// Private key PEM file for TURN over TLS
    #[arg(long, value_name = "FILE", env = "YOURTURN_TLS_KEY")]
    pub tls_key: Option<String>,

    /// TCP port for TURN over TLS [saved default: 5349]
    #[arg(long, value_name = "PORT", env = "YOURTURN_TLS_PORT")]
    pub tls_port: Option<u16>,

    /// Domain for turns: URLs; must match the certificate ("none" = relay IP)
    #[arg(long, value_name = "NAME", env = "YOURTURN_DOMAIN")]
    pub domain: Option<String>,

    /// One more user with a password of its own; repeat for several. Replaces
    /// the saved list ("none" empties it)
    #[arg(
        long = "user",
        value_name = "NAME:PASSWORD",
        env = "YOURTURN_USERS",
        value_delimiter = ',',
        hide_env_values = true
    )]
    pub users: Vec<String>,

    /// May sessions relay to local-network addresses? auto = only when the
    /// relay address itself is a local one [saved default: auto]
    #[arg(
        long,
        value_enum,
        hide_possible_values = true,
        value_name = "auto|allow|deny",
        env = "YOURTURN_LAN_PEERS"
    )]
    pub lan_peers: Option<LanPeers>,

    /// Address of the local API: sessions, disconnect, Prometheus /metrics
    /// ("off" turns it off)
    #[arg(long, value_name = "IP:PORT|off", env = "YOURTURN_API")]
    pub api: Option<String>,

    /// Token for the API; required unless it listens on 127.0.0.1
    #[arg(
        long,
        value_name = "TOKEN",
        env = "YOURTURN_API_TOKEN",
        hide_env_values = true
    )]
    pub api_token: Option<String>,

    /// Also write the log to a file per day in this directory ("none" = off)
    #[arg(long, value_name = "DIR", env = "YOURTURN_LOG_DIR")]
    pub log_dir: Option<String>,

    /// Peer addresses sessions may always reach, whatever the other rules
    /// say: an IP or network, optionally with ports (192.168.7.0/24,
    /// 203.0.113.9:10000-20000). Repeat for several; replaces the saved
    /// list ("none" empties it)
    #[arg(
        long = "allow-peer",
        value_name = "RANGE",
        env = "YOURTURN_ALLOWED_PEERS",
        value_delimiter = ','
    )]
    pub allowed_peers: Vec<String>,

    /// Peer addresses sessions may never reach. Repeat for several;
    /// replaces the saved list ("none" empties it)
    #[arg(
        long = "deny-peer",
        value_name = "RANGE",
        env = "YOURTURN_DENIED_PEERS",
        value_delimiter = ','
    )]
    pub denied_peers: Vec<String>,

    /// Most relay sessions at a time (0 = automatic) [saved default: 0]
    #[arg(long, value_name = "N", env = "YOURTURN_MAX_SESSIONS")]
    pub max_sessions: Option<u32>,

    /// Most relay sessions of one client address (0 = no limit) [saved default: 256]
    #[arg(long, value_name = "N", env = "YOURTURN_MAX_SESSIONS_PER_IP")]
    pub max_sessions_per_ip: Option<u32>,

    /// Most relay sessions of one user (0 = no limit) [saved default: 0]
    #[arg(long, value_name = "N", env = "YOURTURN_MAX_SESSIONS_PER_USER")]
    pub max_sessions_per_user: Option<u32>,

    /// Failed logins per minute after which an address is ignored for a
    /// while (0 = no limit) [saved default: 30]
    #[arg(long, value_name = "N", env = "YOURTURN_MAX_FAILED_LOGINS")]
    pub max_failed_logins: Option<u32>,
}

/// `on`/`off` (also `yes`/`no`, `true`/`false`, `1`/`0`).
fn parse_on_off(text: &str) -> Result<bool, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" | "1" => Ok(true),
        "off" | "no" | "false" | "0" => Ok(false),
        other => Err(format!("expected on or off, not \"{other}\"")),
    }
}

#[derive(Args, Debug, Default)]
pub struct StartArgs {
    #[command(flatten)]
    pub overrides: Overrides,

    /// Save these options to the settings file
    #[arg(long)]
    pub save: bool,

    /// Show detailed protocol logs
    #[arg(short, long)]
    pub verbose: bool,

    /// Print the password and the ready-made settings even when the output
    /// is not a terminal. They then end up wherever the output is kept (the
    /// journal of a service, `docker logs`)
    #[arg(long)]
    pub show_password: bool,
}

#[derive(Args, Debug)]
pub struct InfoArgs {
    #[command(flatten)]
    pub overrides: Overrides,

    /// Output format
    #[arg(short, long, value_enum, default_value_t = InfoFormat::Text)]
    pub format: InfoFormat,

    /// How yourfile.here uses the relay (with --format yourfile) [default: the saved choice]
    #[arg(long, value_enum)]
    pub mode: Option<RelayMode>,

    /// Address of a self-hosted yourfile.here (with --format yourfile) [default: https://yourfile.here]
    #[arg(long, value_name = "URL")]
    pub app_url: Option<String>,

    /// Also print the link as a QR code (with --format yourfile)
    #[arg(long)]
    pub qr: bool,

    /// Show the details for this user instead of the main one
    #[arg(long = "for", value_name = "USER")]
    pub for_user: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum InfoFormat {
    /// Human-readable summary plus the iceServers JSON
    Text,
    /// Only the iceServers JSON array
    Json,
    /// A JavaScript RTCPeerConnection snippet
    Js,
    /// Only the TURN and STUN URLs
    Urls,
    /// A link that sets up yourfile.here to use this relay
    Yourfile,
}

#[derive(Args, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
}

#[derive(Subcommand, Debug, Clone, Copy)]
pub enum ConfigAction {
    /// Print the path and contents (default)
    Show,
    /// Print only the path
    Path,
    /// Restore defaults (generates a new password)
    Reset,
}

#[derive(Args, Debug)]
pub struct CredentialArgs {
    /// Shared secret [default: the one in the settings file]
    #[arg(long, env = "YOURTURN_SECRET", hide_env_values = true)]
    pub secret: Option<String>,

    /// How long the credentials stay valid, e.g. 30m, 12h, 7d or seconds
    #[arg(long, default_value = "24h", value_parser = parse_ttl)]
    pub ttl: Duration,

    /// Optional user id appended to the username ("<expiry>:<user>")
    #[arg(long)]
    pub user: Option<String>,

    /// Print the result as JSON
    #[arg(long)]
    pub json: bool,
}

/// Where the API of the running server is.
#[derive(Args, Debug, Default)]
pub struct ApiArgs {
    /// Address of the server's API [default: api_listen in the settings file]
    #[arg(long, value_name = "IP:PORT", env = "YOURTURN_API")]
    pub api: Option<String>,

    /// API token [default: api_token in the settings file]
    #[arg(
        long,
        value_name = "TOKEN",
        env = "YOURTURN_API_TOKEN",
        hide_env_values = true
    )]
    pub api_token: Option<String>,
}

#[derive(Args, Debug)]
pub struct SessionsArgs {
    #[command(flatten)]
    pub api: ApiArgs,

    /// Print the sessions as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DisconnectArgs {
    /// Number of the session, as shown by `yourturn sessions`
    pub id: u64,

    #[command(flatten)]
    pub api: ApiArgs,
}

/// Runs a CLI command. `config_path` comes from `--config`.
pub fn run(command: Command, config_path: Option<PathBuf>) -> ExitCode {
    let verbose = matches!(&command, Command::Start(a) if a.verbose);
    logging::init(true, verbose);

    let result = match command {
        Command::Gui => Err(anyhow!("the GUI is started by the app entry point")),
        Command::Start(args) => with_runtime(start(config_path, args)),
        Command::Info(args) => with_runtime(info(config_path, args)),
        Command::Interfaces => interfaces(),
        Command::PublicIp => with_runtime(public_ip()),
        Command::Config(args) => config_cmd(config_path, args.action.unwrap_or(ConfigAction::Show)),
        Command::Credentials(args) => credentials(config_path, args),
        Command::Sessions(args) => with_runtime(sessions(config_path, args)),
        Command::Disconnect(args) => with_runtime(disconnect(config_path, args)),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = io::stdout().flush();
            errln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn with_runtime(fut: impl std::future::Future<Output = anyhow::Result<()>>) -> anyhow::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yourturn-worker")
        .enable_all()
        .build()
        .context("could not start the async runtime")?
        .block_on(fut)
}

/// Loads the settings file (creating it with defaults if needed).
fn load_config(path: Option<PathBuf>) -> anyhow::Result<(Config, Option<PathBuf>)> {
    let Some(path) = path.or_else(default_config_path) else {
        log::warn!("No settings directory available; using defaults with a random password.");
        return Ok((Config::default(), None));
    };
    let outcome = Config::load_or_create(&path)?;
    if let Some(warning) = &outcome.warning {
        log::warn!("{warning}");
    }
    if outcome.created {
        log::info!("Created settings file {}", path.display());
    }
    Ok((outcome.config, Some(path)))
}

/// What to do about the relay IP after the overrides are applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublicIpMode {
    FromConfig,
    DetectPublic,
}

impl Overrides {
    fn apply(&self, cfg: &mut Config) -> anyhow::Result<PublicIpMode> {
        if let Some(v) = &self.listen {
            cfg.listen_address = v.trim().to_owned();
        }
        if let Some(v) = self.port {
            cfg.port = v;
        }
        let mut mode = PublicIpMode::FromConfig;
        if let Some(v) = &self.public_ip {
            match v.trim().to_ascii_lowercase().as_str() {
                "" | "auto" => cfg.public_ip.clear(),
                "public" | "stun" => {
                    cfg.public_ip.clear();
                    mode = PublicIpMode::DetectPublic;
                }
                _ => cfg.public_ip = v.trim().to_owned(),
            }
        }
        if let Some(v) = &self.username {
            cfg.username = v.clone();
        }
        if let Some(v) = &self.password {
            cfg.password = v.clone();
        }
        if let Some(v) = &self.realm {
            cfg.realm = v.clone();
        }
        if let Some(v) = &self.relay_ports {
            let (min, max) = parse_port_range(v)?;
            cfg.relay_port_min = min;
            cfg.relay_port_max = max;
        }
        if let Some(v) = &self.secret {
            cfg.shared_secret = none_to_empty(v);
        }
        if let Some(v) = self.tcp {
            cfg.tcp = v;
        }
        if let Some(v) = &self.tls_cert {
            cfg.tls_cert = none_to_empty(v);
            if cfg.tls_cert.is_empty() {
                cfg.tls_key.clear();
            }
        }
        if let Some(v) = &self.tls_key {
            cfg.tls_key = none_to_empty(v);
        }
        if let Some(v) = self.tls_port {
            cfg.tls_port = v;
        }
        if let Some(v) = &self.domain {
            cfg.domain = none_to_empty(v);
        }
        if !self.users.is_empty() {
            cfg.users = self
                .users
                .iter()
                .filter(|u| !none_to_empty(u).is_empty())
                .map(|u| parse_user(u))
                .collect::<anyhow::Result<_>>()?;
        }
        if let Some(v) = self.lan_peers {
            cfg.lan_peers = v;
        }
        if let Some(v) = &self.api {
            cfg.api_listen = none_to_empty(v);
        }
        if let Some(v) = &self.api_token {
            cfg.api_token = none_to_empty(v);
        }
        if let Some(v) = &self.log_dir {
            cfg.log_dir = none_to_empty(v);
        }
        let list = |values: &[String]| -> Vec<String> {
            values
                .iter()
                .map(|v| none_to_empty(v))
                .filter(|v| !v.is_empty())
                .collect()
        };
        if !self.allowed_peers.is_empty() {
            cfg.allowed_peers = list(&self.allowed_peers);
        }
        if !self.denied_peers.is_empty() {
            cfg.denied_peers = list(&self.denied_peers);
        }
        if let Some(v) = self.max_sessions {
            cfg.max_sessions = v;
        }
        if let Some(v) = self.max_sessions_per_ip {
            cfg.max_sessions_per_ip = v;
        }
        if let Some(v) = self.max_sessions_per_user {
            cfg.max_sessions_per_user = v;
        }
        if let Some(v) = self.max_failed_logins {
            cfg.max_failed_logins = v;
        }
        Ok(mode)
    }
}

/// `NAME:PASSWORD`; the password may contain colons.
fn parse_user(text: &str) -> anyhow::Result<User> {
    match text.split_once(':') {
        Some((name, password)) if !name.trim().is_empty() && !password.is_empty() => Ok(User {
            name: name.trim().to_owned(),
            password: password.to_owned(),
        }),
        _ => bail!("a user must look like NAME:PASSWORD"),
    }
}

/// `"none"`/`"off"` mean "not set".
fn none_to_empty(value: &str) -> String {
    match value.trim() {
        "none" | "off" => String::new(),
        s => s.to_owned(),
    }
}

async fn resolve(cfg: &Config, mode: PublicIpMode) -> anyhow::Result<RuntimeConfig> {
    let mut runtime = cfg.resolve()?;
    if mode == PublicIpMode::DetectPublic {
        let ip = net::detect_public_ip(Duration::from_secs(3)).await?;
        if ip.is_ipv4() != runtime.listen_ip.is_ipv4() {
            bail!("detected public IP {ip} does not match the listen address IP version");
        }
        log::info!("Detected public IP {ip}");
        runtime.relay_ip = ip;
        runtime.relay_ip_auto = true;
        // One address for everybody: a router in between hides which
        // network a client is on.
        runtime.extra_ips.clear();
        runtime.local_nets.clear();
    }
    Ok(runtime)
}

async fn start(config_path: Option<PathBuf>, args: StartArgs) -> anyhow::Result<()> {
    let (mut cfg, path) = load_config(config_path)?;
    let mode = args.overrides.apply(&mut cfg)?;
    cfg.validate()?;
    if args.save {
        match &path {
            Some(p) => {
                cfg.save(p)?;
                log::info!("Saved settings to {}", p.display());
            }
            None => log::warn!("No settings file available; --save ignored."),
        }
    }
    let log_dir = cfg.log_dir.trim();
    if !log_dir.is_empty() {
        logging::set_log_dir(Some(Path::new(log_dir)))
            .with_context(|| format!("could not write log files in {log_dir}"))?;
        log::info!("Writing the log to a file per day in {log_dir}");
    }
    let mut runtime_cfg = resolve(&cfg, mode).await?;

    // From here on, output nobody reads is no reason to stop.
    SERVING.store(true, Ordering::Relaxed);
    let server = TurnServer::start(&runtime_cfg).await?;
    // What is printed to a terminal is read and gone. What is printed to
    // anything else is kept: the journal of a service, `docker logs`. A
    // password does not belong there.
    let secrets = args.show_password || io::stdout().is_terminal();
    print_details(&server, "TURN server is ON", secrets);

    // Auto-detected LAN addresses follow the network (another Wi-Fi, a new
    // DHCP lease); a fixed address stays as it is.
    let follow = mode == PublicIpMode::FromConfig && runtime_cfg.relay_ip_auto;
    let mut follower = NetworkFollower::default();
    let mut ticker = tokio::time::interval(NETWORK_CHECK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A detected public address is asked for again now and then.
    let follow_public = mode == PublicIpMode::DetectPublic;
    let mut public_ticker = tokio::time::interval(PUBLIC_IP_INTERVAL);
    public_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    public_ticker.reset();
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = public_ticker.tick(), if follow_public => {
                // No answer (the network is down for a moment) changes
                // nothing.
                let Ok(ip) = net::detect_public_ip(Duration::from_secs(3)).await else {
                    continue;
                };
                if ip == runtime_cfg.relay_ip || ip.is_ipv4() != runtime_cfg.listen_ip.is_ipv4() {
                    continue;
                }
                log::info!("The public IP changed from {} to {ip}", runtime_cfg.relay_ip);
                runtime_cfg.relay_ip = ip;
                if server.set_addresses(AddressBook::fixed(ip)) {
                    print_details(&server, "the public IP changed, new connection details", secrets);
                }
            }
            _ = ticker.tick(), if follow => {
                let ipv6 = runtime_cfg.listen_ip.is_ipv6();
                let detected = tokio::task::spawn_blocking(move || net::address_book(ipv6))
                    .await
                    .ok()
                    .flatten();
                let Some(book) = follower.observe(&runtime_cfg.address_book(), detected) else {
                    continue;
                };
                runtime_cfg.relay_ip = book.primary;
                runtime_cfg.extra_ips.clone_from(&book.extras);
                runtime_cfg.local_nets.clone_from(&book.locals);
                // The server keeps running and announces the new addresses.
                if server.set_addresses(book) {
                    print_details(&server, "the network changed, new connection details", secrets);
                }
            }
        }
    }
    errln!();
    log::info!("Stopping… (press Ctrl+C again to force quit)");
    tokio::select! {
        result = server.stop() => result,
        _ = tokio::signal::ctrl_c() => {
            errln!("Forced exit.");
            std::process::exit(130);
        }
    }
}

/// Prints the connection details of a running server; with `secrets`, the
/// password and the settings that contain it as well.
fn print_details(server: &TurnServer, heading: &str, secrets: bool) {
    let info = server.info();
    outln!("\n{APP_NAME} {VERSION} — {heading}\n");
    if secrets {
        outln!("{}", info.summary().trim_end());
        outln!(
            "\niceServers for RTCPeerConnection:\n{}\n",
            info.ice_servers_json()
        );
        outln!("Press Ctrl+C to stop.\n");
    } else {
        outln!("{}", info.summary_without_password().trim_end());
        outln!(
            "\nThe password is not printed, because this output is not a terminal and may be \
             kept (a service journal, docker logs).\nTo see it and the ready-made settings: \
             yourturn info   (in Docker: docker exec <container> /yourturn info)\nTo print \
             them here all the same, start with --show-password.\n"
        );
    }
    let _ = io::stdout().flush();
    if let Some(hint) = info.port_forwarding_hint(&net::local_addresses()) {
        log::warn!("{hint}");
    }
}

/// Resolves on Ctrl+C, or SIGTERM on Unix (systemd, Docker).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn info(config_path: Option<PathBuf>, args: InfoArgs) -> anyhow::Result<()> {
    if args.format != InfoFormat::Yourfile
        && (args.qr || args.mode.is_some() || args.app_url.is_some())
    {
        bail!("--qr, --mode and --app-url only apply to --format yourfile");
    }
    let (mut cfg, _) = load_config(config_path)?;
    let mode = args.overrides.apply(&mut cfg)?;
    let mut info = ServerInfo::preview(&resolve(&cfg, mode).await?);
    if let Some(name) = args.for_user.as_deref().map(str::trim) {
        if name != info.username {
            let user = cfg
                .users
                .iter()
                .find(|u| u.name.trim() == name)
                .ok_or_else(|| anyhow!("there is no user \"{name}\" in the settings"))?;
            info = info.for_user(name, &user.password);
        }
    }
    match args.format {
        InfoFormat::Text => {
            outln!("{}", info.summary());
            outln!("iceServers:\n{}", info.ice_servers_json());
            if let Some(hint) = info.port_forwarding_hint(&net::local_addresses()) {
                errln!("\nNote: {hint}");
            }
        }
        InfoFormat::Json => outln!("{}", info.ice_servers_json()),
        InfoFormat::Js => outln!("{}", info.js_snippet()),
        InfoFormat::Urls => {
            for url in info.turn_urls() {
                outln!("{url}");
            }
            outln!("{}", info.stun_url());
        }
        InfoFormat::Yourfile => {
            let mode = args.mode.unwrap_or(cfg.yourfile_mode);
            let app_url = args.app_url.as_deref().unwrap_or(&cfg.yourfile_url);
            let link = yourfile::link_for(&info, app_url, mode).map_err(|e| anyhow!("{e}"))?;
            if args.qr {
                let qr = yourfile::qr_terminal(&link, ansi_colors())
                    .ok_or_else(|| anyhow!("the link is too long for a QR code"))?;
                outln!("{qr}");
            }
            outln!("{link}");
            // Context goes to stderr so stdout stays just the link.
            errln!(
                "\nRelay address {}{} · mode: {mode}\n\
                 Anyone with this link or QR code can use your relay: it includes the password.",
                info.address(),
                if info.relay_ip_auto {
                    " (auto-detected)"
                } else {
                    ""
                },
            );
        }
    }
    Ok(())
}

/// Whether stdout is a terminal that shows ANSI colors (enabled on Windows).
fn ansi_colors() -> bool {
    if !io::stdout().is_terminal() || std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            STD_OUTPUT_HANDLE,
        };
        // SAFETY: plain Win32 console calls on our own stdout handle.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(handle, &mut mode) == 0 {
                return false;
            }
            SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

fn interfaces() -> anyhow::Result<()> {
    let list = net::local_addresses();
    if list.is_empty() {
        outln!("No network addresses found (only loopback).");
    }
    for a in &list {
        let kind = if a.is_virtual {
            "  (VPN/virtual)"
        } else if a.is_private() {
            "  (LAN)"
        } else {
            ""
        };
        outln!("  {:<40} {}{kind}", a.ip.to_string(), a.interface);
    }
    let auto = net::detect_local_ip(false)
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "none".into());
    outln!("\nAuto-detected LAN IP: {auto}");
    Ok(())
}

async fn public_ip() -> anyhow::Result<()> {
    let ip: IpAddr = net::detect_public_ip(Duration::from_secs(3)).await?;
    outln!("{ip}");
    Ok(())
}

fn config_cmd(config_path: Option<PathBuf>, action: ConfigAction) -> anyhow::Result<()> {
    let path = config_path
        .or_else(default_config_path)
        .ok_or_else(|| anyhow!("no settings directory is available on this system"))?;
    match action {
        ConfigAction::Path => outln!("{}", path.display()),
        ConfigAction::Show => {
            let (cfg, _) = load_config(Some(path.clone()))?;
            outln!("# {}\n", path.display());
            outln!("{}", cfg.to_toml());
        }
        ConfigAction::Reset => {
            let cfg = Config::default();
            cfg.save(&path)?;
            outln!("Settings reset to defaults in {}", path.display());
            outln!("New password: {}", cfg.password);
        }
    }
    Ok(())
}

fn credentials(config_path: Option<PathBuf>, args: CredentialArgs) -> anyhow::Result<()> {
    let secret = match args.secret.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.trim().to_owned(),
        None => {
            let (cfg, _) = load_config(config_path)?;
            let s = cfg.shared_secret.trim().to_owned();
            if s.is_empty() {
                bail!("no shared secret: pass --secret or set one in the settings");
            }
            s
        }
    };
    let (username, password) =
        auth::generate_rest_credentials(&secret, args.ttl, args.user.as_deref());
    let now = jiff::Zoned::now();
    let expires = now.checked_add(args.ttl).unwrap_or(now);
    if args.json {
        let value = serde_json::json!({
            "username": username,
            "credential": password,
            "ttl": args.ttl.as_secs(),
            "expires": expires.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        });
        outln!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        outln!("Username  {username}");
        outln!("Password  {password}");
        outln!("Expires   {}", expires.strftime("%Y-%m-%d %H:%M:%S %:z"));
    }
    Ok(())
}

/// Where the API of the running server is, and its token: from the options,
/// else from the settings file.
fn api_target(
    config_path: Option<PathBuf>,
    args: &ApiArgs,
) -> anyhow::Result<(SocketAddr, Option<String>)> {
    let (cfg, _) = load_config(config_path)?;
    let listen = args.api.as_deref().unwrap_or(&cfg.api_listen).trim();
    if listen.is_empty() || listen == "off" || listen == "none" {
        bail!(
            "the API is off. Start the server with `yourturn start --api 127.0.0.1:3480`, \
             or set api_listen in the settings file."
        );
    }
    let mut addr: SocketAddr = listen
        .parse()
        .map_err(|_| anyhow!("API address \"{listen}\" must look like 127.0.0.1:3480"))?;
    // "Every address" is where a server listens, not where to find it.
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            Ipv6Addr::LOCALHOST.into()
        });
    }
    let token = args.api_token.as_deref().unwrap_or(&cfg.api_token).trim();
    Ok((addr, (!token.is_empty()).then(|| token.to_owned())))
}

/// Asks the API, and turns its error answers into errors.
async fn api_call(
    config_path: Option<PathBuf>,
    args: &ApiArgs,
    method: &str,
    path: &str,
) -> anyhow::Result<serde_json::Value> {
    let (addr, token) = api_target(config_path, args)?;
    let (code, body) = api::request(addr, token.as_deref(), method, path).await?;
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| anyhow!("{addr} did not answer like the YourTURN API"))?;
    if code != 200 {
        bail!(
            "{}",
            value["error"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("the API answered with status {code}"))
        );
    }
    Ok(value)
}

async fn sessions(config_path: Option<PathBuf>, args: SessionsArgs) -> anyhow::Result<()> {
    let list = api_call(config_path.clone(), &args.api, "GET", "/sessions").await?;
    if args.json {
        outln!("{list:#}");
        return Ok(());
    }
    let status = api_call(config_path, &args.api, "GET", "/status").await?;
    let number = |v: &serde_json::Value| v.as_u64().unwrap_or(0);
    outln!(
        "{APP_NAME} {} · up {} · {} open, {} since start · {} relayed\n",
        status["version"].as_str().unwrap_or("?"),
        format_duration(Duration::from_secs(number(&status["uptime_seconds"]))),
        number(&status["sessions"]),
        number(&status["sessions_total"]),
        format_bytes(number(&status["relayed_bytes"])),
    );
    let list = list.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        outln!("No open sessions.");
        return Ok(());
    }
    outln!(
        "  {:<5} {:<16} {:<5} {:<24} {:<24} {:<11} {:<10} RECEIVED",
        "#",
        "USER",
        "VIA",
        "DEVICE",
        "RELAY",
        "TIME",
        "SENT"
    );
    for s in &list {
        let text = |v: &serde_json::Value| v.as_str().unwrap_or("?").to_owned();
        outln!(
            "  {:<5} {:<16} {:<5} {:<24} {:<24} {:<11} {:<10} {}",
            number(&s["id"]),
            logging::printable(s["user"].as_str().unwrap_or("…")),
            text(&s["transport"]).to_uppercase(),
            text(&s["client"]),
            text(&s["relay"]),
            format_duration(Duration::from_secs(number(&s["seconds"]))),
            format_bytes(number(&s["sent_bytes"])),
            format_bytes(number(&s["received_bytes"])),
        );
    }
    outln!("\nEnd one with `yourturn disconnect <#>`.");
    Ok(())
}

async fn disconnect(config_path: Option<PathBuf>, args: DisconnectArgs) -> anyhow::Result<()> {
    let path = format!("/sessions/{}/disconnect", args.id);
    api_call(config_path, &args.api, "POST", &path).await?;
    outln!(
        "Session {} ended. Its device can connect again; to keep it out, remove its user \
         or change the password.",
        args.id
    );
    Ok(())
}

/// Parses `49152-65535`, `any`, `0`.
pub fn parse_port_range(text: &str) -> anyhow::Result<(u16, u16)> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("any") || text == "0" {
        return Ok((0, 0));
    }
    let (a, b) = text
        .split_once(['-', ':'])
        .ok_or_else(|| anyhow!("relay ports must look like 49152-65535"))?;
    let min: u16 = a.trim().parse().context("invalid relay port")?;
    let max: u16 = b.trim().parse().context("invalid relay port")?;
    if min == 0 || max < min {
        bail!("invalid relay port range {min}-{max}");
    }
    Ok((min, max))
}

/// Parses `90`, `90s`, `30m`, `12h`, `7d`; at most [`auth::MAX_TTL`].
pub fn parse_ttl(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (number, unit) = match text.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => text.split_at(i),
        None => (text, "s"),
    };
    let n: u64 = number
        .parse()
        .map_err(|_| format!("invalid duration \"{text}\""))?;
    let unit_secs: u64 = match unit.trim() {
        "s" | "sec" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        "d" => 86_400,
        other => {
            return Err(format!(
                "unknown duration unit \"{other}\" (use s, m, h or d)"
            ))
        }
    };
    let secs = n
        .checked_mul(unit_secs)
        .filter(|&s| s <= auth::MAX_TTL.as_secs())
        .ok_or_else(|| {
            format!(
                "duration \"{text}\" is too long (at most {} days)",
                auth::MAX_TTL.as_secs() / 86_400
            )
        })?;
    if secs == 0 {
        return Err("duration must be greater than zero".into());
    }
    Ok(Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_ranges_and_ttls() {
        assert_eq!(parse_port_range("49152-65535").unwrap(), (49152, 65535));
        assert_eq!(parse_port_range("any").unwrap(), (0, 0));
        assert!(parse_port_range("10-5").is_err());
        assert_eq!(parse_ttl("90").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_ttl("30m").unwrap(), Duration::from_secs(1800));
        assert_eq!(parse_ttl("2d").unwrap(), Duration::from_secs(172_800));
        assert!(parse_ttl("5y").is_err());
        assert!(parse_ttl("0").is_err());
        assert_eq!(parse_ttl("3650d").unwrap(), auth::MAX_TTL);
        assert!(parse_ttl("3651d").is_err());
        // Used to overflow into credentials that had already expired.
        assert!(parse_ttl("213503982334601d").is_err());
        assert!(parse_ttl("99999999999999999999").is_err());
    }

    #[test]
    fn overrides_apply() {
        let mut cfg = Config::default();
        let o = Overrides {
            port: Some(5000),
            public_ip: Some("public".into()),
            relay_ports: Some("50000-50100".into()),
            secret: Some("none".into()),
            tcp: Some(false),
            tls_cert: Some("/etc/ssl/fullchain.pem".into()),
            tls_key: Some("/etc/ssl/privkey.pem".into()),
            tls_port: Some(443),
            domain: Some("turn.example.com".into()),
            users: vec!["phone:pw:1".into(), " laptop :pw2".into()],
            lan_peers: Some(LanPeers::Deny),
            api: Some("127.0.0.1:3480".into()),
            log_dir: Some("/var/log/yourturn".into()),
            ..Overrides::default()
        };
        assert_eq!(o.apply(&mut cfg).unwrap(), PublicIpMode::DetectPublic);
        assert_eq!(cfg.users.len(), 2);
        assert_eq!(
            (cfg.users[0].name.as_str(), cfg.users[0].password.as_str()),
            ("phone", "pw:1")
        );
        assert_eq!(cfg.users[1].name, "laptop");
        assert_eq!(cfg.lan_peers, LanPeers::Deny);
        assert_eq!(cfg.api_listen, "127.0.0.1:3480");
        assert_eq!(cfg.log_dir, "/var/log/yourturn");
        assert_eq!(cfg.port, 5000);
        assert_eq!((cfg.relay_port_min, cfg.relay_port_max), (50000, 50100));
        assert!(cfg.shared_secret.is_empty());
        assert!(!cfg.tcp);
        assert_eq!(cfg.tls_port, 443);
        assert!(cfg.tls_enabled());
        assert_eq!(cfg.domain, "turn.example.com");

        // "none" turns TLS off again.
        let off = Overrides {
            tls_cert: Some("none".into()),
            ..Overrides::default()
        };
        off.apply(&mut cfg).unwrap();
        assert!(!cfg.tls_enabled());
        assert_eq!(cfg.users.len(), 2, "untouched without --user");
        assert!(parse_on_off("maybe").is_err());

        // "none" empties the user list and turns the API off.
        let none = Overrides {
            users: vec!["none".into()],
            api: Some("off".into()),
            ..Overrides::default()
        };
        none.apply(&mut cfg).unwrap();
        assert!(cfg.users.is_empty());
        assert!(cfg.api_listen.is_empty());
        let bad = Overrides {
            users: vec!["nopassword".into()],
            ..Overrides::default()
        };
        assert!(bad.apply(&mut cfg).is_err());
    }

    #[test]
    fn peer_lists_and_limits_from_the_command_line() {
        let cli = Cli::try_parse_from([
            "yourturn",
            "start",
            "--allow-peer",
            "192.168.7.0/24",
            "--allow-peer",
            "203.0.113.9:10000-20000",
            "--deny-peer",
            "198.51.100.0/24,[2001:db8::/32]",
            "--max-sessions",
            "300",
            "--max-sessions-per-ip",
            "0",
            "--max-sessions-per-user",
            "4",
            "--max-failed-logins",
            "10",
            "--show-password",
        ])
        .unwrap();
        let Some(Command::Start(args)) = cli.command else {
            panic!("start");
        };
        assert!(args.show_password);
        let mut cfg = Config::default();
        args.overrides.apply(&mut cfg).unwrap();
        assert_eq!(
            cfg.allowed_peers,
            ["192.168.7.0/24", "203.0.113.9:10000-20000"]
        );
        assert_eq!(cfg.denied_peers, ["198.51.100.0/24", "[2001:db8::/32]"]);
        assert_eq!(
            (
                cfg.max_sessions,
                cfg.max_sessions_per_ip,
                cfg.max_sessions_per_user,
                cfg.max_failed_logins
            ),
            (300, 0, 4, 10)
        );
        assert!(cfg.validate().is_ok());

        // Without the options, the saved lists stay; "none" empties one.
        Overrides::default().apply(&mut cfg).unwrap();
        assert_eq!(cfg.allowed_peers.len(), 2);
        let none = Overrides {
            allowed_peers: vec!["none".into()],
            ..Overrides::default()
        };
        none.apply(&mut cfg).unwrap();
        assert!(cfg.allowed_peers.is_empty());
        assert_eq!(cfg.denied_peers.len(), 2);

        // A range that is none is said, not ignored.
        let bad = Overrides {
            denied_peers: vec!["example.com".into()],
            ..Overrides::default()
        };
        bad.apply(&mut cfg).unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn parses_commands() {
        let cli = Cli::try_parse_from(["yourturn", "start", "-p", "4000", "-P", "pw"]).unwrap();
        match cli.command {
            Some(Command::Start(a)) => {
                assert_eq!(a.overrides.port, Some(4000));
                assert_eq!(a.overrides.password.as_deref(), Some("pw"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cli::try_parse_from(["yourturn"]).unwrap().command.is_none());

        let cli = Cli::try_parse_from([
            "yourturn",
            "start",
            "--user",
            "a:1",
            "--user",
            "b:2,c:3",
            "--lan-peers",
            "allow",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Start(a)) => {
                assert_eq!(a.overrides.users, ["a:1", "b:2", "c:3"]);
                assert_eq!(a.overrides.lan_peers, Some(LanPeers::Allow));
            }
            other => panic!("unexpected {other:?}"),
        }
        let cli = Cli::try_parse_from(["yourturn", "disconnect", "7", "--api", "127.0.0.1:1"]);
        match cli.unwrap().command {
            Some(Command::Disconnect(a)) => {
                assert_eq!(a.id, 7);
                assert_eq!(a.api.api.as_deref(), Some("127.0.0.1:1"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cli::try_parse_from(["yourturn", "sessions", "--json"]).is_ok());

        let cli = Cli::try_parse_from([
            "yourturn",
            "info",
            "--format",
            "yourfile",
            "--mode",
            "instead",
            "--app-url",
            "https://x.example",
            "--qr",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Info(a)) => {
                assert_eq!(a.format, InfoFormat::Yourfile);
                assert_eq!(a.mode, Some(RelayMode::Instead));
                assert_eq!(a.app_url.as_deref(), Some("https://x.example"));
                assert!(a.qr);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
