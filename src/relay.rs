//! Relay sockets and the sessions that own them.
//!
//! The TURN engine ([`crate::engine`]) asks [`Relays`] for a socket when a
//! client wants a relay, and tells it when the session starts and ends.
//! Everything YourTURN adds to relaying lives here:
//!
//! * a session is only opened while there is room for it ([`Quotas`]);
//! * traffic is counted in both directions, per session;
//! * packets to and from addresses a relay must not reach are dropped
//!   ([`PeerRules`]);
//! * two sessions of this server exchange packets inside the process, so a
//!   router never has to send them back to us ("hairpin");
//! * a session can be ended from outside (its TCP connection closed, or
//!   somebody disconnected it).

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rand::Rng as _;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use webrtc_util::Conn;

use crate::config::LanPeers;
use crate::engine::allocation::AllocationInfo;
use crate::engine::observer::{AllocationHandle, Ended, LoginFailure, Observer, Refusal};
use crate::engine::relay::{Relay, RelayAddressGenerator};
use crate::engine::server::guard::client_group;
use crate::engine::Error;
use crate::logging::{printable, Throttle};
use crate::net::{self, AddressBook, PeerRange};

/// Packets waiting to be handed from one session to another.
const SWITCH_QUEUE: usize = 256;
/// Receive errors in a row after which a relay socket is given up.
const MAX_SOCKET_ERRORS: u32 = 64;

/// How clients reach the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    Udp,
    Tcp,
    Tls,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::Udp => "UDP",
            Transport::Tcp => "TCP",
            Transport::Tls => "TLS",
        }
    }
}

/// One listening socket of the server.
#[derive(Debug)]
pub struct Listener {
    pub id: usize,
    pub transport: Transport,
}

impl Listener {
    pub fn new(id: usize, transport: Transport) -> Arc<Self> {
        Arc::new(Self { id, transport })
    }
}

/// How many relay sessions there may be at a time. A session is an open
/// socket and a little memory, and whoever has a password can open them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quotas {
    /// On the whole server.
    pub total: usize,
    /// From one address (an IPv6 /64 counts as one). 0 = no limit.
    pub per_address: usize,
    /// Of one user. 0 = no limit.
    pub per_user: usize,
}

impl Quotas {
    pub const fn unlimited() -> Self {
        Self {
            total: usize::MAX,
            per_address: 0,
            per_user: 0,
        }
    }
}

impl Default for Quotas {
    fn default() -> Self {
        Self::unlimited()
    }
}

/// Live counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Relay sessions currently open.
    pub active_allocations: usize,
    /// Relay sessions created since start.
    pub total_allocations: u64,
    /// Bytes relayed since start, in both directions.
    pub relayed_bytes: u64,
    /// Bytes clients sent to their peers.
    pub sent_bytes: u64,
    /// Bytes peers sent to clients.
    pub received_bytes: u64,
    /// Packets dropped because their address is not allowed.
    pub blocked_packets: u64,
    /// Sessions refused because a limit was reached.
    pub refused_sessions: u64,
    /// Logins rejected: unknown user, wrong password, expired credentials.
    pub failed_logins: u64,
}

/// One relay session, as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u64,
    pub user: String,
    pub client: SocketAddr,
    pub transport: Transport,
    pub relay_addr: SocketAddr,
    pub seconds: u64,
    pub sent: u64,
    pub received: u64,
}

/// Why this server ended a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndReason {
    /// Its TCP or TLS connection closed.
    ConnectionClosed,
    /// Somebody disconnected it (the app, the API).
    Disconnected,
}

struct Session {
    id: u64,
    listener: usize,
    client: SocketAddr,
    transport: Transport,
    relay_addr: SocketAddr,
    since: Instant,
    user: String,
    sent: AtomicU64,
    received: AtomicU64,
    blocked: AtomicU64,
    /// Packets from other sessions of this server.
    inbox: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    /// Ends its allocation in the engine.
    stop: OnceLock<AllocationHandle>,
    /// This server ended it.
    ended: AtomicBool,
}

impl Session {
    fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id,
            user: self.user.clone(),
            client: self.client,
            transport: self.transport,
            relay_addr: self.relay_addr,
            seconds: self.since.elapsed().as_secs(),
            sent: self.sent.load(Ordering::Relaxed),
            received: self.received.load(Ordering::Relaxed),
        }
    }

    fn bytes(&self) -> (u64, u64) {
        (
            self.sent.load(Ordering::Relaxed),
            self.received.load(Ordering::Relaxed),
        )
    }

    /// `user "name" from 192.0.2.7:5000 (TCP)`.
    fn who(&self) -> String {
        who(&self.user, self.client, self.transport)
    }
}

fn who(user: &str, client: SocketAddr, transport: Transport) -> String {
    format!(
        "user \"{}\" from {client} ({})",
        printable(user),
        transport.as_str()
    )
}

/// Which limit keeps a session from opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Full {
    Address(usize),
    User(usize),
    Server(usize),
}

impl Full {
    fn refusal(self) -> Refusal {
        match self {
            Full::Address(_) | Full::User(_) => Refusal::Quota,
            Full::Server(_) => Refusal::Capacity,
        }
    }
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    /// Open sessions by relay address.
    open: HashMap<SocketAddr, Arc<Session>>,
    /// Relay address of each client, per listener.
    by_client: HashMap<(usize, SocketAddr), SocketAddr>,
    /// Open sessions per client address and per user, for the quotas.
    per_address: HashMap<IpAddr, usize>,
    per_user: HashMap<String, usize>,
    total: u64,
    closed_sent: u64,
    closed_received: u64,
    closed_blocked: u64,
}

