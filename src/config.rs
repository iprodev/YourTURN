//! User settings: defaults, validation, persistence and resolution into a
//! [`RuntimeConfig`] that the server can start with.

use std::fmt;
use std::fs;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::net::{self, AddressBook, LocalAddress, PeerRange};
use crate::yourfile::{RelayMode, DEFAULT_APP_URL};

/// Standard STUN/TURN port (RFC 8489 / RFC 8656).
pub const DEFAULT_PORT: u16 = 3478;
/// Standard TURN-over-TLS port (RFC 8656).
pub const DEFAULT_TLS_PORT: u16 = 5349;
pub const DEFAULT_LISTEN_ADDRESS: &str = "0.0.0.0";
pub const DEFAULT_USERNAME: &str = "yourturn";
pub const DEFAULT_REALM: &str = "yourturn";
pub const GENERATED_PASSWORD_LEN: usize = 20;
/// Sessions one client address may have open, unless the settings say
/// otherwise.
pub const DEFAULT_MAX_SESSIONS_PER_IP: u32 = 256;
/// Failed logins per minute after which an address is paused.
pub const DEFAULT_MAX_FAILED_LOGINS: u32 = 30;
/// A password shorter than this gets a warning: whoever can reach the
/// server can try passwords.
pub const SHORT_PASSWORD: usize = 8;
/// Shortest shared secret and shortest API token for an API that other
/// computers can reach.
pub const MIN_SECRET_LEN: usize = 16;

/// Whether sessions may relay to addresses on private (local) networks.
///
/// Whoever has the password can send data through the relay. On a server
/// that is reachable from the internet, that must not include the devices
/// on the server's own network.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum LanPeers {
    /// Allowed when the relay address itself is a local one (a relay for
    /// your own network), refused when it is a public address.
    #[default]
    Auto,
    /// Always allowed.
    Allow,
    /// Never allowed.
    Deny,
}

impl LanPeers {
    pub const ALL: [LanPeers; 3] = [LanPeers::Auto, LanPeers::Allow, LanPeers::Deny];

    pub fn label(self) -> &'static str {
        match self {
            LanPeers::Auto => "Automatic",
            LanPeers::Allow => "Always",
            LanPeers::Deny => "Never",
        }
    }

    /// One-line explanation shown next to the choice.
    pub fn description(self) -> &'static str {
        match self {
            LanPeers::Auto => {
                "A relay on your local network reaches the devices there. A relay with a \
                 public address does not: people you give the password to can't reach into \
                 your network."
            }
            LanPeers::Allow => {
                "Also from a public relay address. Choose this only if devices on this \
                 network must be reached through the relay."
            }
            LanPeers::Deny => "The relay only passes traffic to and from internet addresses.",
        }
    }
}

/// An additional TURN user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub name: String,
    pub password: String,
}

/// Persistent, user-editable settings.
///
/// Values are kept as plain strings/numbers so they can be edited freely in the
/// GUI; [`Config::resolve`] validates them and turns them into a
/// [`RuntimeConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Local IP address to listen on. `0.0.0.0` = every IPv4 interface,
    /// `::` = every IPv6 interface.
    pub listen_address: String,
    /// UDP port for STUN/TURN traffic.
    pub port: u16,
    /// IP address advertised to clients as the relay address.
    /// Empty = detect the LAN IP automatically.
    pub public_ip: String,
    /// TURN username.
    pub username: String,
    /// TURN password.
    pub password: String,
    /// Authentication realm.
    pub realm: String,
    /// Lowest UDP port used for relayed traffic. `0` (together with
    /// `relay_port_max = 0`) lets the operating system choose.
    pub relay_port_min: u16,
    /// Highest UDP port used for relayed traffic.
    pub relay_port_max: u16,
    /// Optional shared secret for time-limited credentials
    /// (the "TURN REST API" scheme used by coturn). Empty = disabled.
    pub shared_secret: String,
    /// Also accept TURN over TCP on the same port, for networks that block
    /// UDP.
    pub tcp: bool,
    /// TCP port for TURN over TLS (`turns:`).
    pub tls_port: u16,
    /// PEM certificate (chain) file for TURN over TLS. Empty = TLS off.
    pub tls_cert: String,
    /// PEM private key file for TURN over TLS.
    pub tls_key: String,
    /// Host name in `turns:` URLs; it must match the certificate. Empty = the
    /// relay IP.
    pub domain: String,
    /// Desktop app: closing the window while the server runs keeps it
    /// running in the background (tray icon).
    pub background: bool,
    /// How yourfile.here should use this relay (yourfile.here setup links).
    pub yourfile_mode: RelayMode,
    /// Address of the yourfile.here app; change it for a self-hosted copy.
    pub yourfile_url: String,
    /// Whether sessions may relay to local-network addresses.
    pub lan_peers: LanPeers,
    /// `IP:port` of the local control API (sessions, Prometheus metrics).
    /// Empty = off.
    pub api_listen: String,
    /// Token clients of the API must send. Required unless the API listens
    /// on this computer only (127.0.0.1).
    pub api_token: String,
    /// Directory for daily log files. Empty = no log files.
    pub log_dir: String,
    /// Peer addresses sessions may always exchange packets with, whatever
    /// the other rules say: `192.168.7.0/24`, `203.0.113.9:10000-20000`.
    pub allowed_peers: Vec<String>,
    /// Peer addresses sessions may never exchange packets with (unless
    /// they are also in `allowed_peers`).
    pub denied_peers: Vec<String>,
    /// Most relay sessions at a time. 0 = automatic: up to 5000, fewer if
    /// the system allows fewer open files.
    pub max_sessions: u32,
    /// Most relay sessions of one client address (an IPv6 /64 counts as
    /// one address). 0 = no limit.
    pub max_sessions_per_ip: u32,
    /// Most relay sessions of one user. 0 = no limit.
    pub max_sessions_per_user: u32,
    /// Failed logins one address may make per minute before logins from it
    /// are ignored for a while. 0 = no limit.
    pub max_failed_logins: u32,
    /// More users next to `username`: give each device or person their own
    /// password, and take it away again without changing the others.
    pub users: Vec<User>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen_address: DEFAULT_LISTEN_ADDRESS.to_owned(),
            port: DEFAULT_PORT,
            public_ip: String::new(),
            username: DEFAULT_USERNAME.to_owned(),
            password: generate_password(GENERATED_PASSWORD_LEN),
            realm: DEFAULT_REALM.to_owned(),
            relay_port_min: 0,
            relay_port_max: 0,
            shared_secret: String::new(),
            tcp: true,
            tls_port: DEFAULT_TLS_PORT,
            tls_cert: String::new(),
            tls_key: String::new(),
            domain: String::new(),
            background: true,
            yourfile_mode: RelayMode::default(),
            yourfile_url: DEFAULT_APP_URL.to_owned(),
            lan_peers: LanPeers::default(),
            api_listen: String::new(),
            api_token: String::new(),
            log_dir: String::new(),
            allowed_peers: Vec::new(),
            denied_peers: Vec::new(),
            max_sessions: 0,
            max_sessions_per_ip: DEFAULT_MAX_SESSIONS_PER_IP,
            max_sessions_per_user: 0,
            max_failed_logins: DEFAULT_MAX_FAILED_LOGINS,
            users: Vec::new(),
        }
    }
}

