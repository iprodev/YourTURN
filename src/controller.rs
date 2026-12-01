//! Runs the TURN server in the background on behalf of a UI.
//!
//! Commands are processed one at a time by a single task, so rapid ON/OFF
//! clicks can never overlap: a stop always finishes (and frees the port)
//! before the next start begins. The UI thread never blocks.
//!
//! The same task follows the network: when the server announces an
//! auto-detected address and that address changes (another Wi-Fi, a new
//! DHCP lease, the hotspot turned on), it restarts the server with the new
//! one. Doing that here, in order with the user's own commands, means a
//! restart can never be cut short half-way.

use std::net::IpAddr;
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::config::RuntimeConfig;
use crate::info::ServerInfo;
use crate::server::{Stats, StatsHandle, TurnServer};

/// What the server is doing right now.
#[derive(Clone)]
pub enum Status {
    Stopped,
    Starting,
    Running {
        info: Arc<ServerInfo>,
        since: Instant,
        stats: StatsHandle,
    },
    Stopping,
    Failed(String),
}

impl Status {
    pub fn is_running(&self) -> bool {
        matches!(self, Status::Running { .. })
    }

    /// Starting or stopping.
    pub fn is_busy(&self) -> bool {
        matches!(self, Status::Starting | Status::Stopping)
    }

    pub fn stats(&self) -> Option<Stats> {
        match self {
            Status::Running { stats, .. } => Some(stats.get()),
            _ => None,
        }
    }
}

enum Command {
    Start(Box<RuntimeConfig>),
    Stop,
}

type Notify = Arc<dyn Fn() + Send + Sync>;

/// Finds the address to announce (`ipv6 -> address`), normally
/// [`crate::net::detect_local_ip`].
pub type Detector = fn(bool) -> Option<IpAddr>;

/// How often a running server checks whether its address changed.
pub const NETWORK_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// Decides when an auto-detected relay address should follow the network.
///
/// A new address has to be seen on two checks in a row, so a network that is
/// still settling (Wi-Fi switching, DHCP renewing) causes one restart, not
/// several.
#[derive(Debug, Default)]
pub struct NetworkFollower {
    pending: Option<IpAddr>,
}

impl NetworkFollower {
    /// `current` is the address in use, `detected` the one detection finds
    /// now. Returns the address to switch to, once it is confirmed.
    pub fn observe(&mut self, current: IpAddr, detected: Option<IpAddr>) -> Option<IpAddr> {
        match detected {
            Some(ip) if ip != current => {
                if self.pending == Some(ip) {
                    self.pending = None;
                    Some(ip)
                } else {
                    self.pending = Some(ip);
                    None
                }
            }
            // Same address, or none at all (offline for a moment): keep it.
            _ => {
                self.pending = None;
                None
            }
        }
    }
}

struct Shared {
    status: Mutex<Status>,
    notify: Notify,
}

impl Shared {
    fn set(&self, status: Status) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status;
        (self.notify)();
    }
}

/// Owns the async runtime and the server task.
pub struct Controller {
    runtime: Option<Runtime>,
    shared: Arc<Shared>,
    tx: Option<mpsc::UnboundedSender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl Controller {
    /// `notify` is called (from a background thread) whenever the status
    /// changes; a GUI uses it to request a repaint.
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        Self::with_detector(notify, crate::net::detect_local_ip, NETWORK_CHECK_INTERVAL)
    }

