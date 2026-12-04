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
    /// A VPN tunnel or another virtual interface (containers, virtual
    /// machines). Other devices on the LAN usually can't reach it.
    pub is_virtual: bool,
    /// Length of the network prefix (24 for a 255.255.255.0 netmask).
    pub prefix: u8,
}

impl LocalAddress {
    /// Private (RFC 1918 / unique-local) addresses are the typical LAN ones.
    pub fn is_private(&self) -> bool {
        is_private(&self.ip)
    }

    /// Whether `ip` is on this address's network. Point-to-point addresses
    /// (a /32 or /128 prefix) have no network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let bits = match self.ip {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        self.ip.is_ipv4() == ip.is_ipv4()
            && (1..bits).contains(&self.prefix)
            && common_prefix(self.ip, ip) >= u32::from(self.prefix)
    }
}

/// Number of leading bits two addresses share (0 for different families).
fn common_prefix(a: IpAddr, b: IpAddr) -> u32 {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u32::from(a) ^ u32::from(b)).leading_zeros(),
        (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a) ^ u128::from(b)).leading_zeros(),
        _ => 0,
    }
}

/// Most addresses a server announces at once (connection links carry at
/// most four URLs).
pub const MAX_ANNOUNCED: usize = 3;

/// The addresses a server with an automatic address is reachable at.
///
/// A device is often on several networks at once (Wi-Fi and Ethernet, or a
/// phone's Wi-Fi and its own hotspot). Each client gets a relay on the
/// address of the network it is on, so all of them are served at the same
/// time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressBook {
    /// The main address: first in every list.
    pub primary: IpAddr,
    /// Addresses on other networks, announced next to the main one.
    pub extras: Vec<IpAddr>,
    /// Every local address, to find the network a client is on.
    pub locals: Vec<LocalAddress>,
}

impl AddressBook {
    /// One address for everybody (a public IP, a chosen listen address).
    pub fn fixed(ip: IpAddr) -> Self {
        Self {
            primary: ip,
            extras: Vec::new(),
            locals: Vec::new(),
        }
    }

    /// The main address and the other announced ones, from `locals`:
    /// real network cards only, no mobile-data interfaces.
    pub fn new(primary: IpAddr, locals: Vec<LocalAddress>) -> Self {
        let extras = locals
            .iter()
            .filter(|a| {
                a.ip != primary
                    && a.ip.is_ipv4() == primary.is_ipv4()
                    && !a.is_virtual
                    && !is_cellular_interface(&a.interface)
            })
            .map(|a| a.ip)
            .take(MAX_ANNOUNCED - 1)
            .collect();
        Self {
            primary,
            extras,
            locals,
        }
    }

    /// Announced addresses, the main one first.
    pub fn announced(&self) -> Vec<IpAddr> {
        std::iter::once(self.primary)
            .chain(self.extras.iter().copied())
            .collect()
    }

    /// The relay address for a client: the local address it connected to
    /// (`dialed`, known for TCP), else the address of the network the
    /// client is on, else the main address.
    pub fn select(&self, client: IpAddr, dialed: Option<IpAddr>) -> IpAddr {
        let client = client.to_canonical();
        // Relay sockets are of the main address's family.
        let usable = || {
            self.locals
                .iter()
                .filter(|a| a.ip.is_ipv4() == self.primary.is_ipv4())
        };
        if let Some(dialed) = dialed.map(|d| d.to_canonical()) {
            if usable().any(|a| a.ip == dialed) {
                return dialed;
            }
        }
        if let Some(local) = usable().find(|a| a.contains(client)) {
            return local.ip;
        }
        // Tunnels have no network prefix: take the closest tunnel address.
        usable()
            .filter(|a| a.is_virtual)
            .map(|a| (common_prefix(a.ip, client), a.ip))
            .filter(|(bits, _)| *bits >= 16)
            .max_by_key(|(bits, _)| *bits)
            .map_or(self.primary, |(_, ip)| ip)
    }
}

/// Detects the address book of this device, or `None` when it has no
/// usable address.
pub fn address_book(ipv6: bool) -> Option<AddressBook> {
    detect_local_ip(ipv6).map(|primary| AddressBook::new(primary, local_addresses()))
}

