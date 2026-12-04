//! TURN server lifecycle: start, live statistics and a clean stop that
//! releases the listening port before returning.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context as _};
use async_trait::async_trait;
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;
use webrtc_util::Conn;

use crate::api::ApiServer;
use crate::auth::Authenticator;
use crate::config::RuntimeConfig;
use crate::engine::server::config::{ListenerConfig, ServerConfig};
use crate::engine::server::guard::Limits;
use crate::engine::server::Server;
use crate::info::ServerInfo;
use crate::net::{self, AddressBook};
use crate::relay::{Dialed, Listener, PeerRules, Quotas, Relays, Sessions};
use crate::stream::{self, StreamConn, TlsSource};

pub use crate::relay::{SessionInfo, Stats, Transport};

/// Upper bound for waiting until the OS has released the listening socket.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often this computer's own addresses are looked up again.
const OWN_ADDRESS_INTERVAL: Duration = Duration::from_secs(10);
/// Most relay sessions at a time, unless the settings say otherwise.
pub const DEFAULT_MAX_SESSIONS: usize = 5000;
/// Open files kept free for everything that is neither a connection nor a
/// session: the listening sockets, the API and its clients, log files,
/// relay sockets held in reserve.
const SPARE_FILES: u64 = 128;

type SharedInfo = Arc<RwLock<Arc<ServerInfo>>>;

/// A running TURN server.
pub struct TurnServer {
    server: Arc<Server>,
    socket: Weak<UdpSocket>,
    /// TCP and TLS listeners.
    streams: Arc<[Arc<StreamConn>]>,
    info: SharedInfo,
    /// The addresses relays are announced on.
    addresses: Arc<RwLock<AddressBook>>,
    sessions: Arc<Sessions>,
    started: Instant,
    /// Keeps the peer rules informed of this computer's addresses.
    own_addresses: JoinHandle<()>,
    api: Option<ApiServer>,
}