/// Settings after validation, with every address resolved to a concrete value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub listen_ip: IpAddr,
    pub port: u16,
    /// Address handed out to clients in XOR-RELAYED-ADDRESS and used in the
    /// connection URLs.
    pub relay_ip: IpAddr,
    /// `true` when `relay_ip` was detected automatically.
    pub relay_ip_auto: bool,
    /// With an automatic address: this device's addresses on other
    /// networks, served at the same time.
    pub extra_ips: Vec<IpAddr>,
    /// With an automatic address: every local address, to find the network
    /// a client is on.
    pub local_nets: Vec<LocalAddress>,
    pub username: String,
    pub password: String,
    /// More `(username, password)` pairs.
    pub users: Vec<(String, String)>,
    pub lan_peers: LanPeers,
    /// Peers that are always reachable, and peers that never are.
    pub allowed_peers: Vec<PeerRange>,
    pub denied_peers: Vec<PeerRange>,
    /// Most sessions at a time; `None` = automatic.
    pub max_sessions: Option<usize>,
    /// Per client address and per user; 0 = no limit.
    pub max_sessions_per_ip: usize,
    pub max_sessions_per_user: usize,
    /// Failed logins per minute and address; 0 = no limit.
    pub max_failed_logins: u32,
    /// Things that work but should be changed, to say at start.
    pub warnings: Vec<String>,
    /// The local control API, if it is on.
    pub api: Option<ApiSettings>,
    pub realm: String,
    /// Inclusive relay port range, `None` = any port.
    pub relay_ports: Option<(u16, u16)>,
    pub shared_secret: Option<String>,
    /// TURN over TCP on `port` as well.
    pub tcp: bool,
    pub tls: Option<TlsSettings>,
    /// Host name for `turns:` URLs.
    pub domain: Option<String>,
}

impl RuntimeConfig {
    /// The addresses this configuration announces.
    pub fn address_book(&self) -> AddressBook {
        AddressBook {
            primary: self.relay_ip,
            extras: self.extra_ips.clone(),
            locals: self.local_nets.clone(),
        }
    }
}

/// The local control API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiSettings {
    pub listen: SocketAddr,
    pub token: Option<String>,
}

/// TURN over TLS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsSettings {
    pub port: u16,
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// A human-readable validation problem, tied to the field it concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub field: Field,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    ListenAddress,
    Port,
    PublicIp,
    Username,
    Password,
    Realm,
    RelayPorts,
    SharedSecret,
    Tls,
    Domain,
    Users,
    Api,
    Peers,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

fn err(field: Field, message: impl Into<String>) -> ConfigError {
    ConfigError {
        field,
        message: message.into(),
    }
}

