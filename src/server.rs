//! TURN server lifecycle: start, live statistics and a clean stop that
//! releases the listening port before returning.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context as _};
use async_trait::async_trait;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use turn::allocation::five_tuple::FiveTuple;
use turn::allocation::AllocationInfo;
use turn::relay::relay_range::RelayAddressGeneratorRanges;
use turn::relay::relay_static::RelayAddressGeneratorStatic;
use turn::relay::RelayAddressGenerator;
use turn::server::config::{ConnConfig, ServerConfig};
use turn::server::Server;
use webrtc_util::vnet::net::Net;
use webrtc_util::Conn;

use crate::auth::Authenticator;
use crate::config::RuntimeConfig;
use crate::info::ServerInfo;

/// How often allocation statistics are refreshed.
const STATS_INTERVAL: Duration = Duration::from_secs(1);
/// Upper bound for waiting until the OS has released the listening socket.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// Live counters, updated about once per second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Allocations (relay sessions) currently open.
    pub active_allocations: usize,
    /// Allocations created since start.
    pub total_allocations: u64,
    /// Bytes relayed since start, in both directions (closed + currently
    /// open allocations).
    pub relayed_bytes: u64,
}

#[derive(Default)]
struct StatsState {
    stats: Stats,
    closed_bytes: u64,
    /// Open allocations already counted in `total_allocations`.
    counted: HashSet<FiveTuple>,
    /// Allocations closed since the monitor's last tick. A snapshot taken
    /// just before they closed must not count them again.
    recently_closed: HashSet<FiveTuple>,
    /// Traffic of the open relay sockets, by relay address.
    open_relays: HashMap<SocketAddr, Arc<RelayTraffic>>,
    /// Relay sockets of allocations that are closing, oldest first. Their
    /// close notification takes them out.
    closing_relays: VecDeque<(SocketAddr, Arc<RelayTraffic>)>,
}

type SharedStats = Arc<Mutex<StatsState>>;

/// Payload bytes one allocation's relay socket exchanged with its peers.
///
/// The TURN library only counts what clients send, so a session that mostly
/// receives (the downloading side of a transfer) would look idle. Counting at
/// the relay socket covers both directions without touching the engine.
#[derive(Debug, Default)]
struct RelayTraffic {
    /// From the client device out to its peers.
    sent: AtomicU64,
    /// From peers in to the client device.
    received: AtomicU64,
}

impl RelayTraffic {
    fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    fn total(&self) -> u64 {
        self.sent() + self.received()
    }
}

/// A running TURN server.
pub struct TurnServer {
    server: Arc<Server>,
    socket: Weak<UdpSocket>,
    info: Arc<ServerInfo>,
    stats: SharedStats,
    started: Instant,
    monitor: JoinHandle<()>,
    close_listener: JoinHandle<()>,
}