impl TurnServer {
    /// Binds the UDP port (and the TCP/TLS ports, if on) and starts serving
    /// STUN and TURN requests.
    pub async fn start(cfg: &RuntimeConfig) -> anyhow::Result<Self> {
        let open_files = raise_open_file_limit();
        let bind_addr = SocketAddr::new(cfg.listen_ip, cfg.port);
        let socket = UdpSocket::bind(bind_addr)
            .await
            .map_err(|e| bind_error(e, bind_addr, "UDP"))?;
        let local_addr = socket.local_addr()?;
        let socket = Arc::new(socket);
        let socket_ref = Arc::downgrade(&socket);

        let limits = stream::Limits::for_open_files(open_files);
        let streams_on = cfg.tcp || cfg.tls.is_some();
        let quotas = session_quotas(
            cfg,
            open_files,
            if streams_on {
                limits.max_connections
            } else {
                0
            },
        );
        let sessions = Arc::new(Sessions::new(quotas));
        let addresses = Arc::new(RwLock::new(cfg.address_book()));
        let rules = Arc::new(PeerRules::new(
            cfg.lan_peers,
            cfg.allowed_peers.clone(),
            cfg.denied_peers.clone(),
        ));
        rules.set_own_addresses(net::own_addresses());
        let relays = |listener: &Arc<Listener>, dialed: Option<Dialed>| {
            Arc::new(Relays {
                listener: Arc::clone(listener),
                sessions: Arc::clone(&sessions),
                bind_ip: cfg.listen_ip,
                addresses: Arc::clone(&addresses),
                ports: cfg.relay_ports,
                rules: Arc::clone(&rules),
                dialed,
            })
        };
        let udp = relays(&Listener::new(0, Transport::Udp), None);
        let mut listener_configs = vec![ListenerConfig {
            conn: Arc::new(UdpListener { socket }),
            connection_oriented: false,
            relays: Arc::clone(&udp) as _,
            observer: udp,
        }];

        // TURN over TCP on the same port, and over TLS on its own port.
        let mut streams = Vec::new();
        let mut listeners = Vec::new();
        if cfg.tcp {
            listeners.push((local_addr, None));
        }
        if let Some(tls) = &cfg.tls {
            let source = Arc::new(TlsSource::load(&tls.cert, &tls.key)?);
            listeners.push((SocketAddr::new(cfg.listen_ip, tls.port), Some(source)));
        }
        for (addr, tls) in listeners {
            let transport = if tls.is_some() {
                Transport::Tls
            } else {
                Transport::Tcp
            };
            let tcp = TcpListener::bind(addr)
                .await
                .map_err(|e| bind_error(e, addr, transport.as_str()))?;
            let listener = Listener::new(listener_configs.len(), transport);
            let conn = Arc::new(StreamConn::new(
                tcp,
                tls,
                Arc::clone(&listener),
                Arc::clone(&sessions),
                limits,
            )?);
            // A relay is announced on the network its client connected over.
            let dialed: Dialed = {
                let conn = Arc::downgrade(&conn);
                Arc::new(move |client| conn.upgrade()?.dialed(client))
            };
            let relays = relays(&listener, Some(dialed));
            listener_configs.push(ListenerConfig {
                conn: Arc::clone(&conn) as Arc<dyn Conn + Send + Sync>,
                connection_oriented: true,
                relays: Arc::clone(&relays) as _,
                observer: relays,
            });
            streams.push(conn);
        }
        let streams: Arc<[Arc<StreamConn>]> = streams.into();

        let users = std::iter::once((cfg.username.clone(), cfg.password.clone()))
            .chain(cfg.users.iter().cloned());
        let auth = Authenticator::new(users, cfg.shared_secret.clone())?;

        let info: SharedInfo = Arc::new(RwLock::new(Arc::new(ServerInfo::new(cfg, local_addr))));
        let started = Instant::now();
        let stats = StatsHandle {
            sessions: Arc::clone(&sessions),
            streams: Arc::clone(&streams),
        };
        // Before the TURN server, so nothing has to be undone if its port
        // is taken.
        let api = match &cfg.api {
            Some(settings) => {
                Some(ApiServer::start(settings, stats, Arc::clone(&info), started).await?)
            }
            None => None,
        };

        let server = Server::new(ServerConfig {
            listeners: listener_configs,
            realm: cfg.realm.clone(),
            auth_handler: Arc::new(auth),
            channel_bind_timeout: Duration::ZERO,
            limits: Limits {
                login_failures: cfg.max_failed_logins,
                ..Limits::default()
            },
        })
        .await
        .context("could not start the TURN server")?;
        let server = Arc::new(server);

        let own_addresses = tokio::spawn(follow_own_addresses(Arc::clone(&rules)));

        let mut transports = String::from("UDP");
        if cfg.tcp {
            transports.push_str(" and TCP");
        }
        if let Some(tls) = &cfg.tls {
            transports.push_str(&format!(", TLS on port {}", tls.port));
        }
        log::info!(
            "TURN server listening on {local_addr} ({transports}), relay address {}{}",
            cfg.relay_ip,
            if cfg.relay_ip_auto {
                " (auto-detected)"
            } else {
                ""
            }
        );
        if !cfg.extra_ips.is_empty() {
            log::info!(
                "Also serving this device's other networks: {}",
                join_ips(&cfg.extra_ips)
            );
        }
        if !cfg.users.is_empty() {
            log::info!("{} users can sign in", cfg.users.len() + 1);
        }
        log::info!(
            "Up to {} relay sessions at a time{}",
            quotas.total,
            match quotas.per_address {
                0 => String::new(),
                n => format!(", {n} from one address"),
            }
        );
        if !cfg.allowed_peers.is_empty() || !cfg.denied_peers.is_empty() {
            log::info!(
                "Peer lists: {} allowed, {} denied",
                cfg.allowed_peers.len(),
                cfg.denied_peers.len()
            );
        }
        for warning in &cfg.warnings {
            log::warn!("{warning}");
        }

        Ok(Self {
            server,
            socket: socket_ref,
            streams,
            info,
            addresses,
            sessions,
            started,
            own_addresses,
            api,
        })
    }

