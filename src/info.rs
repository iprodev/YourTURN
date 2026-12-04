//! Connection details shown to the user and copied into WebRTC apps.

use std::net::{IpAddr, SocketAddr};

use serde_json::json;

use crate::config::RuntimeConfig;
use crate::net::{self, url_host, AddressBook, LocalAddress};

/// Most addresses a yourfile.here setup link can carry.
pub const MAX_LINK_URLS: usize = 4;

/// Everything a WebRTC client needs to use the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// Address the server is bound to.
    pub listen_addr: SocketAddr,
    /// Address clients connect to and that relays are advertised on.
    pub relay_ip: IpAddr,
    pub relay_ip_auto: bool,
    /// This device's addresses on other networks, served at the same time.
    pub extra_ips: Vec<IpAddr>,
    pub username: String,
    pub password: String,
    pub realm: String,
    pub relay_ports: Option<(u16, u16)>,
    /// Time-limited credentials are accepted as well.
    pub shared_secret_enabled: bool,
    /// TURN over TCP on the main port.
    pub tcp: bool,
    /// TCP port of TURN over TLS, if it is on.
    pub tls_port: Option<u16>,
    /// Host name for `turns:` URLs.
    pub domain: Option<String>,
}

impl ServerInfo {
    pub fn new(cfg: &RuntimeConfig, listen_addr: SocketAddr) -> Self {
        Self {
            listen_addr,
            relay_ip: cfg.relay_ip,
            relay_ip_auto: cfg.relay_ip_auto,
            extra_ips: cfg.extra_ips.clone(),
            username: cfg.username.clone(),
            password: cfg.password.clone(),
            realm: cfg.realm.clone(),
            relay_ports: cfg.relay_ports,
            shared_secret_enabled: cfg.shared_secret.is_some(),
            tcp: cfg.tcp,
            tls_port: cfg.tls.as_ref().map(|t| t.port),
            domain: cfg.domain.clone(),
        }
    }

    /// Info for settings that are not running yet.
    pub fn preview(cfg: &RuntimeConfig) -> Self {
        Self::new(cfg, SocketAddr::new(cfg.listen_ip, cfg.port))
    }

    pub fn port(&self) -> u16 {
        self.listen_addr.port()
    }

    /// The same server on other addresses: the device moved to another
    /// network, or joined a second one.
    pub fn with_addresses(&self, book: &AddressBook) -> Self {
        Self {
            relay_ip: book.primary,
            extra_ips: book.extras.clone(),
            ..self.clone()
        }
    }

    /// The same server for another of its users.
    pub fn for_user(&self, username: &str, password: &str) -> Self {
        Self {
            username: username.to_owned(),
            password: password.to_owned(),
            ..self.clone()
        }
    }

    /// Every announced address, the main one first.
    pub fn addresses(&self) -> Vec<IpAddr> {
        std::iter::once(self.relay_ip)
            .chain(self.extra_ips.iter().copied())
            .collect()
    }

    /// `host:port` that clients connect to.
    pub fn address(&self) -> String {
        self.address_on(&self.relay_ip)
    }

    fn address_on(&self, ip: &IpAddr) -> String {
        format!("{}:{}", url_host(ip), self.port())
    }

    /// TURN over UDP, the main URL.
    pub fn turn_url(&self) -> String {
        self.udp_url(&self.relay_ip)
    }

    fn udp_url(&self, ip: &IpAddr) -> String {
        format!("turn:{}?transport=udp", self.address_on(ip))
    }

    /// TURN over TCP, if it is on.
    pub fn turn_tcp_url(&self) -> Option<String> {
        self.tcp_url(&self.relay_ip)
    }

    fn tcp_url(&self, ip: &IpAddr) -> Option<String> {
        self.tcp
            .then(|| format!("turn:{}?transport=tcp", self.address_on(ip)))
    }