impl Registry {
    fn room(&self, quotas: &Quotas, client: SocketAddr, user: &str) -> Result<(), Full> {
        if self.open.len() >= quotas.total {
            return Err(Full::Server(quotas.total));
        }
        if quotas.per_address != 0
            && self
                .per_address
                .get(&client_group(client.ip()))
                .is_some_and(|n| *n >= quotas.per_address)
        {
            return Err(Full::Address(quotas.per_address));
        }
        if quotas.per_user != 0
            && self
                .per_user
                .get(user)
                .is_some_and(|n| *n >= quotas.per_user)
        {
            return Err(Full::User(quotas.per_user));
        }
        Ok(())
    }

    /// Takes a session out of the open ones and keeps its counters.
    /// `false` if it was not open any more.
    fn retire(&mut self, session: &Session) -> bool {
        let ours = self
            .open
            .get(&session.relay_addr)
            .is_some_and(|s| s.id == session.id);
        if !ours {
            return false;
        }
        self.open.remove(&session.relay_addr);
        let key = (session.listener, session.client);
        if self.by_client.get(&key) == Some(&session.relay_addr) {
            self.by_client.remove(&key);
        }
        let address = client_group(session.client.ip());
        if let Some(n) = self.per_address.get_mut(&address) {
            *n -= 1;
            if *n == 0 {
                self.per_address.remove(&address);
            }
        }
        if let Some(n) = self.per_user.get_mut(&session.user) {
            *n -= 1;
            if *n == 0 {
                self.per_user.remove(&session.user);
            }
        }
        let (sent, received) = session.bytes();
        self.closed_sent += sent;
        self.closed_received += received;
        self.closed_blocked += session.blocked.load(Ordering::Relaxed);
        true
    }
}

/// What a relay socket needs of its session.
pub(crate) struct Live {
    session: Arc<Session>,
    inbox: tokio::sync::Mutex<mpsc::Receiver<(Vec<u8>, SocketAddr)>>,
}

impl Live {
    /// Whether this server ended the session.
    #[cfg(test)]
    pub(crate) fn is_ended(&self) -> bool {
        self.session.ended.load(Ordering::Relaxed)
    }
}

/// Every relay session of a running server.
pub struct Sessions {
    quotas: Quotas,
    registry: RwLock<Registry>,
    /// Kinds of refused addresses already explained in the log.
    explained: AtomicU8,
    refused: AtomicU64,
    refused_log: Throttle,
    failed_logins: AtomicU64,
    failed_log: Throttle,
    paused_log: Throttle,
}

impl Default for Sessions {
    fn default() -> Self {
        Self::new(Quotas::unlimited())
    }
}

impl Sessions {
    pub fn new(quotas: Quotas) -> Self {
        Self {
            quotas,
            registry: RwLock::default(),
            explained: AtomicU8::new(0),
            refused: AtomicU64::new(0),
            refused_log: Throttle::new(2, Duration::from_secs(60)),
            failed_logins: AtomicU64::new(0),
            failed_log: Throttle::new(5, Duration::from_secs(60)),
            paused_log: Throttle::new(5, Duration::from_secs(60)),
        }
    }