impl Config {
    /// Checks every field without touching the network.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let listen_ip = parse_ip(&self.listen_address).ok_or_else(|| {
            err(
                Field::ListenAddress,
                format!(
                    "Listen address \"{}\" is not a valid IP address (use 0.0.0.0 for all interfaces).",
                    self.listen_address.trim()
                ),
            )
        })?;

        if self.port == 0 {
            return Err(err(Field::Port, "Port must be between 1 and 65535."));
        }

        if !self.public_ip.trim().is_empty() {
            let public = parse_ip(&self.public_ip).ok_or_else(|| {
                err(
                    Field::PublicIp,
                    format!(
                        "Public IP \"{}\" is not a valid IP address (leave it empty for automatic detection).",
                        self.public_ip.trim()
                    ),
                )
            })?;
            if public.is_unspecified() {
                return Err(err(
                    Field::PublicIp,
                    "Public IP cannot be 0.0.0.0 or :: — clients need a real address.",
                ));
            }
            if public.is_ipv4() != listen_ip.is_ipv4() {
                return Err(err(
                    Field::PublicIp,
                    "Public IP and listen address must be the same IP version (both IPv4 or both IPv6).",
                ));
            }
        }

        let username = self.username.trim();
        if username.is_empty() {
            return Err(err(Field::Username, "Username cannot be empty."));
        }
        if username.len() > 508 {
            return Err(err(Field::Username, "Username is too long."));
        }
        if crate::engine::auth::prepare_opaque_string(username).is_err() {
            return Err(err(
                Field::Username,
                "Username contains invalid characters.",
            ));
        }

        if self.password.is_empty() {
            return Err(err(Field::Password, "Password cannot be empty."));
        }
        if crate::engine::auth::prepare_opaque_string(&self.password).is_err() {
            return Err(err(
                Field::Password,
                "Password contains invalid characters.",
            ));
        }

        if crate::engine::auth::prepare_realm(self.realm.trim()).is_err() {
            return Err(err(
                Field::Realm,
                "Realm must be 1–127 printable characters.",
            ));
        }

        match (self.relay_port_min, self.relay_port_max) {
            (0, 0) => {}
            (0, _) | (_, 0) => {
                return Err(err(
                    Field::RelayPorts,
                    "Set both ends of the relay port range, or set both to 0 for any port.",
                ))
            }
            (min, max) if min > max => {
                return Err(err(
                    Field::RelayPorts,
                    "Relay port range: the first port must not be higher than the last.",
                ))
            }
            (min, max) if (min..=max).contains(&self.port) => {
                return Err(err(
                    Field::RelayPorts,
                    format!(
                        "The relay port range {min}-{max} must not include the listening port {}.",
                        self.port
                    ),
                ))
            }
            _ => {}
        }

        if !self.shared_secret.is_empty() && self.shared_secret.trim().len() < 8 {
            return Err(err(
                Field::SharedSecret,
                "Shared secret should be at least 8 characters (or empty to disable).",
            ));
        }

        for (list, name) in [
            (&self.allowed_peers, "allowed_peers"),
            (&self.denied_peers, "denied_peers"),
        ] {
            net::parse_peer_ranges(list).map_err(|e| err(Field::Peers, format!("{name}: {e}")))?;
        }

        if self.tls_enabled() {
            if self.tls_cert.trim().is_empty() || self.tls_key.trim().is_empty() {
                return Err(err(
                    Field::Tls,
                    "For TLS, set both the certificate file and the private key file (or neither).",
                ));
            }
            if self.tls_port == 0 {
                return Err(err(Field::Tls, "TLS port must be between 1 and 65535."));
            }
            if self.tcp && self.tls_port == self.port {
                return Err(err(
                    Field::Tls,
                    format!(
                        "TLS needs its own port: TCP port {} is already used for TURN over TCP.",
                        self.port
                    ),
                ));
            }
        }

        let domain = self.domain.trim();
        if !domain.is_empty() && !valid_domain(domain) {
            return Err(err(
                Field::Domain,
                format!("\"{domain}\" is not a valid domain name (e.g. turn.example.com)."),
            ));
        }

        let mut names = vec![username];
        for user in &self.users {
            let name = user.name.trim();
            if name.is_empty() || user.password.is_empty() {
                return Err(err(
                    Field::Users,
                    "Every additional user needs a name and a password.",
                ));
            }
            if name.len() > 508
                || crate::engine::auth::prepare_opaque_string(name).is_err()
                || crate::engine::auth::prepare_opaque_string(&user.password).is_err()
            {
                return Err(err(
                    Field::Users,
                    format!("User \"{name}\": the name or password contains invalid characters."),
                ));
            }
            if names.contains(&name) {
                return Err(err(
                    Field::Users,
                    format!("There are two users named \"{name}\"."),
                ));
            }
            names.push(name);
        }

        self.api_settings()?;

        Ok(())
    }

    /// The control API settings, checked. `None` = off.
    fn api_settings(&self) -> Result<Option<ApiSettings>, ConfigError> {
        let listen = self.api_listen.trim();
        if listen.is_empty() {
            return Ok(None);
        }
        let listen: SocketAddr = listen.parse().map_err(|_| {
            err(
                Field::Api,
                format!("API address \"{listen}\" must look like 127.0.0.1:3480."),
            )
        })?;
        let token = self.api_token.trim();
        if token.is_empty() && !listen.ip().is_loopback() {
            return Err(err(
                Field::Api,
                "The API can disconnect sessions: set an API token before opening it to other \
                 computers, or listen on 127.0.0.1.",
            ));
        }
        if token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(err(Field::Api, "The API token must not contain spaces."));
        }
        if !listen.ip().is_loopback() && token.chars().count() < MIN_SECRET_LEN {
            return Err(err(
                Field::Api,
                format!(
                    "An API that other computers can reach needs a token of at least \
                     {MIN_SECRET_LEN} characters: anybody who can reach it can try tokens."
                ),
            ));
        }
        Ok(Some(ApiSettings {
            listen,
            token: (!token.is_empty()).then(|| token.to_owned()),
        }))
    }

    /// Settings that work but are easy to break into. Whoever can reach the
    /// server can try passwords; the server slows that down, a password
    /// that takes long to guess ends it.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let short = |password: &str| password.chars().count() < SHORT_PASSWORD;
        if short(&self.password) {
            warnings.push(format!(
                "The password of user \"{}\" is shorter than {SHORT_PASSWORD} characters: \
                 easy to guess. Choose a longer one.",
                self.username.trim()
            ));
        }
        let weak: Vec<&str> = self
            .users
            .iter()
            .filter(|u| short(&u.password))
            .map(|u| u.name.trim())
            .collect();
        if !weak.is_empty() {
            warnings.push(format!(
                "These users have a password shorter than {SHORT_PASSWORD} characters, easy \
                 to guess: {}.",
                weak.join(", ")
            ));
        }
        let secret = self.shared_secret.trim();
        if !secret.is_empty() && secret.chars().count() < MIN_SECRET_LEN {
            warnings.push(format!(
                "The shared secret is shorter than {MIN_SECRET_LEN} characters. Whoever \
                 finds it out can make credentials at will: use a long random one."
            ));
        }
        if let Ok(Some(api)) = self.api_settings() {
            if !api.listen.ip().is_loopback() {
                warnings.push(format!(
                    "The API listens on {}, where other computers reach it, and its token \
                     travels unencrypted. Use it on a network you trust, or keep it on \
                     127.0.0.1 and reach it through an SSH tunnel or a reverse proxy with TLS.",
                    api.listen
                ));
            }
        }
        warnings
    }

    /// TLS is on once a certificate or key file is set.
    pub fn tls_enabled(&self) -> bool {
        !self.tls_cert.trim().is_empty() || !self.tls_key.trim().is_empty()
    }

    /// Validates the settings and resolves automatic values (such as the relay
    /// IP) into concrete ones.
    pub fn resolve(&self) -> Result<RuntimeConfig, ConfigError> {
        self.resolve_with_book(net::address_book)
    }

    /// Like [`Config::resolve`] but with a custom LAN IP detector
    /// (`ipv6 -> Option<IpAddr>`). Used by tests and by the GUI preview.
    pub fn resolve_with(
        &self,
        detect: impl FnOnce(bool) -> Option<IpAddr>,
    ) -> Result<RuntimeConfig, ConfigError> {
        self.resolve_with_book(|ipv6| detect(ipv6).map(AddressBook::fixed))
    }

    /// Like [`Config::resolve`] but with a custom source for this device's
    /// addresses (`ipv6 -> Option<AddressBook>`).
    pub fn resolve_with_book(
        &self,
        detect: impl FnOnce(bool) -> Option<AddressBook>,
    ) -> Result<RuntimeConfig, ConfigError> {
        self.validate()?;

        let listen_ip = parse_ip(&self.listen_address).expect("validated");
        let (book, relay_ip_auto) = match parse_ip(&self.public_ip) {
            Some(ip) => (AddressBook::fixed(ip), false),
            None if !listen_ip.is_unspecified() => (AddressBook::fixed(listen_ip), false),
            None => {
                let book = detect(listen_ip.is_ipv6()).ok_or_else(|| {
                    err(
                        Field::PublicIp,
                        "Could not detect a local network address. Connect to a network or enter the IP manually.",
                    )
                })?;
                (book, true)
            }
        };

        let relay_ports = match (self.relay_port_min, self.relay_port_max) {
            (0, 0) => None,
            (min, max) => Some((min, max)),
        };

        let secret = self.shared_secret.trim();
        let tls = self.tls_enabled().then(|| TlsSettings {
            port: self.tls_port,
            cert: PathBuf::from(self.tls_cert.trim()),
            key: PathBuf::from(self.tls_key.trim()),
        });
        let domain = self.domain.trim();
        Ok(RuntimeConfig {
            listen_ip,
            port: self.port,
            relay_ip: book.primary,
            relay_ip_auto,
            extra_ips: book.extras,
            local_nets: book.locals,
            username: self.username.trim().to_owned(),
            password: self.password.clone(),
            users: self
                .users
                .iter()
                .map(|u| (u.name.trim().to_owned(), u.password.clone()))
                .collect(),
            lan_peers: self.lan_peers,
            allowed_peers: net::parse_peer_ranges(&self.allowed_peers).expect("validated"),
            denied_peers: net::parse_peer_ranges(&self.denied_peers).expect("validated"),
            max_sessions: (self.max_sessions != 0).then_some(self.max_sessions as usize),
            max_sessions_per_ip: self.max_sessions_per_ip as usize,
            max_sessions_per_user: self.max_sessions_per_user as usize,
            max_failed_logins: self.max_failed_logins,
            warnings: self.warnings(),
            api: self.api_settings()?,
            realm: self.realm.trim().to_owned(),
            relay_ports,
            shared_secret: (!secret.is_empty()).then(|| secret.to_owned()),
            tcp: self.tcp,
            tls,
            domain: (!domain.is_empty()).then(|| domain.to_ascii_lowercase()),
        })
    }

    /// Parses a config from TOML text. Missing fields fall back to defaults,
    /// settings this version does not know are ignored.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// Like [`Config::from_toml`], but a setting this version does not know
    /// is an error: more often than not it is a known one misspelled, and a
    /// server that quietly runs without it is worse than one that says so.
    pub fn from_toml_strict(text: &str) -> Result<Self, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut unknown = unknown_settings(&table);
        if let Some(problem) = unknown.pop() {
            return Err(problem);
        }
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// Reads as much of `text` as makes sense: every setting that is known
    /// and has a usable value. The rest is left at its default and listed.
    /// `None` if `text` is not TOML at all.
    pub fn salvage(text: &str) -> Option<(Self, Vec<String>)> {
        let file: toml::Table = toml::from_str(text).ok()?;
        let mut problems = unknown_settings(&file);
        let known = known_settings();
        let mut kept = toml::Table::new();
        for (key, value) in file {
            if !known.contains(&key.as_str()) {
                continue;
            }
            // Does this setting alone go through?
            let mut alone = toml::Table::new();
            alone.insert(key.clone(), value.clone());
            match alone.try_into::<Config>() {
                Ok(_) => {
                    kept.insert(key, value);
                }
                Err(e) => problems.push(format!(
                    "`{key}` has a value that can't be used ({}); the default is used instead",
                    first_line(&e.to_string())
                )),
            }
        }
        // Without a password of its own, the file gets a fresh random one.
        let config = kept.try_into::<Config>().ok()?;
        Some((config, problems))
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).expect("Config is always serializable");
        format!(
            "# YourTURN settings. Edit while the server is stopped.\n\
             # Leave `public_ip` empty to auto-detect the LAN IP.\n\
             # Set relay_port_min/relay_port_max to 0 to let the OS pick relay ports.\n\
             # TURN over TLS: set tls_cert and tls_key (PEM files) and domain.\n\
             # yourfile_mode: alongside | instead | always (yourfile.here setup links).\n\
             # lan_peers: auto | allow | deny (may sessions relay to local-network addresses?).\n\
             # allowed_peers / denied_peers: addresses sessions may always / never reach,\n\
             #   e.g. [\"192.168.7.0/24\", \"203.0.113.9:10000-20000\"].\n\
             # max_sessions: 0 = automatic. max_sessions_per_ip, max_sessions_per_user,\n\
             #   max_failed_logins (per minute and address): 0 = no limit.\n\
             # api_listen = \"127.0.0.1:3480\" turns on the local API (sessions, /metrics).\n\
             # log_dir = \"/var/log/yourturn\" also writes the log to a file per day.\n\
             # More users: add [[users]] tables with `name` and `password`.\n\n{body}"
        )
    }

    /// Loads the config at `path`, or writes a new one with fresh defaults
    /// (and a random password) if there is none, so credentials stay the
    /// same across restarts.
    ///
    /// A file with a mistake in it is an error and is left as it is: the
    /// server must not start with other settings than the ones its owner
    /// wrote down. For the command line, where somebody reads the error.
    pub fn load_or_create(path: &Path) -> anyhow::Result<LoadOutcome> {
        match fs::read_to_string(path) {
            Ok(text) => match Self::from_toml_strict(&text) {
                Ok(config) => Ok(LoadOutcome {
                    config,
                    created: false,
                    warning: None,
                }),
                Err(problem) => Err(anyhow::anyhow!(
                    "the settings file {} has a mistake in it: {}\nFix it, or reset it with \
                     `yourturn config reset` (which makes a new password).",
                    path.display(),
                    problem.trim_end()
                )),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::create(path)),
            Err(e) => {
                Err(e).with_context(|| format!("could not read config file {}", path.display()))
            }
        }
    }

    /// Like [`Config::load_or_create`], for the apps, where nobody can fix
    /// a file by hand first: of a file with mistakes, everything usable is
    /// kept, the rest is replaced by defaults and listed in the warning.
    /// The file is rewritten that way, and the file as it was is kept next
    /// to it (`config.toml.bak`).
    pub fn load_or_repair(path: &Path) -> anyhow::Result<LoadOutcome> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::create(path)),
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("could not read config file {}", path.display()))
            }
        };
        let (config, problems) = match Self::salvage(&text) {
            Some((config, problems)) if problems.is_empty() => {
                return Ok(LoadOutcome {
                    config,
                    created: false,
                    warning: None,
                })
            }
            Some(salvaged) => salvaged,
            None => (
                Self::default(),
                vec![
                    "it could not be read at all; every setting is back at its default, \
                      with a new password"
                        .to_owned(),
                ],
            ),
        };
        // The file is put right, so that this is said once and the command
        // line reads it too: but only with a copy of the original in hand.
        let backup = path.with_extension("toml.bak");
        let kept = fs::copy(path, &backup).is_ok();
        let rewritten = kept && config.save(path).is_ok();
        Ok(LoadOutcome {
            config,
            created: false,
            warning: Some(format!(
                "The settings file had mistakes in it: {}.{}",
                problems.join("; "),
                if rewritten {
                    format!(
                        " It has been corrected; the file as it was is kept as {}.",
                        backup.display()
                    )
                } else {
                    String::new()
                }
            )),
        })
    }

    fn create(path: &Path) -> LoadOutcome {
        let config = Self::default();
        let warning = config
            .save(path)
            .err()
            .map(|e| format!("Could not save config file: {e:#}"));
        LoadOutcome {
            created: warning.is_none(),
            config,
            warning,
        }
    }

    /// Writes the config atomically. On Unix the file is only readable by the
    /// current user, from the moment it exists: it contains credentials.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        use std::io::Write as _;

        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("could not create directory {}", dir.display()))?;
        }
        let tmp = path.with_extension("toml.tmp");
        // Not what somebody else may have put there.
        let _ = fs::remove_file(&tmp);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = options
            .open(&tmp)
            .and_then(|mut file| {
                file.write_all(self.to_toml().as_bytes())?;
                file.sync_all()
            })
            .with_context(|| format!("could not write {}", tmp.display()));
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, path).with_context(|| format!("could not write {}", path.display()))?;
        Ok(())
    }
}

