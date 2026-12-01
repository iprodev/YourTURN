//! Setup links for [yourfile.here](https://yourfile.here): a link (and QR
//! code) that points yourfile.here at this relay.
//!
//! ```text
//! link    = <app address> + "/#device/relay=" + payload
//! payload = base64url(no padding) of {"u":[...],"n":"...","p":"...","m":"..."}
//! ```
//!
//! The link contains the password, so it is never written to the log.

use std::fmt;
use std::net::IpAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::info::ServerInfo;

/// The public yourfile.here app.
pub const DEFAULT_APP_URL: &str = "https://yourfile.here";

/// Path between the app address and the payload.
const LINK_PATH: &str = "/#device/relay=";

/// Limits yourfile.here accepts.
const MAX_ADDRESSES: usize = 4;
const MAX_CREDENTIAL_CHARS: usize = 256;

/// How yourfile.here should use the relay.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum RelayMode {
    /// Use this relay or yourfile.here's own when devices can't connect directly.
    #[default]
    Alongside,
    /// Use only this relay (never yourfile.here's own) when devices can't connect directly.
    Instead,
    /// Send everything through this relay, even when a direct connection is possible.
    Always,
}

impl RelayMode {
    pub const ALL: [RelayMode; 3] = [RelayMode::Alongside, RelayMode::Instead, RelayMode::Always];

    /// The value used in the link.
    pub fn as_str(self) -> &'static str {
        match self {
            RelayMode::Alongside => "alongside",
            RelayMode::Instead => "instead",
            RelayMode::Always => "always",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RelayMode::Alongside => "Alongside",
            RelayMode::Instead => "Instead",
            RelayMode::Always => "Always",
        }
    }

    /// One-line explanation shown next to the choice.
    pub fn description(self) -> &'static str {
        match self {
            RelayMode::Alongside => {
                "yourfile.here uses this relay or its own when devices can't connect directly."
            }
            RelayMode::Instead => {
                "When devices can't connect directly, yourfile.here uses this relay only, never its own."
            }
            RelayMode::Always => {
                "Everything goes through this relay, even when devices could connect directly. \
                 The other device doesn't see this one's address."
            }
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        RelayMode::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }
}

impl fmt::Display for RelayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why no link can be made. The messages are meant for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// No static username/password (time-limited credentials would expire).
    NoStaticCredentials,
    /// Username or password longer than yourfile.here accepts.
    CredentialTooLong,
    /// The relay address cannot be used by other devices.
    UnusableAddress(String),
    /// The address list is empty, too long or malformed.
    InvalidAddresses,
    /// The app address is not an http(s) URL.
    InvalidAppUrl,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkError::NoStaticCredentials => f.write_str(
                "No link: this relay has no static username and password. Time-limited \
                 credentials from the shared secret expire, so a link made from them would stop working.",
            ),
            LinkError::CredentialTooLong => f.write_str(
                "No link: yourfile.here accepts usernames and passwords of up to 256 characters. \
                 Choose a shorter one in Settings.",
            ),
            LinkError::UnusableAddress(ip) => write!(
                f,
                "No link: the relay address {ip} can't be reached by other devices. \
                 Set the Public IP in Settings."
            ),
            LinkError::InvalidAddresses => f.write_str("No link: the relay address is invalid."),
            LinkError::InvalidAppUrl => f.write_str(
                "No link: the yourfile.here address must start with https:// (or http://).",
            ),
        }
    }
}

impl std::error::Error for LinkError {}

/// The JSON inside the link. Field order matters: `u`, `n`, `p`, `m`.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Payload {
    pub u: Vec<String>,
    pub n: String,
    pub p: String,
    pub m: String,
}

/// Checks and normalizes the app address: http(s), no trailing slash.
pub fn normalize_app_url(app_url: &str) -> Result<String, LinkError> {
    let url = app_url.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or(LinkError::InvalidAppUrl)?;
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    if host.is_empty()
        || rest.contains('#')
        || rest.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(LinkError::InvalidAppUrl);
    }
    Ok(url.to_owned())
}

/// Builds a link from explicit values.
pub fn build_link(
    app_url: &str,
    turn_urls: &[String],
    username: &str,
    password: &str,
    mode: RelayMode,
) -> Result<String, LinkError> {
    let app = normalize_app_url(app_url)?;
    if turn_urls.is_empty()
        || turn_urls.len() > MAX_ADDRESSES
        || !turn_urls.iter().all(|u| valid_turn_url(u))
    {
        return Err(LinkError::InvalidAddresses);
    }
    if username.is_empty() || password.is_empty() {
        return Err(LinkError::NoStaticCredentials);
    }
    if username.chars().count() > MAX_CREDENTIAL_CHARS
        || password.chars().count() > MAX_CREDENTIAL_CHARS
    {
        return Err(LinkError::CredentialTooLong);
    }
    let payload = Payload {
        u: turn_urls.to_vec(),
        n: username.to_owned(),
        p: password.to_owned(),
        m: mode.as_str().to_owned(),
    };
    let json = serde_json::to_vec(&payload).expect("payload is serializable");
    Ok(format!("{app}{LINK_PATH}{}", URL_SAFE_NO_PAD.encode(json)))
}