    pub fn quotas(&self) -> Quotas {
        self.quotas
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Registry> {
        self.registry.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Registry> {
        self.registry.write().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether `user` at `client` could open one more session right now.
    pub(crate) fn admit(
        &self,
        transport: Transport,
        client: SocketAddr,
        user: &str,
    ) -> Result<(), Refusal> {
        let room = self.read().room(&self.quotas, client, user);
        room.map_err(|full| self.refuse(transport, client, user, full))
    }

    /// Opens a session, if there is room for it.
    pub(crate) fn open(
        &self,
        listener: &Listener,
        client: SocketAddr,
        user: &str,
        relay_addr: SocketAddr,
    ) -> Result<Live, Refusal> {
        let (inbox, inbox_rx) = mpsc::channel(SWITCH_QUEUE);
        let mut registry = self.write();
        if let Err(full) = registry.room(&self.quotas, client, user) {
            drop(registry);
            return Err(self.refuse(listener.transport, client, user, full));
        }
        // A session that still holds this address is over: its socket is.
        if let Some(stale) = registry.open.get(&relay_addr).cloned() {
            registry.retire(&stale);
        }
        registry.next_id += 1;
        registry.total += 1;
        let session = Arc::new(Session {
            id: registry.next_id,
            listener: listener.id,
            client,
            transport: listener.transport,
            relay_addr,
            since: Instant::now(),
            user: user.to_owned(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            inbox,
            stop: OnceLock::new(),
            ended: AtomicBool::new(false),
        });
        registry.open.insert(relay_addr, Arc::clone(&session));
        registry.by_client.insert((listener.id, client), relay_addr);
        *registry
            .per_address
            .entry(client_group(client.ip()))
            .or_default() += 1;
        *registry.per_user.entry(user.to_owned()).or_default() += 1;
        drop(registry);
        log::info!(
            "New relay session #{}: {} -> relay {}",
            session.id,
            session.who(),
            session.relay_addr
        );
        Ok(Live {
            session,
            inbox: tokio::sync::Mutex::new(inbox_rx),
        })
    }

    /// Counts a refused session and says so in the log, now and then.
    fn refuse(&self, transport: Transport, client: SocketAddr, user: &str, full: Full) -> Refusal {
        self.refused.fetch_add(1, Ordering::Relaxed);
        if let Some(more) = self.refused_log.check() {
            let why = match full {
                Full::Address(n) => {
                    format!("that address already has {n} sessions (max_sessions_per_ip)")
                }
                Full::User(n) => {
                    format!("that user already has {n} sessions (max_sessions_per_user)")
                }
                Full::Server(n) => format!("all {n} sessions are in use (max_sessions)"),
            };
            log::warn!(
                "Refused a relay session for {}: {why}{}",
                who(user, client, transport),
                if more > 0 {
                    format!(" ({more} more refused since the last such message)")
                } else {
                    String::new()
                }
            );
        }
        full.refusal()
    }

    /// A login was rejected. The name is whatever the client sent, so it is
    /// escaped, and a client that keeps trying cannot fill the log.
    pub(crate) fn login_failed(
        &self,
        transport: Transport,
        client: SocketAddr,
        user: &str,
        why: LoginFailure,
        paused: Option<Duration>,
    ) {
        self.failed_logins.fetch_add(1, Ordering::Relaxed);
        if let Some(more) = self.failed_log.check() {
            log::warn!(
                "Rejected login of {}: {}{}",
                who(user, client, transport),
                match why {
                    LoginFailure::UnknownUser => "unknown user",
                    LoginFailure::ExpiredCredentials => "these credentials have expired",
                    LoginFailure::WrongPassword => "wrong password",
                },
                if more > 0 {
                    format!(" ({more} more rejected logins not shown)")
                } else {
                    String::new()
                }
            );
        }
        if let Some(pause) = paused {
            if self.paused_log.check().is_some() {
                log::warn!(
                    "Too many failed logins from {}: logins from that address are ignored for \
                     the next {}. Sessions that are open stay open.",
                    client.ip(),
                    crate::server::format_duration(pause)
                );
            }
        }
    }

    pub fn stats(&self) -> Stats {
        let registry = self.read();
        let (mut sent, mut received, mut blocked) = (
            registry.closed_sent,
            registry.closed_received,
            registry.closed_blocked,
        );
        for session in registry.open.values() {
            let (s, r) = session.bytes();
            sent += s;
            received += r;
            blocked += session.blocked.load(Ordering::Relaxed);
        }
        Stats {
            active_allocations: registry.open.len(),
            total_allocations: registry.total,
            relayed_bytes: sent + received,
            sent_bytes: sent,
            received_bytes: received,
            blocked_packets: blocked,
            refused_sessions: self.refused.load(Ordering::Relaxed),
            failed_logins: self.failed_logins.load(Ordering::Relaxed),
        }
    }

    /// Open sessions, oldest first.
    pub fn list(&self) -> Vec<SessionInfo> {
        let mut list: Vec<SessionInfo> = self.read().open.values().map(|s| s.info()).collect();
        list.sort_by_key(|s| s.id);
        list
    }

    /// Whether `client` of `listener` has a session.
    pub fn has_client(&self, listener: usize, client: SocketAddr) -> bool {
        self.read().by_client.contains_key(&(listener, client))
    }

    /// Ends a session by its number.
    pub fn disconnect(&self, id: u64) -> bool {
        let session = self.read().open.values().find(|s| s.id == id).cloned();
        session.is_some_and(|s| self.end(&s, EndReason::Disconnected))
    }

    /// Ends the session of a client whose connection closed.
    pub fn client_gone(&self, listener: usize, client: SocketAddr) {
        let session = {
            let registry = self.read();
            registry
                .by_client
                .get(&(listener, client))
                .and_then(|relay| registry.open.get(relay))
                .cloned()
        };
        if let Some(session) = session {
            self.end(&session, EndReason::ConnectionClosed);
        }
    }

    /// Ends a session from our side. When this returns, its device has no
    /// relay any more and can ask for a new one.
    fn end(&self, session: &Session, reason: EndReason) -> bool {
        if !self.write().retire(session) {
            return false;
        }
        session.ended.store(true, Ordering::Relaxed);
        if let Some(allocation) = session.stop.get() {
            allocation.end();
        }
        let (sent, received) = session.bytes();
        log::info!(
            "Relay session #{} ended: {} - {} (sent {}, received {})",
            session.id,
            session.who(),
            match reason {
                EndReason::ConnectionClosed => "its connection closed",
                EndReason::Disconnected => "disconnected here",
            },
            crate::server::format_bytes(sent),
            crate::server::format_bytes(received)
        );
        true
    }

    /// The engine closed a session.
    fn closed(&self, session: &Session, why: Ended) {
        // Not if it was ended here: that has been said already. And not
        // one by one when the server stops.
        if !self.write().retire(session) || why == Ended::Shutdown {
            return;
        }
        let (sent, received) = session.bytes();
        log::info!(
            "Relay session #{} closed: {} - {} (sent {}, received {})",
            session.id,
            session.who(),
            match why {
                Ended::Released => "released by its device",
                Ended::Expired => "expired",
                Ended::RelayStopped => "its relay socket stopped working",
                Ended::Stopped => "ended",
                Ended::Shutdown => "the server is stopping",
            },
            crate::server::format_bytes(sent),
            crate::server::format_bytes(received)
        );
    }

    /// A relay socket went away without being closed.
    fn forget(&self, session: &Session) {
        self.write().retire(session);
    }

    /// The open session with this relay address, for the internal switch.
    fn route(&self, relay_addr: SocketAddr) -> Option<Arc<Session>> {
        self.read().open.get(&relay_addr).cloned()
    }

    /// Explains a refused address in the log, once per kind and server run.
    /// WebRTC tries every address of the other device, private ones
    /// included, so this is routine and must not fill the log.
    fn explain(&self, session: &Session, peer: SocketAddr, reason: Refused) {
        let bit = 1u8 << reason as u8;
        if self.explained.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
            return;
        }
        let quiet = "Such packets are dropped from now on without a log line.";
        match reason {
            Refused::LocalNetwork => log::info!(
                "Not relaying between {} and {peer}: a local-network address, and the relay \
                 address {} is not. Normal while devices look for a way to connect. {quiet} If \
                 devices on this server's own network must be reachable through the relay, set \
                 lan_peers = \"allow\" or list them under allowed_peers.",
                session.client,
                session.relay_addr.ip()
            ),
            Refused::OwnAddress => log::info!(
                "Not relaying between {} and {peer}: an address of this computer itself, which \
                 a relay with a public address does not reach. {quiet} If a service on this \
                 computer must be reachable through the relay, list it under allowed_peers \
                 (\"{ip}\", or only the ports it uses: \"{ip}:10000-20000\").",
                session.client,
                ip = peer.ip()
            ),
            _ => log::info!(
                "Not relaying between {} and {peer}: {}. {quiet}",
                session.client,
                reason.as_str()
            ),
        }
    }
}

/// Which addresses sessions may exchange packets with.
#[derive(Debug)]
pub struct PeerRules {
    pub lan_peers: LanPeers,
    /// Reachable whatever the rules below say.
    pub allowed: Vec<PeerRange>,
    /// Never reachable (unless also in `allowed`).
    pub denied: Vec<PeerRange>,
    /// The addresses of this computer's network interfaces.
    own: RwLock<Vec<IpAddr>>,
}

/// Why a peer address is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// This computer itself (127.0.0.1).
    Loopback = 0,
    /// Link-local addresses, which include cloud metadata services.
    LinkLocal = 1,
    /// Not the address of one device: 0.0.0.0, multicast, broadcast.
    NotADevice = 2,
    /// A private (local network) address, from a public relay.
    LocalNetwork = 3,
    /// An address of this computer's own interfaces, from a public relay.
    OwnAddress = 4,
    /// Listed under `denied_peers`.
    Denied = 5,
}

impl Refused {
    fn as_str(self) -> &'static str {
        match self {
            Refused::Loopback | Refused::OwnAddress => "an address of this computer itself",
            Refused::LinkLocal => "a link-local address",
            Refused::NotADevice => "not the address of a device",
            Refused::LocalNetwork => "a local-network address",
            Refused::Denied => "an address listed under denied_peers",
        }
    }
}

impl PeerRules {
    pub fn new(lan_peers: LanPeers, allowed: Vec<PeerRange>, denied: Vec<PeerRange>) -> Self {
        Self {
            lan_peers,
            allowed,
            denied,
            own: RwLock::new(Vec::new()),
        }
    }