/// The names of all settings.
fn known_settings() -> Vec<&'static str> {
    static KNOWN: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    KNOWN
        .get_or_init(|| {
            toml::Table::try_from(Config::default())
                .map(|table| table.keys().cloned().collect())
                .unwrap_or_default()
        })
        .iter()
        .map(String::as_str)
        .collect()
}

/// What is in `table` that is no setting, each with the setting that was
/// probably meant.
fn unknown_settings(table: &toml::Table) -> Vec<String> {
    let known = known_settings();
    let mut problems = Vec::new();
    for key in table.keys() {
        if !known.contains(&key.as_str()) {
            problems.push(match closest(key, &known) {
                Some(meant) => format!("unknown setting `{key}` (did you mean `{meant}`?)"),
                None => format!("unknown setting `{key}`"),
            });
        }
    }
    if let Some(toml::Value::Array(users)) = table.get("users") {
        for user in users.iter().filter_map(toml::Value::as_table) {
            for key in user.keys() {
                if key != "name" && key != "password" {
                    problems.push(format!(
                        "unknown setting `{key}` of a user (a user has a `name` and a `password`)"
                    ));
                }
            }
        }
    }
    problems
}

/// The known name closest to `word`, if one is close.
fn closest<'a>(word: &str, known: &[&'a str]) -> Option<&'a str> {
    let word = word.to_ascii_lowercase().replace('-', "_");
    known
        .iter()
        .map(|name| (edit_distance(&word, name), *name))
        .filter(|(distance, name)| *distance <= 2.max(name.len() / 4))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// How many letters have to be added, removed or changed to turn `a` into