    /// TURN over TLS, if it is on. Uses the domain (which the certificate
    /// must match) or else the relay IP.
    pub fn turns_url(&self) -> Option<String> {
        self.tls_url(&self.relay_ip)
    }

    fn tls_url(&self, ip: &IpAddr) -> Option<String> {
        let port = self.tls_port?;
        let host = match &self.domain {
            Some(domain) => domain.clone(),
            None => url_host(ip),
        };
        Some(format!("turns:{host}:{port}?transport=tcp"))
    }

    /// Every TURN URL. The main address comes first with all its
    /// transports (UDP, TCP, TLS); then the other addresses, UDP before
    /// TCP before TLS. A client tries them all and uses what it reaches.
    pub fn turn_urls(&self) -> Vec<String> {
        let mut urls: Vec<String> = std::iter::once(self.turn_url())
            .chain(self.turn_tcp_url())
            .chain(self.turns_url())
            .collect();
        urls.extend(self.extra_ips.iter().map(|ip| self.udp_url(ip)));
        urls.extend(self.extra_ips.iter().filter_map(|ip| self.tcp_url(ip)));
        if self.domain.is_none() {
            urls.extend(self.extra_ips.iter().filter_map(|ip| self.tls_url(ip)));
        }
        urls
    }

    /// The URLs for a yourfile.here setup link, which carries at most
    /// [`MAX_LINK_URLS`]: the first ones of [`ServerInfo::turn_urls`].
    pub fn link_urls(&self) -> Vec<String> {
        let mut urls = self.turn_urls();
        urls.truncate(MAX_LINK_URLS);
        urls
    }

    /// `UDP + TCP + TLS`: the transports clients can use.
    pub fn transports(&self) -> String {
        let mut text = String::from("UDP");
        if self.tcp {
            text.push_str(" + TCP");
        }
        if self.tls_port.is_some() {
            text.push_str(" + TLS");
        }
        text
    }

    pub fn stun_url(&self) -> String {
        format!("stun:{}", self.address())
    }

    /// The STUN URL of every announced address.
    pub fn stun_urls(&self) -> Vec<String> {
        self.addresses()
            .iter()
            .map(|ip| format!("stun:{}", self.address_on(ip)))
            .collect()
    }

    /// Value for `RTCConfiguration.iceServers`, pretty-printed JSON.
    pub fn ice_servers_json(&self) -> String {
        // One URL is a plain string, several are a list.
        let one_or_list = |urls: Vec<String>| {
            if urls.len() == 1 {
                json!(urls[0])
            } else {
                json!(urls)
            }
        };
        let turn_urls = one_or_list(self.turn_urls());
        let value = json!([
            { "urls": one_or_list(self.stun_urls()) },
            {
                "urls": turn_urls,
                "username": self.username,
                "credential": self.password,
            }
        ]);
        serde_json::to_string_pretty(&value).expect("valid JSON")
    }

    /// A warning when this server is probably behind a router with port
    /// forwarding but its relay ports are not limited: then they are random
    /// and can't be forwarded. `local` are this device's addresses.
    pub fn port_forwarding_hint(&self, local: &[LocalAddress]) -> Option<String> {
        let ip = self.relay_ip;
        if self.relay_ports.is_some()
            || ip.is_loopback()
            || net::is_private(&ip)
            || local.iter().any(|a| a.ip == ip)
        {
            return None;
        }
        let mut ports = format!("UDP {}", self.port());
        if self.tcp {
            ports.push_str(&format!(", TCP {}", self.port()));
        }
        if let Some(tls) = self.tls_port {
            ports.push_str(&format!(", TCP {tls}"));
        }
        Some(format!(
            "{ip} is not an address of this device, so it is probably behind a router. \
             Forward {ports} to this device there, and also limit the relay ports in \
             Settings and forward that UDP range: until then relay ports are random. \
             (Not needed on cloud servers that pass every port through.)"
        ))
    }