    /// Tells the rules which addresses this computer has right now.
    pub fn set_own_addresses(&self, addresses: Vec<IpAddr>) {
        let addresses: Vec<IpAddr> = addresses.iter().map(IpAddr::to_canonical).collect();
        *self.own.write().unwrap_or_else(|p| p.into_inner()) = addresses;
    }

    fn is_own(&self, ip: &IpAddr) -> bool {
        self.own
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains(ip)
    }

    /// Checks a peer address for a session whose relay address is
    /// `relay_ip`.
    pub fn check(&self, peer: SocketAddr, relay_ip: IpAddr) -> Result<(), Refused> {
        let ip = peer.ip().to_canonical();
        let peer = SocketAddr::new(ip, peer.port());
        // Never, whatever the lists say: nothing a session could talk to.
        if peer.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
            return Err(Refused::NotADevice);
        }
        if matches!(ip, IpAddr::V4(v4) if v4.is_broadcast()) {
            return Err(Refused::NotADevice);
        }
        if self.allowed.iter().any(|range| range.contains(peer)) {
            return Ok(());
        }
        if self.denied.iter().any(|range| range.contains(peer)) {
            return Err(Refused::Denied);
        }
        match ip {
            IpAddr::V4(v4) if v4.is_link_local() => return Err(Refused::LinkLocal),
            IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => {
                return Err(Refused::LinkLocal)
            }
            _ => {}
        }
        let relay_ip = relay_ip.to_canonical();
        if ip.is_loopback() {
            // Only a relay that itself lives on 127.0.0.1 (tests, local
            // development) may talk to this computer.
            return if relay_ip.is_loopback() {
                Ok(())
            } else {
                Err(Refused::Loopback)
            };
        }
        // A relay for the local network is used by the people on it, and
        // one of them may sit at this computer. A relay with a public
        // address is used by people elsewhere, who have no business with
        // what else runs here: packets that never leave this computer pass
        // no firewall.
        let local_relay = relay_ip.is_loopback() || net::is_private(&relay_ip);
        if !local_relay && self.is_own(&ip) {
            return Err(Refused::OwnAddress);
        }
        if net::is_private(&ip) {
            let allowed = match self.lan_peers {
                LanPeers::Allow => true,
                LanPeers::Deny => false,
                // A relay on a local network is there for that network.
                LanPeers::Auto => local_relay,
            };
            if !allowed {
                return Err(Refused::LocalNetwork);
            }
        }
        Ok(())
    }
}

