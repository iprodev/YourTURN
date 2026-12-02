//! TURN server lifecycle: start, live statistics and a clean stop that
//! releases the listening port before returning.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context as _};
use async_trait::async_trait;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use turn::allocation::AllocationInfo;
use turn::relay::RelayAddressGenerator;
use turn::server::config::{ConnConfig, ServerConfig};
use turn::server::Server;
use webrtc_util::Conn;

use crate::api::ApiServer;
use crate::auth::Authenticator;
use crate::config::RuntimeConfig;
use crate::info::ServerInfo;
use crate::logging::printable;
use crate::net::AddressBook;
use crate::relay::{Listener, PeerRules, Relays, Sessions};
use crate::stream::{self, StreamConn};

pub use crate::relay::{SessionInfo, Stats, Transport};

/// How often sessions without a user name are looked up again.
const MONITOR_INTERVAL: Duration = Duration::from_secs(1);
/// How soon after a session opened the library is asked for its user: it
/// needs a moment to file the session, and many may open at once.
const NAMING_DELAY: Duration = Duration::from_millis(100);
/// Upper bound for waiting until the OS has released the listening socket.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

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
    monitor: JoinHandle<()>,
    close_listener: JoinHandle<()>,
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

        let sessions = Arc::new(Sessions::default());
        let addresses = Arc::new(RwLock::new(cfg.address_book()));
        let relays = |listener: &Arc<Listener>| -> Box<dyn RelayAddressGenerator + Send + Sync> {
            Box::new(Relays {
                listener: Arc::clone(listener),
                sessions: Arc::clone(&sessions),
                bind_ip: cfg.listen_ip,
                addresses: Arc::clone(&addresses),
                ports: cfg.relay_ports,
                rules: PeerRules {
                    lan_peers: cfg.lan_peers,
                },
            })
        };
        let udp = Listener::new(0, Transport::Udp);
        let mut conn_configs = vec![ConnConfig {
            relay_addr_generator: relays(&udp),
            conn: Arc::new(UdpListener {
                socket,
                listener: udp,
            }),
        }];

        // TURN over TCP on the same port, and over TLS on its own port.
        let mut streams = Vec::new();
        let mut listeners = Vec::new();
        if cfg.tcp {
            listeners.push((local_addr, None));
        }
        if let Some(tls) = &cfg.tls {
            let acceptor = stream::load_tls(&tls.cert, &tls.key)?;
            listeners.push((SocketAddr::new(cfg.listen_ip, tls.port), Some(acceptor)));
        }
        let limits = stream::Limits::for_open_files(open_files);
        for (addr, tls) in listeners {
            let transport = if tls.is_some() {
                Transport::Tls
            } else {
                Transport::Tcp
            };
            let tcp = TcpListener::bind(addr)
                .await
                .map_err(|e| bind_error(e, addr, transport.as_str()))?;
            let listener = Listener::new(conn_configs.len(), transport);
            let conn = Arc::new(StreamConn::new(
                tcp,
                tls,
                Arc::clone(&listener),
                Arc::clone(&sessions),
                limits,
            )?);
            conn_configs.push(ConnConfig {
                conn: Arc::clone(&conn) as Arc<dyn Conn + Send + Sync>,
                relay_addr_generator: relays(&listener),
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

        let (close_tx, close_rx) = mpsc::channel(64);
        let server = Server::new(ServerConfig {
            conn_configs,
            realm: cfg.realm.clone(),
            auth_handler: Arc::new(auth),
            channel_bind_timeout: Duration::ZERO,
            alloc_close_notify: Some(close_tx),
        })
        .await
        .context("could not start the TURN server")?;
        let server = Arc::new(server);

        let monitor = tokio::spawn(name_sessions(Arc::clone(&server), Arc::clone(&sessions)));
        let close_listener = tokio::spawn(listen_for_closed(close_rx, Arc::clone(&sessions)));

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

        Ok(Self {
            server,
            socket: socket_ref,
            streams,
            info,
            addresses,
            sessions,
            started,
            monitor,
            close_listener,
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
            monitor,
            close_listener,
            api,
            ..
        } = self;

        // The monitor holds a reference to the server; stop it first.
        monitor.abort();
        let _ = monitor.await;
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

        // All allocation managers are gone now, so the notification channel
        // closes and the listener finishes on its own.
        if tokio::time::timeout(Duration::from_secs(2), close_listener)
            .await
            .is_err()
        {
            log::debug!("allocation listener did not finish in time");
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

/// The UDP socket clients talk to.
struct UdpListener {
    socket: Arc<UdpSocket>,
    listener: Arc<Listener>,
}

#[async_trait]
impl Conn for UdpListener {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.recv_from(buf).await?.0)
    }

    /// Never fails: an error would stop the library from serving UDP
    /// altogether, and what a UDP socket reports here are passing things
    /// (on Windows, that an earlier reply could not be delivered).
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let mut errors = 0u32;
        loop {
            match self.socket.recv_from(buf).await {
                Ok((n, from)) => {
                    // The library handles this message before it asks for
                    // the next.
                    self.listener.handling(from, None);
                    return Ok((n, from));
                }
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

    /// Does nothing: the library calls this whenever one session ends. The
    /// socket closes when the server is dropped.
    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

/// The library knows the user of every session; ask it about new ones and
/// announce them in the log.
async fn name_sessions(server: Arc<Server>, sessions: Arc<Sessions>) {
    let mut interval = tokio::time::interval(MONITOR_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = sessions.opened() => tokio::time::sleep(NAMING_DELAY).await,
        }
        if !sessions.has_unnamed() {
            continue;
        }
        let Ok(allocations) = server.get_allocations_info(None).await else {
            return; // server closed
        };
        for info in allocations.values() {
            if let Some(session) = sessions.set_user(info.relay_addr, &info.username) {
                log::info!(
                    "New relay session #{}: user \"{}\" from {} ({}) -> relay {}",
                    session.id,
                    printable(&info.username),
                    session.client,
                    session.transport.as_str(),
                    session.relay_addr
                );
            }
        }
    }
}

/// Logs the sessions the library closed: released by their client, or
/// expired.
async fn listen_for_closed(mut rx: mpsc::Receiver<AllocationInfo>, sessions: Arc<Sessions>) {
    while let Some(info) = rx.recv().await {
        // Relay sockets that never carried a session are not in the books.
        if let Some(closed) = sessions.finish(info.relay_addr) {
            log::info!(
                "Relay session closed: user \"{}\" from {} ({}) (sent {}, received {})",
                printable(&info.username),
                closed.client,
                closed.transport.as_str(),
                format_bytes(closed.sent),
                format_bytes(closed.received)
            );
        }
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
