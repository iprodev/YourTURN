//! Network helpers: local interface discovery, LAN IP detection and public IP
//! detection through public STUN servers.

use std::net::{IpAddr, SocketAddr, UdpSocket as StdUdpSocket};
use std::time::Duration;

use anyhow::{anyhow, Context as _};
use stun::message::{Getter, Message, BINDING_REQUEST};
use stun::xoraddr::XorMappedAddress;
use tokio::net::UdpSocket;

/// A local IP address and the interface it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAddress {
    pub interface: String,
    pub ip: IpAddr,
}

impl LocalAddress {
    /// Private (RFC 1918 / unique-local) addresses are the typical LAN ones.
    pub fn is_private(&self) -> bool {
        is_private(&self.ip)
    }
}

/// Lists usable local addresses: IPv4 first, private/LAN first, no loopback,
/// no IPv6 link-local addresses (those need a scope id and do not work in
/// TURN URLs).
pub fn local_addresses() -> Vec<LocalAddress> {
    let mut list: Vec<LocalAddress> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && !i.is_link_local())
        .filter(|i| match i.ip() {
            IpAddr::V4(v4) => !v4.is_unspecified(),
            IpAddr::V6(v6) => !v6.is_unspecified() && !is_ipv6_link_local(&v6),
        })
        .map(|i| LocalAddress {
            ip: i.ip(),
            interface: i.name,
        })
        .collect();
    list.sort_by_key(|a| (a.ip.is_ipv6(), !a.is_private()));
    list.dedup_by(|a, b| a.ip == b.ip);
    list
}

/// Detects the LAN address of this machine: the source address the OS would
/// use for outgoing traffic. No packet is actually sent. Falls back to the
/// first suitable interface address if there is no default route (offline).
pub fn detect_local_ip(ipv6: bool) -> Option<IpAddr> {
    let (bind, target) = if ipv6 {
        ("[::]:0", "[2001:4860:4860::8888]:53")
    } else {
        ("0.0.0.0:0", "8.8.8.8:53")
    };
    let routed = StdUdpSocket::bind(bind)
        .and_then(|s| {
            s.connect(target)?;
            s.local_addr()
        })
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback());

    routed.or_else(|| {
        local_addresses()
            .into_iter()
            .find(|a| a.ip.is_ipv6() == ipv6)
            .map(|a| a.ip)
    })
}

/// Public STUN servers used to discover the public (NAT) address.
pub const PUBLIC_STUN_SERVERS: &[&str] = &[
    "stun.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "global.stun.twilio.com:3478",
];

/// Asks public STUN servers which address our traffic comes from. This is the
/// address to use as "public IP" when the server runs behind a router with
/// port forwarding.
pub async fn detect_public_ip(timeout: Duration) -> anyhow::Result<IpAddr> {
    let mut last_error = anyhow!("no STUN server configured");
    for server in PUBLIC_STUN_SERVERS {
        match tokio::time::timeout(timeout, stun_query(server)).await {
            Ok(Ok(addr)) => return Ok(addr.ip()),
            Ok(Err(e)) => last_error = e.context(format!("STUN query to {server} failed")),
            Err(_) => last_error = anyhow!("STUN query to {server} timed out"),
        }
    }
    Err(last_error.context("could not detect the public IP (is the internet reachable?)"))
}

/// Sends one STUN Binding request and returns the XOR-MAPPED-ADDRESS.
pub async fn stun_query(server: &str) -> anyhow::Result<SocketAddr> {
    let target = tokio::net::lookup_host(server)
        .await
        .with_context(|| format!("could not resolve {server}"))?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| anyhow!("{server} has no IPv4 address"))?;
    stun_binding(target).await
}

/// Sends a STUN Binding request to `target` and returns the mapped address.
pub async fn stun_binding(target: SocketAddr) -> anyhow::Result<SocketAddr> {
    let bind: SocketAddr = if target.is_ipv4() {
        "0.0.0.0:0".parse()?
    } else {
        "[::]:0".parse()?
    };
    let socket = UdpSocket::bind(bind).await?;

    let mut request = Message::new();
    request.build(&[
        Box::new(stun::agent::TransactionId::new()),
        Box::new(BINDING_REQUEST),
    ])?;

    let mut buf = vec![0u8; 1500];
    // Retransmit a few times; UDP may drop packets.
    for attempt in 0..3u32 {
        socket.send_to(&request.raw, target).await?;
        let wait = Duration::from_millis(500 * u64::from(attempt + 1));
        let Ok(received) = tokio::time::timeout(wait, socket.recv_from(&mut buf)).await else {
            continue;
        };
        let (n, from) = received?;
        if from != target {
            continue;
        }
        let mut response = Message::new();
        response.raw = buf[..n].to_vec();
        response.decode()?;
        if response.transaction_id != request.transaction_id {
            continue;
        }
        let mut mapped = XorMappedAddress::default();
        mapped.get_from(&response)?;
        return Ok(SocketAddr::new(mapped.ip, mapped.port));
    }
    Err(anyhow!("no response from {target}"))
}

/// Formats an IP for use inside a URL (IPv6 gets brackets).
pub fn url_host(ip: &IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

pub fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64,
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

fn is_ipv6_link_local(ip: &std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_host_brackets_ipv6() {
        assert_eq!(url_host(&"10.1.2.3".parse().unwrap()), "10.1.2.3");
        assert_eq!(url_host(&"2001:db8::1".parse().unwrap()), "[2001:db8::1]");
    }

    #[test]
    fn private_ranges() {
        for ip in [
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "100.64.0.1",
            "fd00::1",
        ] {
            assert!(is_private(&ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "100.128.0.1", "2001:db8::1"] {
            assert!(!is_private(&ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn local_addresses_exclude_loopback() {
        for a in local_addresses() {
            assert!(!a.ip.is_loopback());
        }
    }
}
