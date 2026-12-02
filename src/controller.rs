//! Runs the TURN server in the background on behalf of a UI.
//!
//! Commands are processed one at a time by a single task, so rapid ON/OFF
//! clicks can never overlap: a stop always finishes (and frees the port)
//! before the next start begins. The UI thread never blocks.
//!
//! The same task follows the network: when the server announces
//! auto-detected addresses and they change (another Wi-Fi, a new DHCP
//! lease, the hotspot turned on), the running server is told, and announces
//! the new ones from then on. Nothing restarts, so sessions on a network
//! that is still there go on.

use std::net::IpAddr;
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::config::RuntimeConfig;
use crate::info::ServerInfo;
use crate::net::AddressBook;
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

/// Finds the addresses to announce (`ipv6 -> addresses`), normally
/// [`crate::net::address_book`].
pub type Detector = fn(bool) -> Option<AddressBook>;

/// How often a running server checks whether its addresses changed.
pub const NETWORK_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// Decides when auto-detected addresses should follow the network.
///
/// A change has to be seen on two checks in a row, so a network that is
/// still settling (Wi-Fi switching, DHCP renewing) is followed once, not
/// several times.
#[derive(Debug, Default)]
pub struct NetworkFollower {
    pending: Option<AddressBook>,
}

impl NetworkFollower {
    /// `current` are the addresses in use, `detected` the ones detection
    /// finds now. Returns the addresses to switch to, once confirmed.
    pub fn observe(
        &mut self,
        current: &AddressBook,
        detected: Option<AddressBook>,
    ) -> Option<AddressBook> {
        match detected {
            Some(book) if book != *current => {
                if self.pending.as_ref() == Some(&book) {
                    self.pending = None;
                    Some(book)
                } else {
                    self.pending = Some(book);
                    None
                }
            }
            // The same addresses, or none at all (offline for a moment):
            // keep them.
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
        Self::with_detector(notify, crate::net::address_book, NETWORK_CHECK_INTERVAL)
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
    since: Instant,
}

impl Running {
    fn status(&self) -> Status {
        Status::Running {
            info: self.server.info(),
            since: self.since,
            stats: self.server.stats_handle(),
        }
    }
}

/// Starts a server and publishes the outcome.
async fn start(cfg: RuntimeConfig, shared: &Shared) -> Option<Running> {
    match TurnServer::start(&cfg).await {
        Ok(server) => {
            let running = Running {
                server,
                cfg,
                since: Instant::now(),
            };
            shared.set(running.status());
            Some(running)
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
            // Only ticks while a server with auto-detected addresses runs.
            _ = ticker.tick(), if following => {
                let Some(r) = running.as_mut() else { continue };
                let ipv6 = r.cfg.listen_ip.is_ipv6();
                let detected = tokio::task::spawn_blocking(move || detect(ipv6))
                    .await
                    .ok()
                    .flatten();
                let Some(book) = follower.observe(&r.cfg.address_book(), detected) else {
                    continue;
                };
                r.cfg.relay_ip = book.primary;
                r.cfg.extra_ips.clone_from(&book.extras);
                r.cfg.local_nets.clone_from(&book.locals);
                // The server keeps running; a UI shows the new addresses.
                if r.server.set_addresses(book) {
                    shared.set(r.status());
                }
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
    fn follower_waits_for_a_stable_change() {
        let book = |ip: &str| AddressBook::fixed(ip.parse().unwrap());
        let (a, b, c) = (book("192.168.1.5"), book("10.0.0.9"), book("172.16.0.3"));
        let mut f = NetworkFollower::default();
        assert_eq!(f.observe(&a, Some(a.clone())), None);
        // Seen once: wait.
        assert_eq!(f.observe(&a, Some(b.clone())), None);
        // Seen again: switch.
        assert_eq!(f.observe(&a, Some(b.clone())), Some(b.clone()));
        // A flapping network never switches.
        assert_eq!(f.observe(&b, Some(c.clone())), None);
        assert_eq!(f.observe(&b, Some(a.clone())), None);
        assert_eq!(f.observe(&b, Some(c.clone())), None);
        // Offline for a moment: keep the address.
        assert_eq!(f.observe(&b, None), None);
        assert_eq!(f.observe(&b, Some(c.clone())), None);
        assert_eq!(f.observe(&b, None), None);
        assert_eq!(f.observe(&b, Some(c.clone())), None);
        // A second network joining is a change like any other.
        let mut both = b.clone();
        both.extras.push("192.168.43.1".parse().unwrap());
        assert_eq!(f.observe(&b, Some(both.clone())), None);
        assert_eq!(f.observe(&b, Some(both.clone())), Some(both));
    }
}