/// Mobile-data interfaces: other devices can't reach their addresses.
pub fn is_cellular_interface(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["rmnet", "ccmni", "pdp", "wwan", "seth", "clat", "v4-rmnet"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// Lists usable local addresses: IPv4 first, real network cards before VPNs
/// and other virtual interfaces, private/LAN first; no loopback, no
/// interfaces that are down, no IPv6 link-local addresses (those need a
/// scope id and do not work in TURN URLs).
pub fn local_addresses() -> Vec<LocalAddress> {
    use if_addrs::IfOperStatus;
    let mut list: Vec<LocalAddress> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && !i.is_link_local())
        .filter(|i| {
            !matches!(
                i.oper_status,
                IfOperStatus::Down | IfOperStatus::NotPresent | IfOperStatus::LowerLayerDown
            )
        })
        .filter(|i| match i.ip() {
            IpAddr::V4(v4) => !v4.is_unspecified(),
            IpAddr::V6(v6) => !v6.is_unspecified() && !is_ipv6_link_local(&v6),
        })
        .map(|i| LocalAddress {
            ip: i.ip(),
            is_virtual: i.is_p2p || is_virtual_interface(&i.name),
            prefix: match &i.addr {
                if_addrs::IfAddr::V4(a) => a.prefixlen,
                if_addrs::IfAddr::V6(a) => a.prefixlen,
            },
            interface: i.name,
        })
        .collect();
    list.sort_by_key(|a| (a.ip.is_ipv6(), a.is_virtual, !a.is_private()));
    list.dedup_by(|a, b| a.ip == b.ip);
    list
}

/// Whether an interface name looks like a VPN tunnel, a container network or
/// a virtual machine adapter. Windows reports the adapter's display name.
pub fn is_virtual_interface(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "tun",
        "tap",
        "wg",
        "ppp",
        "utun",
        "ipsec",
        "gpd",
        "tailscale",
        "zt",
        "nordlynx",
        "proton",
        "mullvad",
        "outline",
        "nebula",
        "wt",
        "docker",
        "br-",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "lxcbr",
        "lxdbr",
        "cni",
        "flannel",
        "cali",
        "vxlan",
        "kube",
        "awdl",
        "llw",
        "anpi",
        "gif",
        "stf",
    ];
    const WORDS: &[&str] = &[
        "vpn",
        "wireguard",
        "openvpn",
        "tap-windows",
        "wintun",
        "tailscale",
        "zerotier",
        "vethernet",
        "virtualbox",
        "vmware",
        "hyper-v",
        "warp",
        "hamachi",
        "fortinet",
        "anyconnect",
        "globalprotect",
        "pangp",
        "tunnel",
        "pseudo",
        "_tun",
        "-tun",
        "singbox",
        "sing-box",
        "mihomo",
        "clash",
        "hiddify",
        "nekoray",
        "nekobox",
        "v2ray",
        "xray",
        "netbird",
        "outline",
    ];
    // Clash Meta names its adapter just "Meta".
    if name.eq_ignore_ascii_case("meta") {
        return true;
    }
    let name = name.to_ascii_lowercase();
    PREFIXES.iter().any(|p| name.starts_with(p)) || WORDS.iter().any(|w| name.contains(w))
}

/// The source address the OS would use for traffic to the internet. No
/// packet is actually sent.
fn routed_address(ipv6: bool) -> Option<IpAddr> {
    let (bind, target) = if ipv6 {
        ("[::]:0", "[2001:4860:4860::8888]:53")
    } else {
        ("0.0.0.0:0", "8.8.8.8:53")
    };
    StdUdpSocket::bind(bind)
        .and_then(|s| {
            s.connect(target)?;
            s.local_addr()
        })
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
}

/// Detects the address other devices on the local network can reach this
/// machine at. Works offline too (then there is no default route).
pub fn detect_local_ip(ipv6: bool) -> Option<IpAddr> {
    let addrs = local_addresses();
    let routed = routed_address(ipv6);

    // On a phone sharing its connection (hotspot, USB or Bluetooth
    // tethering), the default route usually goes over mobile data, whose
    // address the tethered devices can't reach. Prefer the tethering address.
    #[cfg(target_os = "android")]
    if !ipv6 {
        if let Some(ip) = tethering_address(&addrs, routed) {
            return Some(ip);
        }
    }

    lan_address(&addrs, routed, ipv6)
}