/// Builds the link for a server: its TURN address (on the announced relay
/// IP) and its static credentials.
pub fn link_for(info: &ServerInfo, app_url: &str, mode: RelayMode) -> Result<String, LinkError> {
    if !reachable_by_others(&info.relay_ip) {
        return Err(LinkError::UnusableAddress(info.relay_ip.to_string()));
    }
    build_link(
        app_url,
        &info.turn_urls(),
        &info.username,
        &info.password,
        mode,
    )
}

/// Decodes the payload of a link (for tests and diagnostics).
pub fn decode_link(link: &str) -> Option<Payload> {
    let (_, encoded) = link.split_once(LINK_PATH)?;
    let json = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    serde_json::from_slice(&json).ok()
}

fn reachable_by_others(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_link_local(),
        // Link-local IPv6 needs a %zone, which a link can't carry.
        IpAddr::V6(v6) => !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80,
    }
}

/// `turn:`/`turns:` + host (IPv4, [IPv6] or name) + optional :port +
/// optional `?transport=udp|tcp`. No IPv6 zones.
fn valid_turn_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("turn:")
        .or_else(|| url.strip_prefix("turns:"))
    else {
        return false;
    };
    let (hostport, query) = match rest.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (rest, None),
    };
    if !matches!(query, None | Some("transport=udp") | Some("transport=tcp")) {
        return false;
    }
    let (host, port) = if let Some(after) = hostport.strip_prefix('[') {
        let Some((v6, tail)) = after.split_once(']') else {
            return false;
        };
        if v6.contains('%') || v6.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        (v6, tail.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0));
    let host_ok = !host.is_empty()
        && !host.contains('%')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    port_ok && host_ok
}

/// QR code modules of `text`: `(size, dark)` with `dark[y * size + x]`.
/// No quiet zone; callers add four light modules on every side.
pub fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    let size = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some((size, dark))
}

/// Width of the quiet zone around a QR code, in modules.
pub const QR_QUIET_ZONE: usize = 4;