    /// Like [`Controller::new`], with a custom address detector and check
    /// interval (for tests).
    pub fn with_detector(
        notify: impl Fn() + Send + Sync + 'static,
        detect: Detector,
        interval: Duration,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("yourturn-worker")
            .enable_all()
            .build()?;
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::Stopped),
            notify: Arc::new(notify),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = runtime.spawn(worker(rx, Arc::clone(&shared), detect, interval));
        Ok(Self {
            runtime: Some(runtime),
            shared,
            tx: Some(tx),
            worker: Some(worker),
        })
    }

    pub fn status(&self) -> Status {
        self.shared
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Starts the server with `cfg`. Ignored if it is already running.
    pub fn start(&self, cfg: RuntimeConfig) {
        self.send(Command::Start(Box::new(cfg)));
    }

    /// Stops the server. Ignored if it is not running.
    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(command);
        }
    }

    /// Detects the public IP in the background. Poll the returned receiver.
    pub fn detect_public_ip(&self) -> std_mpsc::Receiver<Result<IpAddr, String>> {
        let (tx, rx) = std_mpsc::channel();
        let notify = Arc::clone(&self.shared.notify);
        if let Some(runtime) = &self.runtime {
            runtime.spawn(async move {
                let result = crate::net::detect_public_ip(Duration::from_secs(3))
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(result);
                notify();
            });
        }
        rx
    }

    /// Stops the server (if running) and shuts the runtime down, waiting at
    /// most a few seconds. Called automatically on drop.
    pub fn shutdown(&mut self) {
        // Closing the channel makes the worker stop the server and exit.
        self.tx.take();
        if let (Some(runtime), Some(worker)) = (self.runtime.as_ref(), self.worker.take()) {
            let _ = runtime
                .block_on(async { tokio::time::timeout(Duration::from_secs(6), worker).await });
        }
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A running server and the settings it was started with.
struct Running {
    server: TurnServer,
    cfg: RuntimeConfig,
}

/// Starts a server and publishes the outcome.
async fn start(cfg: RuntimeConfig, shared: &Shared) -> Option<Running> {
    match TurnServer::start(&cfg).await {
        Ok(server) => {
            shared.set(Status::Running {
                info: server.info(),
                since: Instant::now(),
                stats: server.stats_handle(),
            });
            Some(Running { server, cfg })
        }
        Err(e) => {
            let message = format!("{e:#}");
            log::error!("{message}");
            shared.set(Status::Failed(message));
            None
        }
    }
}

async fn worker(
    mut rx: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
    detect: Detector,
    interval: Duration,
) {
    let mut running: Option<Running> = None;
    let mut follower = NetworkFollower::default();
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        let following = running.as_ref().is_some_and(|r| r.cfg.relay_ip_auto);
        tokio::select! {
            command = rx.recv() => match command {
                None => break,
                Some(Command::Start(cfg)) => {
                    if running.is_some() {
                        continue;
                    }
                    shared.set(Status::Starting);
                    follower = NetworkFollower::default();
                    ticker.reset();
                    running = start(*cfg, &shared).await;
                }
                Some(Command::Stop) => {
                    if let Some(r) = running.take() {
                        shared.set(Status::Stopping);
                        log::info!("Stopping TURN server…");
                        if let Err(e) = r.server.stop().await {
                            log::error!("{e:#}");
                        }
                    }
                    shared.set(Status::Stopped);
                }
            },
            // Only ticks while a server with an auto-detected address runs.
            _ = ticker.tick(), if following => {
                let Some(r) = running.as_ref() else { continue };
                let ipv6 = r.cfg.listen_ip.is_ipv6();
                let detected = tokio::task::spawn_blocking(move || detect(ipv6))
                    .await
                    .ok()
                    .flatten();
                let Some(new_ip) = follower.observe(r.cfg.relay_ip, detected) else {
                    continue;
                };
                let Some(Running { server, mut cfg }) = running.take() else { continue };
                log::info!(
                    "The network address changed from {} to {new_ip}; restarting the server",
                    cfg.relay_ip
                );
                // Straight from running to starting: a UI never sees "stopped"
                // in between, so it does not think the user turned it off.
                shared.set(Status::Starting);
                if let Err(e) = server.stop().await {
                    log::error!("{e:#}");
                }
                cfg.relay_ip = new_ip;
                running = start(cfg, &shared).await;
            }
        }
    }

    // The UI went away: shut down cleanly.
    if let Some(r) = running.take() {
        let _ = r.server.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follower_waits_for_a_stable_new_address() {
        let a: IpAddr = "192.168.1.5".parse().unwrap();
        let b: IpAddr = "10.0.0.9".parse().unwrap();
        let c: IpAddr = "172.16.0.3".parse().unwrap();
        let mut f = NetworkFollower::default();
        assert_eq!(f.observe(a, Some(a)), None);
        // Seen once: wait.
        assert_eq!(f.observe(a, Some(b)), None);
        // Seen again: switch.
        assert_eq!(f.observe(a, Some(b)), Some(b));
        // A flapping network never switches.
        assert_eq!(f.observe(b, Some(c)), None);
        assert_eq!(f.observe(b, Some(a)), None);
        assert_eq!(f.observe(b, Some(c)), None);
        // Offline for a moment: keep the address.
        assert_eq!(f.observe(b, None), None);
        assert_eq!(f.observe(b, Some(c)), None);
        assert_eq!(f.observe(b, None), None);
        assert_eq!(f.observe(b, Some(c)), None);
    }
}