/// Finds the local address a client connected to, where that is known.
pub type Dialed = Arc<dyn Fn(SocketAddr) -> Option<IpAddr> + Send + Sync>;

/// Opens relay sockets for one listener, and keeps the books on its
/// sessions.
pub struct Relays {
    pub listener: Arc<Listener>,
    pub sessions: Arc<Sessions>,
    /// Relay sockets bind to the address the server listens on.
    pub bind_ip: IpAddr,
    /// The addresses clients see; kept current while the server runs.
    pub addresses: Arc<RwLock<AddressBook>>,
    pub ports: Option<(u16, u16)>,
    pub rules: Arc<PeerRules>,
    /// For TCP and TLS listeners.
    pub dialed: Option<Dialed>,
}

impl Relays {
    async fn bind(&self, port: u16) -> io::Result<UdpSocket> {
        UdpSocket::bind(SocketAddr::new(self.bind_ip, port)).await
    }

    /// Binds a free port of `min..=max`, starting at a random one, so even a
    /// small range can be used up completely.
    async fn bind_in_range(&self, min: u16, max: u16) -> Result<UdpSocket, Error> {
        let count = u32::from(max - min) + 1;
        let start = rand::rng().random_range(0..count);
        for i in 0..count {
            let port = min + ((start + i) % count) as u16;
            if let Ok(socket) = self.bind(port).await {
                return Ok(socket);
            }
        }
        Err(Error::ErrMaxRetriesExceeded)
    }

    fn book(&self) -> std::sync::RwLockReadGuard<'_, AddressBook> {
        self.addresses.read().unwrap_or_else(|p| p.into_inner())
    }
}

#[async_trait]
impl RelayAddressGenerator for Relays {
    fn supports_family(&self, use_ipv4: bool) -> bool {
        self.book().primary.is_ipv4() == use_ipv4
    }

    async fn allocate_conn(
        &self,
        client: SocketAddr,
        use_ipv4: bool,
        requested_port: u16,
    ) -> Result<Relay, Error> {
        let dialed = self.dialed.as_ref().and_then(|dialed| dialed(client));
        let relay_ip = self.book().select(client.ip(), dialed);
        if relay_ip.is_ipv4() != use_ipv4 {
            return Err(Error::ErrInvalidRequestedFamilyValue);
        }
        let socket = match (self.ports, requested_port) {
            (Some((min, max)), port) if port != 0 && !(min..=max).contains(&port) => {
                return Err(Error::Other(
                    "requested relay port is outside the configured range".into(),
                ))
            }
            (_, port) if port != 0 => self.bind(port).await?,
            (Some((min, max)), _) => self.bind_in_range(min, max).await?,
            (None, _) => self.bind(0).await?,
        };
        let relay_addr = SocketAddr::new(relay_ip, socket.local_addr()?.port());
        let conn = RelayConn {
            socket: RwLock::new(Some(Arc::new(socket))),
            relay_addr,
            sessions: Arc::clone(&self.sessions),
            rules: Arc::clone(&self.rules),
            live: OnceLock::new(),
        };
        Ok((Arc::new(conn), relay_addr))
    }
}

impl Observer for Relays {
    fn admit(&self, client: SocketAddr, username: &str) -> Result<(), Refusal> {
        self.sessions
            .admit(self.listener.transport, client, username)
    }

    fn open(
        &self,
        info: &AllocationInfo,
        relay: &Arc<dyn Conn + Send + Sync>,
        handle: AllocationHandle,
    ) -> Result<(), Refusal> {
        let Some(conn) = relay.as_any().downcast_ref::<RelayConn>() else {
            return Err(Refusal::Capacity);
        };
        let live = self.sessions.open(
            &self.listener,
            info.five_tuple.src_addr,
            &info.username,
            info.relay_addr,
        )?;
        let _ = live.session.stop.set(handle);
        if let Err(live) = conn.live.set(live) {
            // A socket carries one session.
            self.sessions.forget(&live.session);
            return Err(Refusal::Capacity);
        }
        Ok(())
    }

    fn closed(&self, _info: &AllocationInfo, relay: &Arc<dyn Conn + Send + Sync>, why: Ended) {
        let live = relay
            .as_any()
            .downcast_ref::<RelayConn>()
            .and_then(|conn| conn.live.get());
        if let Some(live) = live {
            self.sessions.closed(&live.session, why);
        }
    }

    fn login_failed(
        &self,
        client: SocketAddr,
        username: &str,
        why: LoginFailure,
        paused: Option<Duration>,
    ) {
        self.sessions
            .login_failed(self.listener.transport, client, username, why, paused);
    }
}

/// The relay socket of one session.
///
/// It becomes a session when the engine starts an allocation on it. A
/// socket the engine only tried (looking for an even port) or keeps in
/// reserve never does.
struct RelayConn {
    /// `None` once the session is over.
    socket: RwLock<Option<Arc<UdpSocket>>>,
    relay_addr: SocketAddr,
    sessions: Arc<Sessions>,
    rules: Arc<PeerRules>,
    live: OnceLock<Live>,
}

