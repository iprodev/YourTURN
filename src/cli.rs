//! Command-line interface.

use std::io::{self, Write as _};
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{anyhow, bail, Context as _};
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::config::{default_config_path, Config, RuntimeConfig};
use crate::controller::{NetworkFollower, NETWORK_CHECK_INTERVAL};
use crate::info::ServerInfo;
use crate::server::TurnServer;
use crate::yourfile::{self, RelayMode};
use crate::{auth, logging, net, APP_NAME, VERSION};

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
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = io::stdout().flush();
            eprintln!("Error: {e:#}");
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
        Ok(mode)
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
    let mut runtime_cfg = resolve(&cfg, mode).await?;

    let mut server = TurnServer::start(&runtime_cfg).await?;
    print_started(&server);

    // An auto-detected LAN address follows the network (another Wi-Fi, a new
    // DHCP lease); a fixed or public address stays as it is.
    let follow = mode == PublicIpMode::FromConfig && runtime_cfg.relay_ip_auto;
    let mut follower = NetworkFollower::default();
    let mut ticker = tokio::time::interval(NETWORK_CHECK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = ticker.tick(), if follow => {
                let ipv6 = runtime_cfg.listen_ip.is_ipv6();
                let detected = tokio::task::spawn_blocking(move || net::detect_local_ip(ipv6))
                    .await
                    .ok()
                    .flatten();
                let Some(new_ip) = follower.observe(runtime_cfg.relay_ip, detected) else {
                    continue;
                };
                log::info!(
                    "The network address changed from {} to {new_ip}; restarting the server",
                    runtime_cfg.relay_ip
                );
                server.stop().await?;
                runtime_cfg.relay_ip = new_ip;
                server = TurnServer::start(&runtime_cfg).await?;
                print_started(&server);
            }
        }
    }
    eprintln!();
    log::info!("Stopping… (press Ctrl+C again to force quit)");
    tokio::select! {
        result = server.stop() => result,
        _ = tokio::signal::ctrl_c() => {
            eprintln!("Forced exit.");
            std::process::exit(130);
        }
    }
}

/// Prints the connection details of a server that just started.
fn print_started(server: &TurnServer) {
    let info = server.info();
    println!("\n{APP_NAME} {VERSION} — TURN server is ON\n");
    print!("{}", info.summary());
    println!(
        "\niceServers for RTCPeerConnection:\n{}\n",
        info.ice_servers_json()
    );
    println!("Press Ctrl+C to stop.\n");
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
    let info = ServerInfo::preview(&resolve(&cfg, mode).await?);
    match args.format {
        InfoFormat::Text => {
            println!("{}", info.summary());
            println!("iceServers:\n{}", info.ice_servers_json());
            if let Some(hint) = info.port_forwarding_hint(&net::local_addresses()) {
                eprintln!("\nNote: {hint}");
            }
        }
        InfoFormat::Json => println!("{}", info.ice_servers_json()),
        InfoFormat::Js => println!("{}", info.js_snippet()),
        InfoFormat::Urls => {
            for url in info.turn_urls() {
                println!("{url}");
            }
            println!("{}", info.stun_url());
        }
        InfoFormat::Yourfile => {
            let mode = args.mode.unwrap_or(cfg.yourfile_mode);
            let app_url = args.app_url.as_deref().unwrap_or(&cfg.yourfile_url);
            let link = yourfile::link_for(&info, app_url, mode).map_err(|e| anyhow!("{e}"))?;
            if args.qr {
                let qr = yourfile::qr_terminal(&link, ansi_colors())
                    .ok_or_else(|| anyhow!("the link is too long for a QR code"))?;
                println!("{qr}");
            }
            println!("{link}");
            // Context goes to stderr so stdout stays just the link.
            eprintln!(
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
    use std::io::IsTerminal;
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
        println!("No network addresses found (only loopback).");
    }
    for a in &list {
        let kind = if a.is_virtual {
            "  (VPN/virtual)"
        } else if a.is_private() {
            "  (LAN)"
        } else {
            ""
        };
        println!("  {:<40} {}{kind}", a.ip.to_string(), a.interface);
    }
    let auto = net::detect_local_ip(false)
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "none".into());
    println!("\nAuto-detected LAN IP: {auto}");
    Ok(())
}

async fn public_ip() -> anyhow::Result<()> {
    let ip: IpAddr = net::detect_public_ip(Duration::from_secs(3)).await?;
    println!("{ip}");
    Ok(())
}

fn config_cmd(config_path: Option<PathBuf>, action: ConfigAction) -> anyhow::Result<()> {
    let path = config_path
        .or_else(default_config_path)
        .ok_or_else(|| anyhow!("no settings directory is available on this system"))?;
    match action {
        ConfigAction::Path => println!("{}", path.display()),
        ConfigAction::Show => {
            let (cfg, _) = load_config(Some(path.clone()))?;
            println!("# {}\n", path.display());
            println!("{}", cfg.to_toml());
        }
        ConfigAction::Reset => {
            let cfg = Config::default();
            cfg.save(&path)?;
            println!("Settings reset to defaults in {}", path.display());
            println!("New password: {}", cfg.password);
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
    let expires = chrono::Local::now()
        + chrono::Duration::from_std(args.ttl).unwrap_or_else(|_| chrono::Duration::zero());
    if args.json {
        let value = serde_json::json!({
            "username": username,
            "credential": password,
            "ttl": args.ttl.as_secs(),
            "expires": expires.to_rfc3339(),
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("Username  {username}");
        println!("Password  {password}");
        println!("Expires   {}", expires.format("%Y-%m-%d %H:%M:%S %:z"));
    }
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
            ..Overrides::default()
        };
        assert_eq!(o.apply(&mut cfg).unwrap(), PublicIpMode::DetectPublic);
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
        assert!(parse_on_off("maybe").is_err());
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