/// The QR code as text with Unicode half blocks (two rows per line).
///
/// With `ansi` the colors are set explicitly (black on white), which looks
/// right on any terminal theme. Without it, light modules are drawn as
/// blocks, which is correct on dark terminals.
pub fn qr_terminal(text: &str, ansi: bool) -> Option<String> {
    let (size, dark) = qr_modules(text)?;
    let q = QR_QUIET_ZONE as isize;
    let total = size as isize + 2 * q;
    let is_dark = |x: isize, y: isize| {
        let (x, y) = (x - q, y - q);
        x >= 0
            && y >= 0
            && x < size as isize
            && y < size as isize
            && dark[y as usize * size + x as usize]
    };
    let mut out = String::new();
    let mut y = 0;
    while y < total {
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = y + 1 < total && is_dark(x, y + 1);
            if ansi {
                let fg = if top { 30 } else { 97 };
                let bg = if bottom { 40 } else { 107 };
                out.push_str(&format!("\x1b[{fg};{bg}m▀"));
            } else {
                out.push(match (top, bottom) {
                    (false, false) => '█',
                    (false, true) => '▀',
                    (true, false) => '▄',
                    (true, true) => ' ',
                });
            }
        }
        if ansi {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const VECTOR: &str = "https://yourfile.here/#device/relay=eyJ1IjpbInR1cm46MTkyLjE2OC4xLjEwOjM0Nzg_dHJhbnNwb3J0PXVkcCJdLCJuIjoib2ZmaWNlIiwicCI6Im9wZW4tc2VzYW1lIiwibSI6ImFsd2F5cyJ9";

    fn info(listen: &str, username: &str, password: &str) -> ServerInfo {
        let cfg = Config {
            listen_address: listen.into(),
            username: username.into(),
            password: password.into(),
            ..Config::default()
        };
        // Validation requires credentials; build the info directly when testing without them.
        let rc = Config {
            username: "x".into(),
            password: "y".into(),
            ..cfg.clone()
        }
        .resolve_with(|_| Some("192.168.1.10".parse().unwrap()))
        .unwrap();
        let mut info = ServerInfo::preview(&rc);
        info.username = cfg.username;
        info.password = cfg.password;
        // UDP only, like the test vector.
        info.tcp = false;
        info
    }

    #[test]
    fn links_carry_every_transport() {
        let mut i = info("0.0.0.0", "office", "open-sesame");
        i.tcp = true;
        i.tls_port = Some(5349);
        i.domain = Some("turn.example.com".into());
        let link = link_for(&i, DEFAULT_APP_URL, RelayMode::Instead).unwrap();
        let payload = decode_link(&link).unwrap();
        assert_eq!(
            payload.u,
            [
                "turn:192.168.1.10:3478?transport=udp",
                "turn:192.168.1.10:3478?transport=tcp",
                "turns:turn.example.com:5349?transport=tcp",
            ]
        );
    }

    #[test]
    fn matches_the_yourfile_here_test_vector() {
        let link = build_link(
            DEFAULT_APP_URL,
            &["turn:192.168.1.10:3478?transport=udp".to_owned()],
            "office",
            "open-sesame",
            RelayMode::Always,
        )
        .unwrap();
        assert_eq!(link, VECTOR);

        // The same link from a server's connection info.
        let link = link_for(
            &info("0.0.0.0", "office", "open-sesame"),
            DEFAULT_APP_URL,
            RelayMode::Always,
        );
        assert_eq!(link.unwrap(), VECTOR);
    }

    #[test]
    fn tricky_passwords_round_trip() {
        let password = r#"he said "open" \ sesame — ünïcødé ☕ 🔑 'quote'"#;
        let username = "Žofie \"the\" \\admin";
        let link = link_for(
            &info("0.0.0.0", username, password),
            DEFAULT_APP_URL,
            RelayMode::Alongside,
        )
        .unwrap();
        let payload = decode_link(&link).unwrap();
        assert_eq!(payload.p, password);
        assert_eq!(payload.n, username);
        assert_eq!(payload.m, "alongside");
        assert_eq!(link.matches('=').count(), 1, "no padding: {link}");
    }

    #[test]
    fn ipv6_addresses_are_bracketed() {
        let payload = decode_link(
            &link_for(
                &info("2001:db8::5", "u", "p"),
                DEFAULT_APP_URL,
                RelayMode::Instead,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            payload.u,
            vec!["turn:[2001:db8::5]:3478?transport=udp".to_owned()]
        );
        assert_eq!(payload.m, "instead");
    }

    #[test]
    fn no_static_credentials_means_no_link() {
        assert_eq!(
            link_for(
                &info("0.0.0.0", "", "secret"),
                DEFAULT_APP_URL,
                RelayMode::Alongside
            ),
            Err(LinkError::NoStaticCredentials)
        );
        assert_eq!(
            link_for(
                &info("0.0.0.0", "user", ""),
                DEFAULT_APP_URL,
                RelayMode::Alongside
            ),
            Err(LinkError::NoStaticCredentials)
        );
        let long = "x".repeat(257);
        assert_eq!(
            link_for(
                &info("0.0.0.0", "user", &long),
                DEFAULT_APP_URL,
                RelayMode::Alongside
            ),
            Err(LinkError::CredentialTooLong)
        );
        let max = "ü".repeat(256);
        assert!(link_for(
            &info("0.0.0.0", &max, &max),
            DEFAULT_APP_URL,
            RelayMode::Alongside
        )
        .is_ok());
    }

    #[test]
    fn unusable_addresses_and_urls() {
        assert!(matches!(
            link_for(
                &info("fe80::1", "u", "p"),
                DEFAULT_APP_URL,
                RelayMode::Alongside
            ),
            Err(LinkError::UnusableAddress(_))
        ));
        for bad in [
            "turn:fe80::1%eth0:3478",
            "stun:1.2.3.4",
            "turn:[fe80::1%25eth0]:3478",
            "turn:1.2.3.4?transport=tls",
            "turn:host:0",
        ] {
            assert!(!valid_turn_url(bad), "{bad}");
        }
        for good in [
            "turn:1.2.3.4",
            "turns:relay.example.com:5349?transport=tcp",
            "turn:[::1]:3478?transport=udp",
        ] {
            assert!(valid_turn_url(good), "{good}");
        }
        assert_eq!(
            normalize_app_url(" https://files.example.com/ ").unwrap(),
            "https://files.example.com"
        );
        assert_eq!(normalize_app_url("ftp://x"), Err(LinkError::InvalidAppUrl));
        assert_eq!(normalize_app_url("https://"), Err(LinkError::InvalidAppUrl));
        let five = vec!["turn:1.2.3.4".to_owned(); 5];
        assert_eq!(
            build_link(DEFAULT_APP_URL, &five, "u", "p", RelayMode::Always),
            Err(LinkError::InvalidAddresses)
        );
    }

    #[test]
    fn self_hosted_app_address() {
        let link = link_for(
            &info("0.0.0.0", "u", "p"),
            "https://share.example.org/",
            RelayMode::Alongside,
        )
        .unwrap();
        assert!(link.starts_with("https://share.example.org/#device/relay="));
    }

    #[test]
    fn modes_parse_and_serialize() {
        for m in RelayMode::ALL {
            assert_eq!(RelayMode::parse(m.as_str()), Some(m));
            assert_eq!(
                serde_json::to_string(&m).unwrap(),
                format!("\"{}\"", m.as_str())
            );
        }
        assert_eq!(RelayMode::default(), RelayMode::Alongside);
    }

    #[test]
    fn qr_code_renders() {
        let (size, dark) = qr_modules(VECTOR).unwrap();
        assert_eq!(dark.len(), size * size);
        let text = qr_terminal(VECTOR, false).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), (size + 2 * QR_QUIET_ZONE).div_ceil(2));
        assert_eq!(lines[0].chars().count(), size + 2 * QR_QUIET_ZONE);
        assert!(qr_terminal(VECTOR, true).unwrap().contains("\x1b[0m"));
    }
}