impl TurnServer {
    /// Binds the UDP port and starts serving STUN and TURN requests.
    pub async fn start(cfg: &RuntimeConfig) -> anyhow::Result<Self> {
        let bind_addr = SocketAddr::new(cfg.listen_ip, cfg.port);
        let socket = UdpSocket::bind(bind_addr)
            .await
            .map_err(|e| bind_error(e, bind_addr))?;
        let local_addr = socket.local_addr()?;
        let socket = Arc::new(socket);
        let socket_ref = Arc::downgrade(&socket);

        // Relay sockets bind to the same address the server listens on; the
        // address clients see is `relay_ip`.
        let relay_bind = match cfg.listen_ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        let net = Arc::new(Net::new(None));
        let relay_addr_generator: Box<dyn RelayAddressGenerator + Send + Sync> =
            match cfg.relay_ports {
                Some((min_port, max_port)) => Box::new(RelayAddressGeneratorRanges {
                    relay_address: cfg.relay_ip,
                    min_port,
                    max_port,
                    max_retries: (max_port - min_port).saturating_add(1).min(100),
                    address: relay_bind,
                    net,
                }),
                None => Box::new(RelayAddressGeneratorStatic {
                    relay_address: cfg.relay_ip,
                    address: relay_bind,
                    net,
                }),
            };

        let stats: SharedStats = Arc::default();
        let relay_addr_generator = Box::new(CountingRelays {
            inner: relay_addr_generator,
            stats: Arc::clone(&stats),
        });

        let auth = Authenticator::new(
            [(cfg.username.clone(), cfg.password.clone())],
            cfg.shared_secret.clone(),
        )?;

        let (close_tx, close_rx) = mpsc::channel(64);
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn: socket,
                relay_addr_generator,
            }],
            realm: cfg.realm.clone(),
            auth_handler: Arc::new(auth),
            channel_bind_timeout: Duration::ZERO,
            alloc_close_notify: Some(close_tx),
        })
        .await
        .context("could not start the TURN server")?;
        let server = Arc::new(server);

        let monitor = tokio::spawn(monitor_allocations(Arc::clone(&server), Arc::clone(&stats)));
        let close_listener = tokio::spawn(listen_for_closed(close_rx, Arc::clone(&stats)));

        let info = Arc::new(ServerInfo::new(cfg, local_addr));
        log::info!(
            "TURN server listening on {local_addr} (UDP), relay address {}{}",
            cfg.relay_ip,
            if cfg.relay_ip_auto {
                " (auto-detected)"
            } else {
                ""
            }
        );

        Ok(Self {
            server,
            socket: socket_ref,
            info,
            stats,
            started: Instant::now(),
            monitor,
            close_listener,
        })
    }

    /// Connection details for clients.
    pub fn info(&self) -> Arc<ServerInfo> {
        Arc::clone(&self.info)
    }

    /// A handle that keeps reporting fresh statistics while the server runs.
    pub fn stats_handle(&self) -> StatsHandle {
        StatsHandle(Arc::clone(&self.stats))
    }

    pub fn stats(&self) -> Stats {
        self.stats_handle().get()
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// The address the server is actually bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.info.listen_addr
    }

    /// Closes every allocation and the listening socket, and waits until the
    /// port is free again so the server can be restarted immediately.
    pub async fn stop(self) -> anyhow::Result<()> {
        let Self {
            server,
            socket,
            stats,
            started,
            monitor,
            close_listener,
            ..
        } = self;

        // The monitor holds a reference to the server; stop it first.
        monitor.abort();
        let _ = monitor.await;

        server
            .close()
            .await
            .context("error while closing the TURN server")?;
        drop(server);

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

        // Every allocation is closed now, so all traffic is in `closed_bytes`.
        let s = match stats.lock() {
            Ok(mut state) => {
                state.stats.active_allocations = 0;
                state.stats.relayed_bytes = state.closed_bytes;
                state.stats
            }
            Err(_) => Stats::default(),
        };
        log::info!(
            "TURN server stopped after {} ({} allocation{}, {} relayed)",
            format_duration(started.elapsed()),
            s.total_allocations,
            if s.total_allocations == 1 { "" } else { "s" },
            format_bytes(s.relayed_bytes)
        );
        Ok(())
    }
}

/// Cheap, cloneable access to live statistics.
#[derive(Clone)]
pub struct StatsHandle(SharedStats);

impl StatsHandle {
    pub fn get(&self) -> Stats {
        self.0.lock().map(|s| s.stats).unwrap_or_default()
    }
}

/// Polls the server for its allocations, logs new ones and updates counters.
async fn monitor_allocations(server: Arc<Server>, stats: SharedStats) {
    let mut interval = tokio::time::interval(STATS_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let Ok(allocations) = server.get_allocations_info(None).await else {
            return; // server closed
        };

        let Ok(mut state) = stats.lock() else {
            return;
        };
        // A relay socket dropped without being closed belonged to an
        // allocation that failed to start.
        state.open_relays.retain(|_, t| Arc::strong_count(t) > 1);
        let active_bytes: u64 = state
            .open_relays
            .values()
            .chain(state.closing_relays.iter().map(|(_, t)| t))
            .map(|t| t.total())
            .sum();
        for (tuple, info) in &allocations {
            if state.recently_closed.contains(tuple) || !state.counted.insert(*tuple) {
                continue;
            }
            state.stats.total_allocations += 1;
            log::info!(
                "New relay session: user \"{}\" from {} -> relay {}",
                info.username,
                tuple.src_addr,
                info.relay_addr
            );
        }
        state.recently_closed.clear();
        state.stats.active_allocations = allocations.len();
        state.stats.relayed_bytes = state.closed_bytes + active_bytes;
    }
}