/// Picks the LAN address: the default route's address, unless it belongs to
/// a VPN or another virtual interface (with a VPN on, everything is routed
/// through the tunnel, whose address the LAN can't reach). Then a private
/// address of a real network card is used instead.
pub fn lan_address(addrs: &[LocalAddress], routed: Option<IpAddr>, ipv6: bool) -> Option<IpAddr> {
    let routed_is_virtual =
        routed.is_some_and(|ip| addrs.iter().any(|a| a.ip == ip && a.is_virtual));
    if let Some(ip) = routed.filter(|_| !routed_is_virtual) {
        return Some(ip);
    }
    let family: Vec<&LocalAddress> = addrs.iter().filter(|a| a.ip.is_ipv6() == ipv6).collect();
    family
        .iter()
        .find(|a| !a.is_virtual && a.is_private())
        .or_else(|| family.iter().find(|a| !a.is_virtual))
        .map(|a| a.ip)
        .or(routed)
        .or_else(|| family.first().map(|a| a.ip))
}

/// The IPv4 address of a tethering interface (Wi-Fi hotspot, USB or
/// Bluetooth tethering), if one is up. `routed` is the address of the
/// default route, whose interface is never a tethering interface.
///
/// Android names these interfaces `ap0`, `swlan0`, `softap0`, `rndis0`,
/// `ncm0`, `bt-pan`, or `wlanN` (when the hotspot shares the Wi-Fi chip);
/// the phone is the gateway there, so its address ends in `.1`.
pub fn tethering_address(addrs: &[LocalAddress], routed: Option<IpAddr>) -> Option<IpAddr> {
    let routed_iface = routed.and_then(|ip| {
        addrs
            .iter()
            .find(|a| a.ip == ip)
            .map(|a| a.interface.as_str())
    });
    addrs
        .iter()
        .filter(|a| Some(a.interface.as_str()) != routed_iface)
        .filter_map(|a| match a.ip {
            IpAddr::V4(v4) if v4.is_private() => Some((a, v4)),
            _ => None,
        })
        .find(|(a, v4)| {
            let name = a.interface.to_ascii_lowercase();
            let tether = ["ap", "swlan", "softap", "rndis", "ncm", "bt-pan"]
                .iter()
                .any(|prefix| name.starts_with(prefix));
            let shared_wifi = name.starts_with("wlan") && v4.octets()[3] == 1;
            tether || shared_wifi
        })
        .map(|(a, _)| a.ip)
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

/// Every address of this computer's network interfaces, whatever state
/// they are in. What is sent to one of them never leaves the computer.
pub fn own_addresses() -> Vec<IpAddr> {
    let mut list: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.ip().to_canonical())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect();
    list.sort();
    list.dedup();
    list
}

/// A set of peer addresses in a list of allowed or denied peers: one
/// address or a network, optionally only some ports of it.
///
/// `192.0.2.7`, `10.0.0.0/8`, `2001:db8::/32`, `192.0.2.7:5000`,
/// `192.0.2.0/24:10000-20000`, `[2001:db8::1]:443`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeerRange {
    network: IpAddr,
    prefix: u8,
    /// First and last port; `None` = every port.
    ports: Option<(u16, u16)>,
}

