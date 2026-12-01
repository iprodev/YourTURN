//! Connection details shown to the user and copied into WebRTC apps.

use std::net::{IpAddr, SocketAddr};

use serde_json::json;

use crate::config::RuntimeConfig;
use crate::net::{self, url_host, LocalAddress};

/// Everything a WebRTC client needs to use the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// Address the server is bound to.
    pub listen_addr: SocketAddr,
    /// Address clients connect to and that relays are advertised on.
    pub relay_ip: IpAddr,
    pub relay_ip_auto: bool,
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

    /// `host:port` that clients connect to.
    pub fn address(&self) -> String {
        format!("{}:{}", url_host(&self.relay_ip), self.port())
    }

    /// TURN over UDP, the main URL.
    pub fn turn_url(&self) -> String {
        format!("turn:{}?transport=udp", self.address())
    }

    /// TURN over TCP, if it is on.
    pub fn turn_tcp_url(&self) -> Option<String> {
        self.tcp
            .then(|| format!("turn:{}?transport=tcp", self.address()))
    }

    /// TURN over TLS, if it is on. Uses the domain (which the certificate
    /// must match) or else the relay IP.
    pub fn turns_url(&self) -> Option<String> {
        let port = self.tls_port?;
        let host = match &self.domain {
            Some(domain) => domain.clone(),
            None => url_host(&self.relay_ip),
        };
        Some(format!("turns:{host}:{port}?transport=tcp"))
    }

    /// Every TURN URL, UDP first.
    pub fn turn_urls(&self) -> Vec<String> {
        std::iter::once(self.turn_url())
            .chain(self.turn_tcp_url())
            .chain(self.turns_url())
            .collect()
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

    /// Value for `RTCConfiguration.iceServers`, pretty-printed JSON.
    pub fn ice_servers_json(&self) -> String {
        let urls = self.turn_urls();
        let turn_urls = if urls.len() == 1 {
            json!(urls[0])
        } else {
            json!(urls)
        };
        let value = json!([
            { "urls": self.stun_url() },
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
        let mut out = String::new();
        let row = |out: &mut String, k: &str, v: &str| out.push_str(&format!("  {k:<11} {v}\n"));
        row(
            &mut out,
            "Listening",
            &format!("{} (UDP)", self.listen_addr),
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
        row(&mut out, "Password", &self.password);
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
        };
        assert!(i.port_forwarding_hint(&[own]).is_none());
        i.relay_ports = Some((49152, 49200));
        assert!(i.port_forwarding_hint(&[]).is_none());
    }
}