/// `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(current + 1);
            previous = current;
        }
    }
    row[b.len()]
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// Result of [`Config::load_or_create`].
#[derive(Debug, Clone)]
pub struct LoadOutcome {
    pub config: Config,
    /// A new file was written because none existed.
    pub created: bool,
    /// Something went wrong but defaults are being used.
    pub warning: Option<String>,
}

/// The platform's standard config file location, e.g.
/// `~/.config/yourturn/config.toml`,
/// `%APPDATA%\iprodev\YourTURN\config\config.toml` or
/// `~/Library/Application Support/dev.iprodev.YourTURN/config.toml`.
pub fn default_config_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "iprodev", "YourTURN")
        .map(|dirs| dirs.config_dir().join("config.toml"))
}

/// A DNS host name such as `turn.example.com` (letters, digits, hyphens).
fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && domain.parse::<IpAddr>().is_err()
}

/// Parses an IP address, tolerating whitespace and `[...]` around IPv6.
pub fn parse_ip(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let text = text
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or(text);
    text.parse().ok()
}

/// Random password from an alphabet without look-alike characters.
pub fn generate_password(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan(_: bool) -> Option<IpAddr> {
        Some("192.168.1.50".parse().unwrap())
    }

    #[test]
    fn defaults_are_valid_and_random() {
        let a = Config::default();
        let b = Config::default();
        assert!(a.validate().is_ok());
        assert_eq!(a.password.len(), GENERATED_PASSWORD_LEN);
        assert_ne!(a.password, b.password);
    }

    #[test]
    fn resolve_uses_detected_lan_ip() {
        let rc = Config::default().resolve_with(lan).unwrap();
        assert_eq!(rc.relay_ip, "192.168.1.50".parse::<IpAddr>().unwrap());
        assert!(rc.relay_ip_auto);
        assert_eq!(rc.relay_ports, None);
        assert_eq!(rc.shared_secret, None);
    }

    #[test]
    fn explicit_listen_ip_becomes_relay_ip() {
        let cfg = Config {
            listen_address: "10.0.0.7".into(),
            ..Config::default()
        };
        let rc = cfg.resolve_with(|_| None).unwrap();
        assert_eq!(rc.relay_ip, "10.0.0.7".parse::<IpAddr>().unwrap());
        assert!(!rc.relay_ip_auto);
    }

    #[test]
    fn public_ip_overrides_detection() {
        let cfg = Config {
            public_ip: " 203.0.113.9 ".into(),
            ..Config::default()
        };
        let rc = cfg.resolve_with(lan).unwrap();
        assert_eq!(rc.relay_ip, "203.0.113.9".parse::<IpAddr>().unwrap());
        assert!(!rc.relay_ip_auto);
    }

    #[test]
    fn detection_failure_is_reported() {
        let e = Config::default().resolve_with(|_| None).unwrap_err();
        assert_eq!(e.field, Field::PublicIp);
    }

    #[test]
    fn invalid_values_are_rejected() {
        let base = Config::default();
        let cases: Vec<(Config, Field)> = vec![
            (
                Config {
                    listen_address: "nope".into(),
                    ..base.clone()
                },
                Field::ListenAddress,
            ),
            (
                Config {
                    port: 0,
                    ..base.clone()
                },
                Field::Port,
            ),
            (
                Config {
                    public_ip: "1.2.3".into(),
                    ..base.clone()
                },
                Field::PublicIp,
            ),
            (
                Config {
                    public_ip: "0.0.0.0".into(),
                    ..base.clone()
                },
                Field::PublicIp,
            ),
            (
                Config {
                    public_ip: "2001:db8::1".into(),
                    ..base.clone()
                },
                Field::PublicIp,
            ),
            (
                Config {
                    username: "  ".into(),
                    ..base.clone()
                },
                Field::Username,
            ),
            (
                Config {
                    password: String::new(),
                    ..base.clone()
                },
                Field::Password,
            ),
            (
                Config {
                    realm: String::new(),
                    ..base.clone()
                },
                Field::Realm,
            ),
            (
                Config {
                    relay_port_min: 50000,
                    relay_port_max: 0,
                    ..base.clone()
                },
                Field::RelayPorts,
            ),
            (
                Config {
                    relay_port_min: 50010,
                    relay_port_max: 50000,
                    ..base.clone()
                },
                Field::RelayPorts,
            ),
            (
                Config {
                    relay_port_min: 3000,
                    relay_port_max: 4000,
                    ..base.clone()
                },
                Field::RelayPorts,
            ),
            (
                Config {
                    shared_secret: "short".into(),
                    ..base.clone()
                },
                Field::SharedSecret,
            ),
            (
                Config {
                    tls_cert: "cert.pem".into(),
                    ..base.clone()
                },
                Field::Tls,
            ),
            (
                Config {
                    tls_cert: "cert.pem".into(),
                    tls_key: "key.pem".into(),
                    tls_port: DEFAULT_PORT,
                    ..base.clone()
                },
                Field::Tls,
            ),
            (
                Config {
                    domain: "https://turn.example.com".into(),
                    ..base.clone()
                },
                Field::Domain,
            ),
            (
                Config {
                    domain: "192.168.1.1".into(),
                    ..base.clone()
                },
                Field::Domain,
            ),
        ];
        for (cfg, field) in cases {
            assert_eq!(cfg.validate().unwrap_err().field, field, "{cfg:?}");
        }

        // TLS on its own port, without TCP on the main one, and a domain.
        let tls = Config {
            tls_cert: " cert.pem ".into(),
            tls_key: "key.pem".into(),
            domain: "Turn.Example.com".into(),
            ..base.clone()
        };
        let rc = tls
            .resolve_with(|_| Some("10.0.0.2".parse().unwrap()))
            .unwrap();
        let settings = rc.tls.unwrap();
        assert_eq!(
            (settings.port, settings.cert),
            (DEFAULT_TLS_PORT, "cert.pem".into())
        );
        assert_eq!(rc.domain.as_deref(), Some("turn.example.com"));
        assert!(rc.tcp);
        let same_port_no_tcp = Config {
            tcp: false,
            tls_port: DEFAULT_PORT,
            ..tls
        };
        assert!(same_port_no_tcp.validate().is_ok());
    }

    #[test]
    fn relay_range_and_secret_resolve() {
        let cfg = Config {
            relay_port_min: 49160,
            relay_port_max: 49200,
            shared_secret: "  super-secret-value ".into(),
            ..Config::default()
        };
        let rc = cfg.resolve_with(lan).unwrap();
        assert_eq!(rc.relay_ports, Some((49160, 49200)));
        assert_eq!(rc.shared_secret.as_deref(), Some("super-secret-value"));
    }

    #[test]
    fn ipv6_listen_and_brackets() {
        let cfg = Config {
            listen_address: "[::1]".into(),
            ..Config::default()
        };
        let rc = cfg.resolve_with(|_| None).unwrap();
        assert_eq!(rc.relay_ip, "::1".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn toml_roundtrip_and_partial_files() {
        let cfg = Config::default();
        assert_eq!(Config::from_toml(&cfg.to_toml()).unwrap(), cfg);

        let partial = Config::from_toml("port = 5000\nusername = \"alice\"").unwrap();
        assert_eq!(partial.port, 5000);
        assert_eq!(partial.yourfile_mode, RelayMode::Alongside);
        assert_eq!(partial.yourfile_url, DEFAULT_APP_URL);
        let mode = Config::from_toml("yourfile_mode = \"always\"").unwrap();
        assert_eq!(mode.yourfile_mode, RelayMode::Always);
        assert_eq!(partial.username, "alice");
        assert_eq!(partial.listen_address, DEFAULT_LISTEN_ADDRESS);
        assert!(!partial.password.is_empty());
    }

    #[test]
    fn users_api_and_peer_rules() {
        let user = |name: &str, password: &str| User {
            name: name.into(),
            password: password.into(),
        };
        let mut cfg = Config {
            users: vec![user("phone", "pw-1"), user(" laptop ", "pw:2 with spaces")],
            lan_peers: LanPeers::Deny,
            api_listen: "127.0.0.1:3480".into(),
            log_dir: "/var/log/yourturn".into(),
            ..Config::default()
        };
        // Survives the settings file, as [[users]] tables.
        let text = cfg.to_toml();
        assert!(text.contains("[[users]]"), "{text}");
        assert!(text.contains("lan_peers = \"deny\""), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap(), cfg);
        // Old files without the new settings still load.
        let old = Config::from_toml("port = 5000").unwrap();
        assert!(old.users.is_empty() && old.api_listen.is_empty());
        assert_eq!(old.lan_peers, LanPeers::Auto);

        let rc = cfg
            .resolve_with(|_| Some("192.168.1.5".parse().unwrap()))
            .unwrap();
        assert_eq!(
            rc.users,
            [
                ("phone".to_owned(), "pw-1".to_owned()),
                ("laptop".to_owned(), "pw:2 with spaces".to_owned())
            ]
        );
        assert_eq!(rc.lan_peers, LanPeers::Deny);
        let api = rc.api.expect("the API is on");
        assert_eq!(api.listen.port(), 3480);
        assert_eq!(api.token, None);

        // Two users can't share a name, not even with the main one.
        cfg.users.push(user("phone", "x"));
        assert_eq!(cfg.validate().unwrap_err().field, Field::Users);
        cfg.users.pop();
        cfg.users.push(user(&cfg.username.clone(), "x"));
        assert_eq!(cfg.validate().unwrap_err().field, Field::Users);
        cfg.users.pop();
        cfg.users.push(user("tablet", ""));
        assert_eq!(cfg.validate().unwrap_err().field, Field::Users);
        cfg.users.pop();
        assert!(cfg.validate().is_ok());

        // Away from this computer, the API needs a token, and one that
        // can't be found by trying.
        cfg.api_listen = "0.0.0.0:3480".into();
        assert_eq!(cfg.validate().unwrap_err().field, Field::Api);
        cfg.api_token = "short-token".into();
        assert_eq!(cfg.validate().unwrap_err().field, Field::Api);
        cfg.api_token = "a-long-token-1234".into();
        let rc = cfg
            .resolve_with(|_| Some("192.168.1.5".parse().unwrap()))
            .unwrap();
        assert_eq!(rc.api.unwrap().token.as_deref(), Some("a-long-token-1234"));
        // It works, but its owner is told that the token travels in the
        // clear.
        assert!(rc.warnings.iter().any(|w| w.contains("unencrypted")));
        // On this computer a short token will do.
        cfg.api_listen = "127.0.0.1:3480".into();
        cfg.api_token = "x".into();
        assert!(cfg.validate().is_ok());
        cfg.api_listen = "not an address".into();
        assert_eq!(cfg.validate().unwrap_err().field, Field::Api);
    }

    #[test]
    fn peer_lists_and_limits() {
        let mut cfg = Config {
            allowed_peers: vec!["192.168.7.0/24".into(), " 203.0.113.9:10000-20000 ".into()],
            denied_peers: vec!["198.51.100.0/24".into(), String::new()],
            max_sessions: 300,
            max_sessions_per_user: 4,
            ..Config::default()
        };
        let text = cfg.to_toml();
        assert!(
            text.contains("allowed_peers = [") && text.contains("max_sessions = 300"),
            "{text}"
        );
        assert_eq!(Config::from_toml_strict(&text).unwrap(), cfg);
        let rc = cfg
            .resolve_with(|_| Some("192.168.1.5".parse().unwrap()))
            .unwrap();
        assert_eq!(rc.allowed_peers.len(), 2);
        assert_eq!(rc.denied_peers.len(), 1, "empty entries are skipped");
        assert!(rc.allowed_peers[1].contains("203.0.113.9:15000".parse().unwrap()));
        assert_eq!(rc.max_sessions, Some(300));
        assert_eq!(
            (rc.max_sessions_per_ip, rc.max_sessions_per_user),
            (DEFAULT_MAX_SESSIONS_PER_IP as usize, 4)
        );
        assert_eq!(rc.max_failed_logins, DEFAULT_MAX_FAILED_LOGINS);
        // Automatic unless set.
        let rc = Config::default()
            .resolve_with(|_| Some("192.168.1.5".parse().unwrap()))
            .unwrap();
        assert_eq!(rc.max_sessions, None);
        assert!(rc.allowed_peers.is_empty() && rc.denied_peers.is_empty());

        cfg.denied_peers.push("example.com".into());
        let error = cfg.validate().unwrap_err();
        assert_eq!(error.field, Field::Peers);
        assert!(error.message.contains("denied_peers"), "{error}");
        assert!(error.message.contains("example.com"), "{error}");
    }

    #[test]
    fn weak_secrets_are_pointed_out() {
        let user = |name: &str, password: &str| User {
            name: name.into(),
            password: password.into(),
        };
        assert!(Config::default().warnings().is_empty());
        let cfg = Config {
            password: "1234".into(),
            users: vec![user("phone", "x"), user("laptop", "long-enough-password")],
            shared_secret: "eight-ch".into(),
            ..Config::default()
        };
        // Still accepted: it is the owner's server.
        assert!(cfg.validate().is_ok());
        let warnings = cfg.warnings();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].contains("\"yourturn\""), "{warnings:?}");
        assert!(warnings[1].contains("phone") && !warnings[1].contains("laptop"));
        assert!(warnings[2].contains("shared secret"));
        // No warning repeats a secret.
        assert!(!warnings
            .iter()
            .any(|w| w.contains("1234") || w.contains("eight-ch")));
    }

    #[test]
    fn a_misspelled_setting_is_an_error() {
        for (text, expect) in [
            ("lan_peer = \"deny\"", "did you mean `lan_peers`?"),
            ("api_tokn = \"x\"", "did you mean `api_token`?"),
            ("Port = 3479", "did you mean `port`?"),
            ("max-sessions = 10", "did you mean `max_sessions`?"),
            (
                "[[user]]\nname = \"a\"\npassword = \"b\"",
                "did you mean `users`?",
            ),
            (
                "[[users]]\nname = \"a\"\npasword = \"b\"",
                "`pasword` of a user",
            ),
            (
                "something_else_entirely = 1",
                "unknown setting `something_else_entirely`",
            ),
            ("port = 70000", "70000"),
            ("tcp = \"yes\"", "tcp"),
            ("this is = = not toml", "expected"),
        ] {
            let error = Config::from_toml_strict(text).unwrap_err();
            assert!(error.contains(expect), "{text:?} -> {error}");
        }
        assert!(Config::from_toml_strict("port = 3479\nlan_peers = \"deny\"").is_ok());
        assert!(Config::from_toml_strict("").is_ok());
    }

    #[test]
    fn what_can_be_read_of_a_file_with_mistakes_is_kept() {
        let text = "port = 70000\nusername = \"alice\"\npassword = \"keep-this-password\"\n\
                    lan_peer = \"deny\"\nlisten_address = \"127.0.0.1\"\ntcp = \"yes\"\n\
                    [[users]]\nname = \"phone\"\npassword = \"pw-1\"\n";
        let (config, problems) = Config::salvage(text).unwrap();
        assert_eq!(config.username, "alice");
        assert_eq!(config.password, "keep-this-password");
        assert_eq!(config.listen_address, "127.0.0.1");
        assert_eq!(config.users.len(), 1);
        // What could not be used is back at its default, and said.
        assert_eq!(config.port, DEFAULT_PORT);
        assert!(config.tcp);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("`lan_peer`")));
        assert!(problems.iter().any(|p| p.contains("`port`")));
        assert!(problems.iter().any(|p| p.contains("`tcp`")));
        // A good file has no problems.
        let good = Config::default();
        assert_eq!(
            Config::salvage(&good.to_toml()).unwrap(),
            (good, Vec::new())
        );
        assert!(Config::salvage("this is = = not toml").is_none());
    }

    #[test]
    fn automatic_addresses_cover_every_network() {
        let local = |interface: &str, ip: &str| LocalAddress {
            interface: interface.into(),
            ip: ip.parse().unwrap(),
            is_virtual: false,
            prefix: 24,
        };
        let book = || {
            AddressBook::new(
                "192.168.43.1".parse().unwrap(),
                vec![local("ap0", "192.168.43.1"), local("wlan0", "192.168.1.23")],
            )
        };
        let rc = Config::default()
            .resolve_with_book(|_| Some(book()))
            .unwrap();
        assert!(rc.relay_ip_auto);
        assert_eq!(rc.address_book(), book());
        assert_eq!(rc.extra_ips, ["192.168.1.23".parse::<IpAddr>().unwrap()]);

        // A chosen address is the only one, for everybody.
        for cfg in [
            Config {
                public_ip: "203.0.113.9".into(),
                ..Config::default()
            },
            Config {
                listen_address: "192.168.1.23".into(),
                ..Config::default()
            },
        ] {
            let rc = cfg.resolve_with_book(|_| Some(book())).unwrap();
            assert!(!rc.relay_ip_auto);
            assert!(rc.extra_ips.is_empty() && rc.local_nets.is_empty());
        }
    }

    #[test]
    fn load_or_create_persists_and_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("yourturn-test-{}", generate_password(8)));
        let path = dir.join("config.toml");

        let first = Config::load_or_create(&path).unwrap();
        assert!(first.created);
        let second = Config::load_or_create(&path).unwrap();
        assert!(!second.created);
        assert_eq!(
            first.config, second.config,
            "password must be stable across loads"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only its owner reads the file");
        }

        // A mistake in the file is said, and the file stays as it is: no
        // new password, no other settings.
        for mistake in [
            "port = 70000\n",
            "lan_peer = \"deny\"\n",
            "this is = = not toml",
        ] {
            let text = format!("{}{mistake}", first.config.to_toml());
            fs::write(&path, &text).unwrap();
            let error = format!("{:#}", Config::load_or_create(&path).unwrap_err());
            assert!(error.contains("has a mistake in it"), "{error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert!(!path.with_extension("toml.bak").exists());
        }

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_apps_repair_a_file_and_keep_the_original() {
        let dir = std::env::temp_dir().join(format!("yourturn-test-{}", generate_password(8)));
        let path = dir.join("config.toml");
        let backup = path.with_extension("toml.bak");

        let first = Config::load_or_repair(&path).unwrap();
        assert!(first.created && first.warning.is_none());
        assert_eq!(Config::load_or_repair(&path).unwrap().config, first.config);
        assert!(!backup.exists());

        let text = format!(
            "{}port = 70000\n",
            first.config.to_toml().replace("port = 3478\n", "")
        );
        fs::write(&path, &text).unwrap();
        let repaired = Config::load_or_repair(&path).unwrap();
        let warning = repaired.warning.expect("the mistake is said");
        assert!(warning.contains("`port`"), "{warning}");
        // Everything else is as it was, the password included.
        assert_eq!(repaired.config, first.config);
        assert_eq!(fs::read_to_string(&backup).unwrap(), text);
        // The file is right again: said once, and the command line reads it.
        let again = Config::load_or_repair(&path).unwrap();
        assert!(again.warning.is_none());
        assert_eq!(Config::load_or_create(&path).unwrap().config, first.config);

        // Nothing readable at all: defaults, and still a copy of the file.
        fs::write(&path, "this is = = not toml").unwrap();
        let recovered = Config::load_or_repair(&path).unwrap();
        assert!(recovered.warning.is_some());
        assert!(recovered.config.validate().is_ok());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "this is = = not toml");

        let _ = fs::remove_dir_all(dir);
    }
}