impl PeerRange {
    pub fn contains(&self, peer: SocketAddr) -> bool {
        if let Some((first, last)) = self.ports {
            if !(first..=last).contains(&peer.port()) {
                return false;
            }
        }
        match (self.network, peer.ip().to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl std::str::FromStr for PeerRange {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let bad = || {
            format!(
                "\"{text}\" is not an address range: write an IP address or a network, \
                 optionally with ports, like 192.0.2.7, 10.0.0.0/8, 192.0.2.7:5000 or \
                 [2001:db8::]/32"
            )
        };
        // The address part, and what follows it after a colon.
        let (address, ports) = if let Some(rest) = text.strip_prefix('[') {
            let (inside, after) = rest.split_once(']').ok_or_else(bad)?;
            match after {
                "" => (inside.to_owned(), None),
                // `[2001:db8::]/32` and `[2001:db8::]/32:5000` are fine too.
                _ if after.starts_with('/') => match after.split_once(':') {
                    Some((prefix, ports)) => (format!("{inside}{prefix}"), Some(ports)),
                    None => (format!("{inside}{after}"), None),
                },
                _ => (
                    inside.to_owned(),
                    Some(after.strip_prefix(':').ok_or_else(bad)?),
                ),
            }
        } else if text.matches(':').count() == 1 {
            let (address, ports) = text.split_once(':').ok_or_else(bad)?;
            (address.to_owned(), Some(ports))
        } else {
            (text.to_owned(), None)
        };
        let (ip, prefix) = match address.split_once('/') {
            Some((ip, prefix)) => (ip, Some(prefix)),
            None => (address.as_str(), None),
        };
        let ip: IpAddr = ip.trim().parse().map_err(|_| bad())?;
        let ip = ip.to_canonical();
        let width = if ip.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(prefix) => prefix
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= width)
                .ok_or_else(bad)?,
            None => width,
        };
        let ports = match ports {
            None => None,
            Some(ports) => {
                let (first, last) = match ports.split_once('-') {
                    Some((first, last)) => (first, last),
                    None => (ports, ports),
                };
                let first: u16 = first.trim().parse().map_err(|_| bad())?;
                let last: u16 = last.trim().parse().map_err(|_| bad())?;
                if first == 0 || first > last {
                    return Err(bad());
                }
                Some((first, last))
            }
        };
        Ok(Self {
            network: ip,
            prefix,
            ports,
        })
    }
}

impl std::fmt::Display for PeerRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let width = if self.network.is_ipv4() { 32 } else { 128 };
        let mut address = self.network.to_string();
        if self.prefix != width {
            address.push_str(&format!("/{}", self.prefix));
        }
        match (self.ports, self.network) {
            (None, _) => f.write_str(&address),
            (Some(ports), IpAddr::V4(_)) => write!(f, "{address}:{}", port_range(ports)),
            (Some(ports), IpAddr::V6(_)) => write!(f, "[{address}]:{}", port_range(ports)),
        }
    }
}

fn port_range((first, last): (u16, u16)) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    }
}