    /// Ready-to-paste JavaScript.
    pub fn js_snippet(&self) -> String {
        let servers = self
            .ice_servers_json()
            .lines()
            .collect::<Vec<_>>()
            .join("\n  ");
        format!("const pc = new RTCPeerConnection({{\n  iceServers: {servers},\n}});")
    }

    /// Multi-line, human-readable summary (CLI output and "Copy all").
    pub fn summary(&self) -> String {
        self.summary_with(&self.password)
    }

    /// The summary for places that keep what is printed there (the journal
    /// of a service, the log of a container): without the password.
    pub fn summary_without_password(&self) -> String {
        self.summary_with("(not shown here)")
    }

    fn summary_with(&self, password: &str) -> String {
        let mut out = String::new();
        let row = |out: &mut String, k: &str, v: &str| out.push_str(&format!("  {k:<11} {v}\n"));
        row(
            &mut out,
            "Listening",
            &format!(
                "{} ({})",
                self.listen_addr,
                if self.tcp { "UDP + TCP" } else { "UDP" }
            ),
        );
        row(
            &mut out,
            "Relay IP",
            &format!(
                "{}{}",
                self.relay_ip,
                if self.relay_ip_auto {
                    " (auto-detected)"
                } else {
                    ""
                }
            ),
        );
        if !self.extra_ips.is_empty() {
            let ips: Vec<String> = self.extra_ips.iter().map(ToString::to_string).collect();
            row(
                &mut out,
                "Also on",
                &format!(
                    "{} (each device is served on its own network)",
                    ips.join(", ")
                ),
            );
        }
        if let Some((min, max)) = self.relay_ports {
            row(&mut out, "Relay ports", &format!("{min}-{max} (UDP)"));
        }
        row(&mut out, "TURN URL", &self.turn_url());
        if let Some(url) = self.turn_tcp_url() {
            row(&mut out, "TURN (TCP)", &url);
        }
        if let Some(url) = self.turns_url() {
            row(&mut out, "TURN (TLS)", &url);
        }
        row(&mut out, "STUN URL", &self.stun_url());
        row(&mut out, "Username", &self.username);
        row(&mut out, "Password", password);
        row(&mut out, "Realm", &self.realm);
        if self.shared_secret_enabled {
            row(
                &mut out,
                "REST auth",
                "enabled (time-limited credentials accepted)",
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn info(listen: &str) -> ServerInfo {
        let cfg = Config {
            listen_address: listen.into(),
            username: "u".into(),
            password: "p".into(),
            ..Config::default()
        }
        .resolve_with(|_| Some("192.168.1.5".parse().unwrap()))
        .unwrap();
        ServerInfo::preview(&cfg)
    }

    #[test]
    fn urls_and_json() {
        let i = info("0.0.0.0");
        assert_eq!(i.turn_url(), "turn:192.168.1.5:3478?transport=udp");
        assert_eq!(i.stun_url(), "stun:192.168.1.5:3478");
        let v: serde_json::Value = serde_json::from_str(&i.ice_servers_json()).unwrap();
        assert_eq!(v[1]["username"], "u");
        assert_eq!(v[1]["credential"], "p");
        assert!(i
            .js_snippet()
            .starts_with("const pc = new RTCPeerConnection({"));
        assert!(i.summary().contains("auto-detected"));
    }

    #[test]
    fn ipv6_urls() {
        let i = info("::1");
        assert_eq!(i.turn_url(), "turn:[::1]:3478?transport=udp");
        assert_eq!(
            i.turn_tcp_url().as_deref(),
            Some("turn:[::1]:3478?transport=tcp")
        );
    }

    #[test]
    fn tcp_and_tls_urls() {
        let mut i = info("0.0.0.0");
        assert_eq!(
            i.turn_urls(),
            [
                "turn:192.168.1.5:3478?transport=udp",
                "turn:192.168.1.5:3478?transport=tcp"
            ]
        );
        i.tls_port = Some(5349);
        assert_eq!(
            i.turns_url().as_deref(),
            Some("turns:192.168.1.5:5349?transport=tcp")
        );
        i.domain = Some("turn.example.com".into());
        i.tcp = false;
        assert_eq!(
            i.turn_urls(),
            [
                "turn:192.168.1.5:3478?transport=udp",
                "turns:turn.example.com:5349?transport=tcp"
            ]
        );
        let v: serde_json::Value = serde_json::from_str(&i.ice_servers_json()).unwrap();
        assert_eq!(v[1]["urls"].as_array().unwrap().len(), 2);
        assert!(i.summary().contains("turns:turn.example.com:5349"));

        // UDP only: a plain string, as before.
        i.tls_port = None;
        let v: serde_json::Value = serde_json::from_str(&i.ice_servers_json()).unwrap();
        assert_eq!(v[1]["urls"], "turn:192.168.1.5:3478?transport=udp");
    }

    #[test]
    fn several_networks_at_once() {
        let mut i = info("0.0.0.0");
        i.extra_ips = vec!["192.168.43.1".parse().unwrap()];
        assert_eq!(
            i.turn_urls(),
            [
                "turn:192.168.1.5:3478?transport=udp",
                "turn:192.168.1.5:3478?transport=tcp",
                "turn:192.168.43.1:3478?transport=udp",
                "turn:192.168.43.1:3478?transport=tcp",
            ]
        );
        assert_eq!(i.link_urls(), i.turn_urls());
        let v: serde_json::Value = serde_json::from_str(&i.ice_servers_json()).unwrap();
        assert_eq!(v[0]["urls"].as_array().unwrap().len(), 2);
        assert_eq!(v[1]["urls"].as_array().unwrap().len(), 4);
        assert!(i.summary().contains("Also on"));

        // A link carries four addresses: the main one keeps all its
        // transports, the others get UDP first.
        i.extra_ips.push("10.0.0.7".parse().unwrap());
        i.tls_port = Some(5349);
        assert_eq!(
            i.link_urls(),
            [
                "turn:192.168.1.5:3478?transport=udp",
                "turn:192.168.1.5:3478?transport=tcp",
                "turns:192.168.1.5:5349?transport=tcp",
                "turn:192.168.43.1:3478?transport=udp",
            ]
        );
        assert_eq!(i.turn_urls().len(), 9);
        // With a domain there is one TLS address, whatever the network.
        i.domain = Some("turn.example.com".into());
        assert_eq!(i.turn_urls().len(), 7);

        // Moving to another network keeps everything else.
        let moved = i.with_addresses(&AddressBook::fixed("172.16.0.9".parse().unwrap()));
        assert_eq!(moved.turn_url(), "turn:172.16.0.9:3478?transport=udp");
        assert!(moved.extra_ips.is_empty());
        assert_eq!(moved.username, "u");
        let bob = i.for_user("bob", "pw");
        assert_eq!(
            (bob.username.as_str(), bob.password.as_str()),
            ("bob", "pw")
        );
        assert_eq!(bob.turn_urls(), i.turn_urls());
    }

    #[test]
    fn port_forwarding_hint() {
        let mut i = info("0.0.0.0");
        // A LAN address needs no forwarding.
        assert!(i.port_forwarding_hint(&[]).is_none());
        // A public address this device doesn't have: behind a router.
        i.relay_ip = "203.0.113.9".parse().unwrap();
        let hint = i.port_forwarding_hint(&[]).unwrap();
        assert!(hint.contains("UDP 3478, TCP 3478"), "{hint}");
        // Not with a relay port range, nor when the device owns the address.
        let own = LocalAddress {
            interface: "eth0".into(),
            ip: i.relay_ip,
            is_virtual: false,
            prefix: 24,
        };
        assert!(i.port_forwarding_hint(&[own]).is_none());
        i.relay_ports = Some((49152, 49200));
        assert!(i.port_forwarding_hint(&[]).is_none());
    }
}