    /// Connection details for clients.
    pub fn info(&self) -> Arc<ServerInfo> {
        Arc::clone(&self.info.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// A handle that keeps reporting fresh statistics while the server runs.
    pub fn stats_handle(&self) -> StatsHandle {
        StatsHandle {
            sessions: Arc::clone(&self.sessions),
            streams: Arc::clone(&self.streams),
        }
    }

    pub fn stats(&self) -> Stats {
        self.sessions.stats()
    }

    /// The open relay sessions, oldest first.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.sessions.list()
    }

    /// Ends a session by its number. Its device can connect again.
    pub fn disconnect(&self, id: u64) -> bool {
        self.sessions.disconnect(id)
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// The address the server is actually bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.info().listen_addr
    }

    /// Where the control API listens, if it is on.
    pub fn api_addr(&self) -> Option<SocketAddr> {
        self.api.as_ref().map(ApiServer::local_addr)
    }

    /// Announces other addresses from now on, without a restart: this
    /// device moved to another network, or joined a second one. Open
    /// sessions keep the address they got. Returns whether the announced
    /// addresses changed.
    pub fn set_addresses(&self, book: AddressBook) -> bool {
        let mut current = self.addresses.write().unwrap_or_else(|p| p.into_inner());
        if *current == book {
            return false;
        }
        let changed = current.announced() != book.announced();
        *current = book.clone();
        drop(current);
        if changed {
            let mut info = self.info.write().unwrap_or_else(|p| p.into_inner());
            *info = Arc::new(info.with_addresses(&book));
            log::info!(
                "The network changed: the relay address is now {}",
                join_ips(&book.announced())
            );
        }
        changed
    }

    /// Closes every allocation and the listening socket, and waits until the
    /// port is free again so the server can be restarted immediately.
    pub async fn stop(self) -> anyhow::Result<()> {
        let Self {
            server,
            socket,
            streams,
            sessions,
            started,
            own_addresses,
            api,
            ..
        } = self;

        own_addresses.abort();
        if let Some(api) = api {
            api.stop().await;
        }

        server
            .close()
            .await
            .context("error while closing the TURN server")?;
        drop(server);
        // Closes the TCP/TLS listeners and waits until their ports are free.
        for conn in streams.iter() {
            conn.shutdown().await;
        }

        let deadline = Instant::now() + RELEASE_TIMEOUT;
        while socket.strong_count() > 0 {
            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "the listening socket was not released within {} seconds",
                    RELEASE_TIMEOUT.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let s = sessions.stats();
        log::info!(
            "TURN server stopped after {} ({} session{}, {} relayed)",
            format_duration(started.elapsed()),
            s.total_allocations,
            if s.total_allocations == 1 { "" } else { "s" },
            format_bytes(s.relayed_bytes)
        );
        Ok(())
    }
}

fn join_ips(ips: &[std::net::IpAddr]) -> String {
    ips.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every connection and every session is an open file to the system, and
/// many systems allow a process only 1024 of them. Raises that limit as far
/// as the system permits; returns the limit now in force, if it has one.
fn raise_open_file_limit() -> Option<u64> {
    static LIMIT: OnceLock<Option<u64>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if cfg!(unix) {
            rlimit::increase_nofile_limit(u64::MAX).ok()
        } else {
            None
        }
    })
}

/// Cheap, cloneable access to the live state of a running server.
#[derive(Clone)]
pub struct StatsHandle {
    sessions: Arc<Sessions>,
    streams: Arc<[Arc<StreamConn>]>,
}

impl StatsHandle {
    pub fn get(&self) -> Stats {
        self.sessions.stats()
    }

    /// The open relay sessions, oldest first.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.sessions.list()
    }

    /// Ends a session by its number. Its device can connect again.
    pub fn disconnect(&self, id: u64) -> bool {
        self.sessions.disconnect(id)
    }