/// Parses a list of address ranges; the error names the entry that is wrong.
pub fn parse_peer_ranges<S: AsRef<str>>(list: &[S]) -> Result<Vec<PeerRange>, String> {
    list.iter()
        .map(|entry| entry.as_ref().trim())
        .filter(|entry| !entry.is_empty())
        .map(str::parse)
        .collect()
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

    fn addr(interface: &str, ip: &str) -> LocalAddress {
        LocalAddress {
            interface: interface.into(),
            ip: ip.parse().unwrap(),
            is_virtual: is_virtual_interface(interface),
            prefix: if is_virtual_interface(interface) {
                32
            } else {
                24
            },
        }
    }

    #[test]
    fn every_network_gets_its_own_relay_address() {
        let book = AddressBook::new(
            ip("192.168.43.1"),
            vec![
                addr("wlan0", "192.168.1.23"),
                addr("ap0", "192.168.43.1"),
                addr("rmnet_data0", "10.44.0.7"),
                addr("tun0", "10.8.0.2"),
            ],
        );
        // The hotspot is the main address; Wi-Fi is announced next to it,
        // mobile data and the VPN are not.
        assert_eq!(book.announced(), [ip("192.168.43.1"), ip("192.168.1.23")]);
        // A client gets the address of the network it is on.
        assert_eq!(book.select(ip("192.168.43.77"), None), ip("192.168.43.1"));
        assert_eq!(book.select(ip("192.168.1.50"), None), ip("192.168.1.23"));
        // Over the VPN: the tunnel's own address.
        assert_eq!(book.select(ip("10.8.0.9"), None), ip("10.8.0.2"));
        // Unknown networks get the main address.
        assert_eq!(book.select(ip("203.0.113.5"), None), ip("192.168.43.1"));
        // TCP knows exactly which address was dialed.
        assert_eq!(
            book.select(ip("203.0.113.5"), Some(ip("192.168.1.23"))),
            ip("192.168.1.23")
        );
        assert_eq!(
            book.select(ip("192.168.1.50"), Some(ip("127.0.0.1"))),
            ip("192.168.1.23")
        );
        // A fixed address is the same for everybody.
        let fixed = AddressBook::fixed(ip("203.0.113.9"));
        assert_eq!(
            fixed.select(ip("192.168.1.50"), Some(ip("192.168.1.23"))),
            ip("203.0.113.9")
        );
        assert_eq!(fixed.announced(), [ip("203.0.113.9")]);
    }

    #[test]
    fn recognizes_proxy_client_tunnels_on_windows() {
        for name in [
            "singbox_tun",
            "sing-tun",
            "Meta",
            "Mihomo",
            "hiddify-tun",
            "nekoray-tun",
            "Clash",
            "v2rayN",
        ] {
            assert!(is_virtual_interface(name), "{name}");
        }
        for name in ["Wi-Fi", "Ethernet", "Metal LAN", "eth0"] {
            assert!(!is_virtual_interface(name), "{name}");
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn recognizes_virtual_interfaces() {
        for name in [
            "tun0",
            "utun4",
            "wg0",
            "ppp0",
            "tailscale0",
            "docker0",
            "br-1a2b3c",
            "vEthernet (WSL)",
            "OpenVPN TAP-Windows6",
            "WireGuard Tunnel",
            "Cloudflare WARP",
            "ProtonVPN",
        ] {
            assert!(is_virtual_interface(name), "{name}");
        }
        for name in [
            "eth0",
            "en0",
            "wlan0",
            "wlp3s0",
            "enp0s31f6",
            "Wi-Fi",
            "Ethernet 2",
            "br0",
            "ap0",
        ] {
            assert!(!is_virtual_interface(name), "{name}");
        }
    }

    #[test]
    fn a_vpn_does_not_hide_the_lan_address() {
        let list = vec![
            addr("wlan0", "192.168.1.23"),
            addr("tun0", "10.8.0.2"),
            addr("docker0", "172.17.0.1"),
        ];
        // Full-tunnel VPN: the default route goes through tun0.
        assert_eq!(
            lan_address(&list, Some(ip("10.8.0.2")), false),
            Some(ip("192.168.1.23"))
        );
        // No VPN: the default route's address is used as it is.
        assert_eq!(
            lan_address(&list, Some(ip("192.168.1.23")), false),
            Some(ip("192.168.1.23"))
        );
        // Offline: a real network card is preferred over virtual ones.
        assert_eq!(lan_address(&list, None, false), Some(ip("192.168.1.23")));
        // Only a VPN: better than nothing.
        let only_vpn = vec![addr("tun0", "10.8.0.2")];
        assert_eq!(
            lan_address(&only_vpn, Some(ip("10.8.0.2")), false),
            Some(ip("10.8.0.2"))
        );
        // A server whose default route is its public address keeps it.
        let server = vec![addr("eth0", "203.0.113.7")];
        assert_eq!(
            lan_address(&server, Some(ip("203.0.113.7")), false),
            Some(ip("203.0.113.7"))
        );
    }

    #[test]
    fn prefers_tethering_interfaces() {
        let mobile: IpAddr = "10.120.4.7".parse().unwrap();
        // Hotspot on mobile data: the hotspot address wins.
        let list = vec![
            addr("rmnet_data0", "10.120.4.7"),
            addr("ap0", "192.168.43.1"),
        ];
        assert_eq!(
            tethering_address(&list, Some(mobile)),
            Some("192.168.43.1".parse().unwrap())
        );
        // Samsung names it swlan0; some phones reuse wlan0 for the hotspot.
        let list = vec![addr("rmnet0", "10.120.4.7"), addr("swlan0", "172.20.10.1")];
        assert!(tethering_address(&list, Some(mobile)).is_some());
        let list = vec![addr("rmnet0", "10.120.4.7"), addr("wlan0", "10.84.39.1")];
        assert_eq!(
            tethering_address(&list, Some(mobile)),
            Some("10.84.39.1".parse().unwrap())
        );
        // Plain Wi-Fi client, no hotspot: nothing to prefer.
        let wifi: IpAddr = "192.168.1.23".parse().unwrap();
        let list = vec![addr("wlan0", "192.168.1.23"), addr("rmnet0", "10.120.4.7")];
        assert_eq!(tethering_address(&list, Some(wifi)), None);
        // A router-like Wi-Fi address on the default route is not a hotspot.
        let gw: IpAddr = "192.168.0.1".parse().unwrap();
        assert_eq!(
            tethering_address(&[addr("wlan0", "192.168.0.1")], Some(gw)),
            None
        );
        // USB tethering.
        let list = vec![
            addr("rmnet0", "10.120.4.7"),
            addr("rndis0", "192.168.42.129"),
        ];
        assert!(tethering_address(&list, Some(mobile)).is_some());
    }

    #[test]
    fn local_addresses_exclude_loopback() {
        for a in local_addresses() {
            assert!(!a.ip.is_loopback());
        }
    }

    #[test]
    fn peer_ranges_are_parsed_and_matched() {
        let range = |text: &str| text.parse::<PeerRange>().unwrap();
        let has = |text: &str, peer: &str| range(text).contains(peer.parse().unwrap());

        assert!(has("192.0.2.7", "192.0.2.7:1"));
        assert!(!has("192.0.2.7", "192.0.2.8:1"));
        assert!(has("10.0.0.0/8", "10.255.3.4:9"));
        assert!(!has("10.0.0.0/8", "11.0.0.1:9"));
        assert!(has("0.0.0.0/0", "198.51.100.7:9"));
        assert!(!has("0.0.0.0/0", "[2001:db8::1]:9"), "IPv4 only");
        assert!(has("::/0", "[2001:db8::1]:9"));
        assert!(has("2001:db8::/32", "[2001:db8:ffff::1]:9"));
        assert!(!has("2001:db8::/32", "[2001:db9::1]:9"));
        // An IPv4 address that arrives in its IPv6 form is the same address.
        assert!(has("192.0.2.0/24", "[::ffff:192.0.2.9]:9"));
        // Ports.
        assert!(has("192.0.2.7:5000", "192.0.2.7:5000"));
        assert!(!has("192.0.2.7:5000", "192.0.2.7:5001"));
        assert!(has("192.0.2.0/24:10000-20000", "192.0.2.9:15000"));
        assert!(!has("192.0.2.0/24:10000-20000", "192.0.2.9:9999"));
        assert!(has("[2001:db8::1]:443", "[2001:db8::1]:443"));
        assert!(has("[2001:db8::/32]:1-1024", "[2001:db8::7]:53"));
        assert!(has("[2001:db8::]/32:1-1024", "[2001:db8::7]:53"));
        assert!(has(" [2001:db8::]/32 ", "[2001:db8::7]:53"));

        for text in [
            "192.0.2.7",
            "10.0.0.0/8",
            "192.0.2.7:5000",
            "192.0.2.0/24:10000-20000",
            "2001:db8::/32",
            "[2001:db8::1]:443",
            "[2001:db8::/32]:1-1024",
        ] {
            assert_eq!(range(text).to_string(), text);
        }
        for bad in [
            "",
            "example.com",
            "192.0.2.7/33",
            "2001:db8::/129",
            "192.0.2.7:0",
            "192.0.2.7:99999",
            "192.0.2.7:20-10",
            "192.0.2.7:",
            "[2001:db8::1",
            "[2001:db8::1]443",
            "10.0.0.0/x",
        ] {
            assert!(bad.parse::<PeerRange>().is_err(), "{bad:?}");
        }
        let error = parse_peer_ranges(&["10.0.0.0/8", "nope"]).unwrap_err();
        assert!(error.contains("\"nope\""), "{error}");
        assert_eq!(parse_peer_ranges(&["10.0.0.0/8", " "]).unwrap().len(), 1);
    }

    #[test]
    fn own_addresses_are_real_ones() {
        for ip in own_addresses() {
            assert!(!ip.is_loopback() && !ip.is_unspecified(), "{ip}");
        }
    }
}
