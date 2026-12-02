//! Relay sockets and the sessions that own them.
//!
//! The TURN library asks a [`RelayAddressGenerator`] for a socket whenever a
//! client allocates a relay. Everything YourTURN adds to relaying lives in
//! the socket handed back here ([`RelayConn`]), without touching the
//! protocol engine:
//!
//! * traffic is counted in both directions, per session;
//! * packets to and from addresses a relay must not reach are dropped
//!   ([`PeerRules`]);
//! * two sessions of this server exchange packets inside the process, so a
//!   router never has to send them back to us ("hairpin");
//! * a session can be ended from outside (its TCP connection closed, or
//!   somebody disconnected it).

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rand::Rng as _;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use turn::relay::RelayAddressGenerator;
use webrtc_util::Conn;

use crate::config::LanPeers;
use crate::logging::printable;
use crate::net::{self, AddressBook};

/// Packets waiting to be handed from one session to another.
const SWITCH_QUEUE: usize = 256;
/// How long a session closed by the library waits for its close
/// notification before it is dropped from the books.
const CLOSING_TTL: Duration = Duration::from_secs(30);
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
///
/// The TURN library handles the messages of a listener one after the other,
/// so "the client whose message arrived last" is the client a relay is
/// being allocated for. That is how a relay learns who it belongs to.
#[derive(Debug)]
pub struct Listener {
    pub id: usize,
    pub transport: Transport,
    current: Mutex<Option<(SocketAddr, Option<IpAddr>)>>,
}

impl Listener {
    pub fn new(id: usize, transport: Transport) -> Arc<Self> {
        Arc::new(Self {
            id,
            transport,
            current: Mutex::new(None),
        })
    }

    /// Called right before a message of `client` is handed to the library.
    /// `dialed` is the local address the client connected to, if known.
    pub fn handling(&self, client: SocketAddr, dialed: Option<IpAddr>) {
        *lock(&self.current) = Some((client, dialed));
    }

    fn current(&self) -> Option<(SocketAddr, Option<IpAddr>)> {
        *lock(&self.current)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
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
}

/// One relay session, as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u64,
    /// Unknown for the first moment of a session.
    pub user: Option<String>,
    pub client: SocketAddr,
    pub transport: Transport,
    pub relay_addr: SocketAddr,
    pub seconds: u64,
    pub sent: u64,
    pub received: u64,
}

/// A session the library closed (released by its client, or expired).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed {
    pub client: SocketAddr,
    pub transport: Transport,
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
    /// Its relay socket stopped working.
    SocketFailed,
}

struct Session {
    id: u64,
    listener: usize,
    client: SocketAddr,
    transport: Transport,
    relay_addr: SocketAddr,
    since: Instant,
    user: OnceLock<String>,
    sent: AtomicU64,
    received: AtomicU64,
    blocked: AtomicU64,
    /// Packets from other sessions of this server.
    inbox: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    kill: watch::Sender<bool>,
}