fn ended() -> webrtc_util::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "the relay session ended").into()
}

impl RelayConn {
    fn socket(&self) -> Option<Arc<UdpSocket>> {
        self.socket
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn close_socket(&self) {
        self.socket
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }

    fn refuse(&self, session: &Session, peer: SocketAddr, reason: Refused) {
        session.blocked.fetch_add(1, Ordering::Relaxed);
        self.sessions.explain(session, peer, reason);
    }
}

#[async_trait]
impl Conn for RelayConn {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.recv_from(buf).await?.0)
    }

    /// The next packet for the client: from the network, or from another
    /// session of this server. Fails when the socket has stopped working,
    /// which makes the engine end the allocation.
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        enum Next {
            Network(io::Result<(usize, SocketAddr)>),
            Switched(Option<(Vec<u8>, SocketAddr)>),
        }
        let (Some(socket), Some(live)) = (self.socket(), self.live.get()) else {
            return Err(ended());
        };
        let session = &live.session;
        let mut inbox = live.inbox.lock().await;
        let mut errors = 0u32;
        loop {
            let next = tokio::select! {
                result = socket.recv_from(buf) => Next::Network(result),
                packet = inbox.recv() => Next::Switched(packet),
            };
            match next {
                Next::Network(Ok((n, from))) => {
                    errors = 0;
                    if let Err(reason) = self.rules.check(from, self.relay_addr.ip()) {
                        self.refuse(session, from, reason);
                        continue;
                    }
                    session.received.fetch_add(n as u64, Ordering::Relaxed);
                    return Ok((n, from));
                }
                // Windows reports the ICMP errors of earlier sends here
                // ("connection reset"); the socket itself is fine.
                Next::Network(Err(e)) => {
                    errors += 1;
                    if errors >= MAX_SOCKET_ERRORS {
                        return Err(e.into());
                    }
                    if errors > 8 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
                Next::Switched(Some((data, from))) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    session.received.fetch_add(n as u64, Ordering::Relaxed);
                    return Ok((n, from));
                }
                Next::Switched(None) => return Err(ended()),
            }
        }
    }

    async fn send(&self, _buf: &[u8]) -> webrtc_util::Result<usize> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    /// Sends a packet of the client to a peer. Like UDP itself, this never
    /// fails: what can't or mustn't be delivered is dropped.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let (Some(socket), Some(live)) = (self.socket(), self.live.get()) else {
            return Ok(buf.len());
        };
        let session = &live.session;
        let target = SocketAddr::new(target.ip().to_canonical(), target.port());
        // Another session of this server: hand the packet over directly.
        // The receiver sees our relay address as the sender, exactly as it
        // would over the network.
        if let Some(peer) = self.sessions.route(target) {
            session.sent.fetch_add(buf.len() as u64, Ordering::Relaxed);
            let _ = peer.inbox.try_send((buf.to_vec(), self.relay_addr));
            return Ok(buf.len());
        }
        if let Err(reason) = self.rules.check(target, self.relay_addr.ip()) {
            self.refuse(session, target, reason);
            return Ok(buf.len());
        }
        if let Ok(n) = socket.send_to(buf, target).await {
            session.sent.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(buf.len())
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        match self.socket() {
            Some(socket) => Ok(socket.local_addr()?),
            None => Ok(self.relay_addr),
        }
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// Called by the engine when the allocation is over, or when it has no
    /// use for the socket after all.
    async fn close(&self) -> webrtc_util::Result<()> {
        self.close_socket();
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

impl Drop for RelayConn {
    fn drop(&mut self) {
        if let Some(live) = self.live.get() {
            self.sessions.forget(&live.session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(lan_peers: LanPeers) -> PeerRules {
        PeerRules::new(lan_peers, Vec::new(), Vec::new())
    }

    fn check(lan_peers: LanPeers, peer: &str, relay: &str) -> Result<(), Refused> {
        rules(lan_peers).check(peer.parse().unwrap(), relay.parse().unwrap())
    }

    fn ranges(list: &[&str]) -> Vec<PeerRange> {
        list.iter().map(|r| r.parse().unwrap()).collect()
    }

    #[test]
    fn a_public_relay_does_not_reach_into_the_local_network() {
        let public = "203.0.113.9";
        assert_eq!(check(LanPeers::Auto, "198.51.100.7:5000", public), Ok(()));
        for peer in [
            "192.168.1.1:53",
            "10.0.0.5:8080",
            "172.16.3.4:1",
            "100.64.0.9:1",
            "[fd00::1]:53",
        ] {
            assert_eq!(
                check(LanPeers::Auto, peer, public),
                Err(Refused::LocalNetwork),
                "{peer}"
            );
            assert_eq!(check(LanPeers::Allow, peer, public), Ok(()), "{peer}");
        }
        // Never, whatever the setting says.
        for (peer, reason) in [
            ("127.0.0.1:53", Refused::Loopback),
            ("[::1]:53", Refused::Loopback),
            ("[::ffff:127.0.0.1]:53", Refused::Loopback),
            ("169.254.169.254:80", Refused::LinkLocal),
            ("[fe80::1]:80", Refused::LinkLocal),
            ("0.0.0.0:80", Refused::NotADevice),
            ("224.0.0.251:5353", Refused::NotADevice),
            ("255.255.255.255:67", Refused::NotADevice),
            ("198.51.100.7:0", Refused::NotADevice),
        ] {
            assert_eq!(check(LanPeers::Allow, peer, public), Err(reason), "{peer}");
        }
    }

    #[test]
    fn a_relay_for_the_local_network_reaches_it() {
        let lan = "192.168.1.5";
        assert_eq!(check(LanPeers::Auto, "192.168.1.23:5000", lan), Ok(()));
        assert_eq!(check(LanPeers::Auto, "198.51.100.7:5000", lan), Ok(()));
        assert_eq!(
            check(LanPeers::Deny, "192.168.1.23:5000", lan),
            Err(Refused::LocalNetwork)
        );
        assert_eq!(
            check(LanPeers::Auto, "127.0.0.1:5000", lan),
            Err(Refused::Loopback)
        );
        // A relay on 127.0.0.1 (tests) may talk to 127.0.0.1.
        assert_eq!(check(LanPeers::Auto, "127.0.0.1:5000", "127.0.0.1"), Ok(()));
    }

    #[test]
    fn a_public_relay_does_not_reach_the_computer_it_runs_on() {
        let rules = rules(LanPeers::Allow);
        rules.set_own_addresses(vec![
            "203.0.113.9".parse().unwrap(),
            "10.0.0.5".parse().unwrap(),
            "2001:db8::9".parse().unwrap(),
        ]);
        let public: IpAddr = "203.0.113.9".parse().unwrap();
        let check = |peer: &str, relay: IpAddr| rules.check(peer.parse().unwrap(), relay);
        // Its public address, on a port that is not a session.
        assert_eq!(check("203.0.113.9:53", public), Err(Refused::OwnAddress));
        assert_eq!(
            check("[::ffff:203.0.113.9]:53", public),
            Err(Refused::OwnAddress)
        );
        // Its address on a private network too, even where that network is
        // reachable.
        assert_eq!(check("10.0.0.5:11211", public), Err(Refused::OwnAddress));
        assert_eq!(check("10.0.0.6:11211", public), Ok(()));
        assert_eq!(
            check("[2001:db8::9]:53", "2001:db8::9".parse().unwrap()),
            Err(Refused::OwnAddress)
        );
        // Everybody else's addresses are fine.
        assert_eq!(check("203.0.113.10:53", public), Ok(()));
        // A relay for the local network: somebody may sit at this computer.
        let lan: IpAddr = "10.0.0.5".parse().unwrap();
        assert_eq!(check("10.0.0.5:5000", lan), Ok(()));
        assert_eq!(check("203.0.113.9:5000", lan), Ok(()));
    }

    #[test]
    fn listed_addresses_are_allowed_or_denied_first() {
        let mut rules = rules(LanPeers::Auto);
        rules.allowed = ranges(&[
            "192.168.7.0/24",
            "203.0.113.9:10000-20000",
            "127.0.0.1:8080",
            "198.51.100.200",
        ]);
        rules.denied = ranges(&["198.51.100.0/24", "[2001:db8:bad::/48]"]);
        rules.set_own_addresses(vec!["203.0.113.9".parse().unwrap()]);
        let public: IpAddr = "203.0.113.9".parse().unwrap();
        fn at(rules: &PeerRules, peer: &str) -> Result<(), Refused> {
            rules.check(peer.parse().unwrap(), "203.0.113.9".parse().unwrap())
        }
        let check = |peer: &str| at(&rules, peer);
        assert_eq!(
            rules.check("198.51.100.200:1".parse().unwrap(), public),
            Ok(())
        );

        // Denied, though it is an ordinary internet address.
        assert_eq!(check("198.51.100.7:5000"), Err(Refused::Denied));
        assert_eq!(check("[2001:db8:bad::1]:5000"), Err(Refused::Denied));
        assert_eq!(check("[2001:db8:1::1]:5000"), Ok(()));
        // Allowed wins over denied…
        assert_eq!(check("198.51.100.200:5000"), Ok(()));
        // …over the local network…
        assert_eq!(check("192.168.7.20:5000"), Ok(()));
        assert_eq!(check("192.168.8.20:5000"), Err(Refused::LocalNetwork));
        // …and over this computer's own addresses, port by port.
        assert_eq!(check("203.0.113.9:15000"), Ok(()));
        assert_eq!(check("203.0.113.9:53"), Err(Refused::OwnAddress));
        assert_eq!(check("127.0.0.1:8080"), Ok(()));
        assert_eq!(check("127.0.0.1:8081"), Err(Refused::Loopback));
        // Nothing allows what is not a device.
        rules.allowed = ranges(&["0.0.0.0/0", "::/0"]);
        assert_eq!(at(&rules, "224.0.0.251:5353"), Err(Refused::NotADevice));
        assert_eq!(at(&rules, "198.51.100.7:0"), Err(Refused::NotADevice));
        assert_eq!(
            at(&rules, "169.254.169.254:80"),
            Ok(()),
            "explicitly allowed"
        );
    }

    #[test]
    fn sessions_are_counted_and_ended() {
        let sessions = Sessions::default();
        let listener = Listener::new(1, Transport::Tcp);
        let client: SocketAddr = "192.0.2.7:5000".parse().unwrap();
        let relay: SocketAddr = "203.0.113.9:50000".parse().unwrap();

        let live = sessions.open(&listener, client, "alice", relay).unwrap();
        live.session.sent.store(100, Ordering::Relaxed);
        live.session.received.store(50, Ordering::Relaxed);
        assert!(sessions.has_client(1, client));
        assert!(!sessions.has_client(2, client));
        let list = sessions.list();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].id, list[0].user.as_str()), (1, "alice"));
        assert_eq!((list[0].sent, list[0].received), (100, 50));

        // Its connection closes: the relay socket is told to stop.
        assert!(!live.is_ended());
        sessions.client_gone(1, client);
        assert!(live.is_ended());
        assert!(sessions.list().is_empty());
        assert!(!sessions.has_client(1, client));
        let stats = sessions.stats();
        assert_eq!((stats.active_allocations, stats.total_allocations), (0, 1));
        assert_eq!(
            (stats.sent_bytes, stats.received_bytes, stats.relayed_bytes),
            (100, 50, 150)
        );
        // Ending it twice changes nothing, and neither does the engine
        // saying that it is over.
        assert!(!sessions.disconnect(1));
        sessions.closed(&live.session, Ended::RelayStopped);
        sessions.forget(&live.session);
        assert_eq!(sessions.stats(), stats);

        // Closed by the engine: off the books without being told to stop.
        let live = sessions.open(&listener, client, "alice", relay).unwrap();
        assert_eq!(live.session.id, 2);
        sessions.closed(&live.session, Ended::Released);
        assert!(!live.is_ended());
        assert!(sessions.list().is_empty());

        // By number.
        let a = sessions.open(&listener, client, "alice", relay).unwrap();
        let other: SocketAddr = "203.0.113.9:50001".parse().unwrap();
        let b = sessions
            .open(&listener, "192.0.2.8:6000".parse().unwrap(), "bob", other)
            .unwrap();
        assert!(sessions.disconnect(a.session.id));
        assert!(a.is_ended() && !b.is_ended());
        assert_eq!(sessions.list().len(), 1);
        assert_eq!(sessions.stats().total_allocations, 4);
    }

    #[test]
    fn sessions_are_limited() {
        let sessions = Sessions::new(Quotas {
            total: 5,
            per_address: 2,
            per_user: 3,
        });
        let listener = Listener::new(0, Transport::Udp);
        let client = |ip: &str, port: u16| SocketAddr::new(ip.parse().unwrap(), port);
        let relay = |port: u16| SocketAddr::from(([203, 0, 113, 9], port));
        let admit = |c: SocketAddr, user: &str| sessions.admit(Transport::Udp, c, user);

        // Two per address, whatever the port.
        let a1 = sessions
            .open(&listener, client("192.0.2.7", 1), "alice", relay(1))
            .unwrap();
        let _a2 = sessions
            .open(&listener, client("192.0.2.7", 2), "bob", relay(2))
            .unwrap();
        assert_eq!(admit(client("192.0.2.7", 3), "carol"), Err(Refusal::Quota));
        assert!(sessions
            .open(&listener, client("192.0.2.7", 3), "carol", relay(3))
            .is_err());
        // An IPv6 /64 is one address.
        let _b1 = sessions
            .open(&listener, client("2001:db8::1", 1), "dave", relay(4))
            .unwrap();
        let _b2 = sessions
            .open(&listener, client("2001:db8::2", 1), "erin", relay(5))
            .unwrap();
        assert_eq!(
            admit(client("2001:db8::3", 1), "frank"),
            Err(Refusal::Quota)
        );
        assert_eq!(admit(client("2001:db8:0:1::3", 1), "frank"), Ok(()));
        // A session that ends makes room.
        sessions.closed(&a1.session, Ended::Released);
        assert_eq!(admit(client("192.0.2.7", 3), "carol"), Ok(()));

        // Three per user, wherever from.
        let _c1 = sessions
            .open(&listener, client("192.0.2.8", 1), "bob", relay(6))
            .unwrap();
        let _d1 = sessions
            .open(&listener, client("192.0.2.11", 1), "zed", relay(8))
            .unwrap();
        assert_eq!(sessions.list().len(), 5);
        // The server is full now.
        assert_eq!(admit(client("192.0.2.9", 1), "zoe"), Err(Refusal::Capacity));
        assert!(sessions.disconnect(3));
        assert!(sessions.disconnect(4));
        let _c2 = sessions
            .open(&listener, client("192.0.2.9", 1), "bob", relay(7))
            .unwrap();
        assert_eq!(admit(client("192.0.2.10", 1), "bob"), Err(Refusal::Quota));
        assert_eq!(admit(client("192.0.2.10", 1), "zoe"), Ok(()));
        assert_eq!(sessions.stats().refused_sessions, 5);

        // The books are empty again when every session is gone.
        for info in sessions.list() {
            sessions.disconnect(info.id);
        }
        let registry = sessions.read();
        assert!(registry.per_address.is_empty() && registry.per_user.is_empty());
        assert!(registry.by_client.is_empty());
    }

    #[test]
    fn failed_logins_are_counted() {
        let sessions = Sessions::default();
        let client: SocketAddr = "192.0.2.7:5000".parse().unwrap();
        for _ in 0..20 {
            sessions.login_failed(
                Transport::Udp,
                client,
                "who\u{7}ever",
                LoginFailure::WrongPassword,
                Some(Duration::from_secs(60)),
            );
        }
        assert_eq!(sessions.stats().failed_logins, 20);
    }
}