/// Logs closed allocations and adds their traffic to the totals.
async fn listen_for_closed(mut rx: mpsc::Receiver<AllocationInfo>, stats: SharedStats) {
    while let Some(info) = rx.recv().await {
        let Ok(mut state) = stats.lock() else {
            return;
        };
        // An allocation closes its relay socket right before notifying, and
        // notifications arrive in order, so the oldest entry for this address
        // is this allocation's even if a new one already reuses the port.
        let traffic = state
            .closing_relays
            .iter()
            .position(|(addr, _)| *addr == info.relay_addr)
            .and_then(|i| state.closing_relays.remove(i))
            .map(|(_, t)| t);
        let (sent, received) = traffic.map_or((0, 0), |t| (t.sent(), t.received()));
        log::info!(
            "Relay session closed: user \"{}\" from {} (sent {}, received {})",
            info.username,
            info.five_tuple.src_addr,
            format_bytes(sent),
            format_bytes(received)
        );
        // Sessions shorter than one monitor tick were never seen open.
        if !state.counted.remove(&info.five_tuple) {
            state.stats.total_allocations += 1;
        }
        state.recently_closed.insert(info.five_tuple);
        // The monitor folds this into `relayed_bytes` on its next tick.
        state.closed_bytes += sent + received;
    }
}

/// Wraps the relay address generator so every relay socket counts its traffic.
struct CountingRelays {
    inner: Box<dyn RelayAddressGenerator + Send + Sync>,
    stats: SharedStats,
}

#[async_trait]
impl RelayAddressGenerator for CountingRelays {
    fn validate(&self) -> Result<(), turn::Error> {
        self.inner.validate()
    }

    fn supports_family(&self, use_ipv4: bool) -> bool {
        self.inner.supports_family(use_ipv4)
    }

    async fn allocate_conn(
        &self,
        use_ipv4: bool,
        requested_port: u16,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr), turn::Error> {
        let (inner, relay_addr) = self.inner.allocate_conn(use_ipv4, requested_port).await?;
        let traffic = Arc::new(RelayTraffic::default());
        if let Ok(mut state) = self.stats.lock() {
            state.open_relays.insert(relay_addr, Arc::clone(&traffic));
        }
        let conn = CountingConn {
            inner,
            relay_addr,
            traffic,
            stats: Arc::clone(&self.stats),
        };
        Ok((Arc::new(conn), relay_addr))
    }
}

/// A relay socket that counts the payload bytes it sends and receives.
struct CountingConn {
    inner: Arc<dyn Conn + Send + Sync>,
    relay_addr: SocketAddr,
    traffic: Arc<RelayTraffic>,
    stats: SharedStats,
}

impl CountingConn {
    fn sent(&self, n: usize) -> usize {
        self.traffic.sent.fetch_add(n as u64, Ordering::Relaxed);
        n
    }

    fn received(&self, n: usize) -> usize {
        self.traffic.received.fetch_add(n as u64, Ordering::Relaxed);
        n
    }
}

#[async_trait]
impl Conn for CountingConn {
    async fn connect(&self, addr: SocketAddr) -> webrtc_util::Result<()> {
        self.inner.connect(addr).await
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.received(self.inner.recv(buf).await?))
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let (n, from) = self.inner.recv_from(buf).await?;
        Ok((self.received(n), from))
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        Ok(self.sent(self.inner.send(buf).await?))
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        Ok(self.sent(self.inner.send_to(buf, target).await?))
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.inner.remote_addr()
    }

    /// Called by the allocation right before its close notification.
    async fn close(&self) -> webrtc_util::Result<()> {
        if let Ok(mut state) = self.stats.lock() {
            let ours = state
                .open_relays
                .get(&self.relay_addr)
                .is_some_and(|t| Arc::ptr_eq(t, &self.traffic));
            if ours {
                state.open_relays.remove(&self.relay_addr);
                state
                    .closing_relays
                    .push_back((self.relay_addr, Arc::clone(&self.traffic)));
            }
        }
        self.inner.close().await
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

fn bind_error(e: std::io::Error, addr: SocketAddr) -> anyhow::Error {
    use std::io::ErrorKind;
    let message = match e.kind() {
        ErrorKind::AddrInUse => format!(
            "UDP port {} is already in use by another program (maybe another TURN server?). Choose a different port.",
            addr.port()
        ),
        ErrorKind::AddrNotAvailable => format!(
            "The address {} does not belong to this computer. Choose another listen address.",
            addr.ip()
        ),
        ErrorKind::PermissionDenied => format!(
            "Permission denied while opening {addr}. Ports below 1024 need administrator/root rights."
        ),
        _ => format!("Could not open UDP {addr}: {e}"),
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