impl Session {
    fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id,
            user: self.user.get().cloned(),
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
        let from = format!("{} ({})", self.client, self.transport.as_str());
        match self.user.get() {
            Some(user) => format!("user \"{}\" from {from}", printable(user)),
            None => from,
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
    /// Closed by the library; its close notification (which knows the user
    /// name) takes them out.
    closing: VecDeque<(Instant, Arc<Session>)>,
    total: u64,
    closed_sent: u64,
    closed_received: u64,
    closed_blocked: u64,
}

impl Registry {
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
    kill: watch::Receiver<bool>,
}

impl Live {
    /// Whether this server ended the session.
    #[cfg(test)]
    pub(crate) fn is_ended(&self) -> bool {
        *self.kill.borrow()
    }
}

/// Every relay session of a running server.
#[derive(Default)]
pub struct Sessions {
    registry: RwLock<Registry>,
    /// Kinds of refused addresses already explained in the log.
    explained: AtomicU8,
    /// Signalled when a session opens.
    opened: tokio::sync::Notify,
}

impl Sessions {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Registry> {
        self.registry.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Registry> {
        self.registry.write().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn open(
        &self,
        listener: &Listener,
        client: SocketAddr,
        relay_addr: SocketAddr,
    ) -> Live {
        let (inbox, inbox_rx) = mpsc::channel(SWITCH_QUEUE);
        let (kill, kill_rx) = watch::channel(false);
        let mut registry = self.write();
        registry.next_id += 1;
        registry.total += 1;
        let session = Arc::new(Session {
            id: registry.next_id,
            listener: listener.id,
            client,
            transport: listener.transport,
            relay_addr,
            since: Instant::now(),
            user: OnceLock::new(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            inbox,
            kill,
        });
        registry.open.insert(relay_addr, Arc::clone(&session));
        registry
            .by_client
            .entry((listener.id, client))
            .or_insert(relay_addr);
        drop(registry);
        self.opened.notify_one();
        Live {
            session,
            inbox: tokio::sync::Mutex::new(inbox_rx),
            kill: kill_rx,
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

    /// Waits until a session opens.
    pub async fn opened(&self) {
        self.opened.notified().await;
    }

    /// Whether a session still waits for its user name.
    pub fn has_unnamed(&self) -> bool {
        self.read().open.values().any(|s| s.user.get().is_none())
    }

    /// Records who a session belongs to. Returns the session if the name is
    /// new.
    pub fn set_user(&self, relay_addr: SocketAddr, user: &str) -> Option<SessionInfo> {
        let registry = self.read();
        let session = registry.open.get(&relay_addr)?;
        session.user.set(user.to_owned()).ok()?;
        Some(session.info())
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

    /// Ends a session from our side: its relay socket stops, which makes the
    /// library drop the allocation.
    fn end(&self, session: &Session, reason: EndReason) -> bool {
        if !self.write().retire(session) {
            return false;
        }
        let _ = session.kill.send(true);
        let (sent, received) = session.bytes();
        log::info!(
            "Relay session ended: {} - {} (sent {}, received {})",
            session.who(),
            match reason {
                EndReason::ConnectionClosed => "its connection closed",
                EndReason::Disconnected => "disconnected here",
                EndReason::SocketFailed => "its relay socket failed",
            },
            crate::server::format_bytes(sent),
            crate::server::format_bytes(received)
        );
        true
    }

    /// The library closed a session; its close notification follows.
    fn closed_by_engine(&self, session: &Arc<Session>) {
        let mut registry = self.write();
        if registry.retire(session) {
            let now = Instant::now();
            while registry
                .closing
                .front()
                .is_some_and(|(at, _)| now.duration_since(*at) > CLOSING_TTL)
            {
                registry.closing.pop_front();
            }
            registry.closing.push_back((now, Arc::clone(session)));
        }
    }

    /// The close notification of a session the library closed.
    pub fn finish(&self, relay_addr: SocketAddr) -> Option<Closed> {
        let mut registry = self.write();
        // Notifications arrive in order, so the oldest entry for this
        // address is the right one even if the port is already reused.
        let index = registry
            .closing
            .iter()
            .position(|(_, s)| s.relay_addr == relay_addr)?;
        let (_, session) = registry.closing.remove(index)?;
        let (sent, received) = session.bytes();
        Some(Closed {
            client: session.client,
            transport: session.transport,
            sent,
            received,
        })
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
        match reason {
            Refused::LocalNetwork => log::info!(
                "Not relaying between {} and {peer}: a local-network address, and the relay \
                 address {} is not. Normal while devices look for a way to connect; such packets \
                 are dropped from now on without a log line. If devices on this server's own \
                 network must be reachable through the relay, set lan_peers = \"allow\".",
                session.client,
                session.relay_addr.ip()
            ),
            _ => log::info!(
                "Not relaying between {} and {peer}: {}. Such packets are dropped from now on \
                 without a log line.",
                session.client,
                reason.as_str()
            ),
        }
    }
}

/// Which addresses sessions may exchange packets with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerRules {
    pub lan_peers: LanPeers,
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
}

impl Refused {
    fn as_str(self) -> &'static str {
        match self {
            Refused::Loopback => "an address of this computer itself",
            Refused::LinkLocal => "a link-local address",
            Refused::NotADevice => "not the address of a device",
            Refused::LocalNetwork => "a local-network address",
        }
    }
}

impl PeerRules {
    /// Checks a peer address for a session whose relay address is
    /// `relay_ip`.
    pub fn check(&self, peer: SocketAddr, relay_ip: IpAddr) -> Result<(), Refused> {
        let ip = peer.ip().to_canonical();
        if peer.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
            return Err(Refused::NotADevice);
        }
        match ip {
            IpAddr::V4(v4) if v4.is_broadcast() => return Err(Refused::NotADevice),
            IpAddr::V4(v4) if v4.is_link_local() => return Err(Refused::LinkLocal),
            IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => {
                return Err(Refused::LinkLocal)
            }
            _ => {}
        }
        if ip.is_loopback() {
            // Only a relay that itself lives on 127.0.0.1 (tests, local
            // development) may talk to this computer.
            return if relay_ip.is_loopback() {
                Ok(())
            } else {
                Err(Refused::Loopback)
            };
        }
        if net::is_private(&ip) {
            let allowed = match self.lan_peers {
                LanPeers::Allow => true,
                LanPeers::Deny => false,
                // A relay on a local network is there for that network.
                LanPeers::Auto => relay_ip.is_loopback() || net::is_private(&relay_ip),
            };
            if !allowed {
                return Err(Refused::LocalNetwork);
            }
        }
        Ok(())
    }
}

/// Opens relay sockets for one listener.
pub struct Relays {
    pub listener: Arc<Listener>,
    pub sessions: Arc<Sessions>,
    /// Relay sockets bind to the address the server listens on.
    pub bind_ip: IpAddr,
    /// The addresses clients see; kept current while the server runs.
    pub addresses: Arc<RwLock<AddressBook>>,
    pub ports: Option<(u16, u16)>,
    pub rules: PeerRules,
}

impl Relays {
    async fn bind(&self, port: u16) -> io::Result<UdpSocket> {
        UdpSocket::bind(SocketAddr::new(self.bind_ip, port)).await
    }

    /// Binds a free port of `min..=max`, starting at a random one, so even a
    /// small range can be used up completely.
    async fn bind_in_range(&self, min: u16, max: u16) -> Result<UdpSocket, turn::Error> {
        let count = u32::from(max - min) + 1;
        let start = rand::rng().random_range(0..count);
        for i in 0..count {
            let port = min + ((start + i) % count) as u16;
            if let Ok(socket) = self.bind(port).await {
                return Ok(socket);
            }
        }
        Err(turn::Error::ErrMaxRetriesExceeded)
    }

    fn book(&self) -> std::sync::RwLockReadGuard<'_, AddressBook> {
        self.addresses.read().unwrap_or_else(|p| p.into_inner())
    }
}

#[async_trait]
impl RelayAddressGenerator for Relays {
    fn validate(&self) -> Result<(), turn::Error> {
        Ok(())
    }