    /// Open TCP and TLS connections.
    pub fn connections(&self) -> usize {
        self.streams.iter().map(|s| s.connections()).sum()
    }

    /// TCP and TLS connections turned away since start, because too many
    /// were open at once.
    pub fn refused_connections(&self) -> u64 {
        self.streams.iter().map(|s| s.refused()).sum()
    }
}

/// How many sessions a server with these settings takes at a time: what
/// the settings ask for, but never more than there are open files for.
/// `connections` is the share of open files set aside for TCP and TLS
/// connections.
fn session_quotas(cfg: &RuntimeConfig, open_files: Option<u64>, connections: usize) -> Quotas {
    let room = open_files.map(|limit| {
        usize::try_from(
            limit
                .saturating_sub(connections as u64)
                .saturating_sub(SPARE_FILES),
        )
        .unwrap_or(usize::MAX)
        .max(16)
    });
    let total = match (cfg.max_sessions, room) {
        (Some(wanted), Some(room)) if wanted > room => {
            log::warn!(
                "max_sessions = {wanted}, but this system lets the server keep only {} files \
                 open: at most {room} sessions are served. Raise the open-file limit (ulimit \
                 -n, or LimitNOFILE in a systemd unit) to serve more.",
                open_files.unwrap_or_default()
            );
            room
        }
        (Some(wanted), _) => wanted,
        (None, Some(room)) => room.min(DEFAULT_MAX_SESSIONS),
        (None, None) => DEFAULT_MAX_SESSIONS,
    };
    Quotas {
        total,
        per_address: cfg.max_sessions_per_ip,
        per_user: cfg.max_sessions_per_user,
    }
}

/// What this computer's addresses are changes: networks come and go.
async fn follow_own_addresses(rules: Arc<PeerRules>) {
    let mut interval = tokio::time::interval(OWN_ADDRESS_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if let Ok(addresses) = tokio::task::spawn_blocking(net::own_addresses).await {
            rules.set_own_addresses(addresses);
        }
    }
}

/// The UDP socket clients talk to.
struct UdpListener {
    socket: Arc<UdpSocket>,
}

#[async_trait]
impl Conn for UdpListener {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.recv_from(buf).await?.0)
    }

    /// Never fails: an error would stop the engine from serving UDP
    /// altogether, and what a UDP socket reports here are passing things
    /// (on Windows, that an earlier reply could not be delivered).
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let mut errors = 0u32;
        loop {
            match self.socket.recv_from(buf).await {
                Ok(received) => return Ok(received),
                Err(e) => {
                    errors += 1;
                    log::debug!("UDP receive error: {e}");
                    if errors > 8 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            }
        }
    }

    async fn send(&self, _buf: &[u8]) -> webrtc_util::Result<usize> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }

    /// A reply that can't be delivered is lost, as UDP packets are.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let _ = self.socket.send_to(buf, target).await;
        Ok(buf.len())
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// Does nothing: the socket closes when the server is dropped.
    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

fn bind_error(e: std::io::Error, addr: SocketAddr, protocol: &str) -> anyhow::Error {
    use std::io::ErrorKind;
    let message = match e.kind() {
        ErrorKind::AddrInUse => format!(
            "{protocol} port {} is already in use by another program (maybe another TURN server?). Choose a different port.",
            addr.port()
        ),
        ErrorKind::AddrNotAvailable => format!(
            "The address {} does not belong to this computer. Choose another listen address.",
            addr.ip()
        ),
        ErrorKind::PermissionDenied => format!(
            "Permission denied while opening {addr}. Ports below 1024 need administrator/root rights."
        ),
        _ => format!("Could not open {protocol} {addr}: {e}"),
    };
    anyhow!(message)
}

/// `1h 02m 03s` style durations.
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Human-readable byte counts (`1.5 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_duration(Duration::from_secs(5)), "5s");
        assert_eq!(format_duration(Duration::from_secs(65)), "1m 05s");
        assert_eq!(format_duration(Duration::from_secs(3723)), "1h 02m 03s");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }
}
