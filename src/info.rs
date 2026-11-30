//! Connection details shown to the user and copied into WebRTC apps.

use std::net::{IpAddr, SocketAddr};

use serde_json::json;

use crate::config::RuntimeConfig;
use crate::net::url_host;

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

    pub fn turn_url(&self) -> String {
        format!("turn:{}?transport=udp", self.address())
    }

    pub fn stun_url(&self) -> String {
        format!("stun:{}", self.address())
    }

    /// Value for `RTCConfiguration.iceServers`, pretty-printed JSON.
    pub fn ice_servers_json(&self) -> String {
        let value = json!([
            { "urls": self.stun_url() },
            {
                "urls": self.turn_url(),
                "username": self.username,
                "credential": self.password,
            }
        ]);
        serde_json::to_string_pretty(&value).expect("valid JSON")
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
    }
}