    fn supports_family(&self, use_ipv4: bool) -> bool {
        self.book().primary.is_ipv4() == use_ipv4
    }

    async fn allocate_conn(
        &self,
        use_ipv4: bool,
        requested_port: u16,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr), turn::Error> {
        let (client, dialed) = self
            .listener
            .current()
            .ok_or_else(|| turn::Error::Other("no client for this relay".into()))?;
        let relay_ip = self.book().select(client.ip(), dialed);
        if relay_ip.is_ipv4() != use_ipv4 {
            return Err(turn::Error::ErrInvalidRequestedFamilyValue);
        }
        let socket = match (self.ports, requested_port) {
            (Some((min, max)), port) if port != 0 && !(min..=max).contains(&port) => {
                return Err(turn::Error::Other(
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
            client,
            listener: Arc::clone(&self.listener),
            sessions: Arc::clone(&self.sessions),
            rules: self.rules,
            live: OnceLock::new(),
        };
        Ok((Arc::new(conn), relay_addr))
    }
}

/// The relay socket of one session.
///
/// It becomes a session when the library starts using it. A socket the
/// library only tried (looking for an even port) or keeps in reserve never
/// does.
struct RelayConn {
    /// `None` once the session is over.
    socket: RwLock<Option<Arc<UdpSocket>>>,
    relay_addr: SocketAddr,
    client: SocketAddr,
    listener: Arc<Listener>,
    sessions: Arc<Sessions>,
    rules: PeerRules,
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

    fn live(&self) -> &Live {
        self.live.get_or_init(|| {
            self.sessions
                .open(&self.listener, self.client, self.relay_addr)
        })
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
    /// session of this server. Fails once this server ended the session,
    /// which makes the library drop the allocation.
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        enum Next {
            Network(io::Result<(usize, SocketAddr)>),
            Switched(Option<(Vec<u8>, SocketAddr)>),
            Ended,
        }
        let Some(socket) = self.socket() else {
            // Closed by the library, which stops asking in a moment. An
            // error here would make it remove the client's allocation, and
            // by now that may be a new one.
            return std::future::pending().await;
        };
        let live = self.live();
        let session = &live.session;
        let mut kill = live.kill.clone();
        let mut inbox = live.inbox.lock().await;
        let mut errors = 0u32;
        loop {
            let next = if *kill.borrow() {
                Next::Ended
            } else {
                tokio::select! {
                    result = socket.recv_from(buf) => Next::Network(result),
                    packet = inbox.recv() => Next::Switched(packet),
                    _ = kill.wait_for(|ended| *ended) => Next::Ended,
                }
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
                        self.close_socket();
                        self.sessions.end(session, EndReason::SocketFailed);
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
                Next::Switched(None) | Next::Ended => {
                    self.close_socket();
                    return Err(ended());
                }
            }
        }
    }

    async fn send(&self, _buf: &[u8]) -> webrtc_util::Result<usize> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    /// Sends a packet of the client to a peer. Like UDP itself, this never
    /// fails: what can't or mustn't be delivered is dropped.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let Some(socket) = self.socket() else {
            return Ok(buf.len());
        };
        let session = &self.live().session;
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

    /// Called by the library when it closes the allocation (the client
    /// released it, or it expired), right before its close notification.
    ///
    /// The session is not "killed" here: the library is already taking the
    /// allocation apart, and a failing `recv_from` would make it remove
    /// whatever allocation the client holds by then.
    async fn close(&self) -> webrtc_util::Result<()> {
        self.close_socket();
        if let Some(live) = self.live.get() {
            self.sessions.closed_by_engine(&live.session);
        }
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

    fn check(lan_peers: LanPeers, peer: &str, relay: &str) -> Result<(), Refused> {
        PeerRules { lan_peers }.check(peer.parse().unwrap(), relay.parse().unwrap())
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
    fn sessions_are_counted_and_ended() {
        let sessions = Sessions::default();
        let listener = Listener::new(1, Transport::Tcp);
        let client: SocketAddr = "192.0.2.7:5000".parse().unwrap();
        let relay: SocketAddr = "203.0.113.9:50000".parse().unwrap();

        let live = sessions.open(&listener, client, relay);
        live.session.sent.store(100, Ordering::Relaxed);
        live.session.received.store(50, Ordering::Relaxed);
        assert!(sessions.has_client(1, client));
        assert!(!sessions.has_client(2, client));
        assert!(sessions.has_unnamed());
        assert_eq!(sessions.set_user(relay, "alice").unwrap().id, 1);
        assert!(sessions.set_user(relay, "bob").is_none(), "named once");
        assert!(!sessions.has_unnamed());
        let list = sessions.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].user.as_deref(), Some("alice"));
        assert_eq!((list[0].sent, list[0].received), (100, 50));

        // Its connection closes: the relay socket is told to stop.
        assert!(!*live.kill.borrow());
        sessions.client_gone(1, client);
        assert!(*live.kill.borrow());
        assert!(sessions.list().is_empty());
        assert!(!sessions.has_client(1, client));
        let stats = sessions.stats();
        assert_eq!((stats.active_allocations, stats.total_allocations), (0, 1));
        assert_eq!(
            (stats.sent_bytes, stats.received_bytes, stats.relayed_bytes),
            (100, 50, 150)
        );
        // Ending it twice changes nothing.
        assert!(!sessions.disconnect(1));
        sessions.forget(&live.session);
        assert_eq!(sessions.stats(), stats);

        // Closed by the library: kept until its notification arrives.
        let live = sessions.open(&listener, client, relay);
        assert_eq!(live.session.id, 2);
        sessions.closed_by_engine(&live.session);
        assert!(!*live.kill.borrow());
        assert!(sessions.list().is_empty());
        assert_eq!(sessions.finish(relay).unwrap().client, client);
        assert!(sessions.finish(relay).is_none());

        // By number.
        let a = sessions.open(&listener, client, relay);
        let other: SocketAddr = "203.0.113.9:50001".parse().unwrap();
        let b = sessions.open(&listener, "192.0.2.8:6000".parse().unwrap(), other);
        assert!(sessions.disconnect(a.session.id));
        assert!(*a.kill.borrow() && !*b.kill.borrow());
        assert_eq!(sessions.list().len(), 1);
        assert_eq!(sessions.stats().total_allocations, 4);
    }
}
