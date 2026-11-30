//! Runs the TURN server in the background on behalf of a UI.
//!
//! Commands are processed one at a time by a single task, so rapid ON/OFF
//! clicks can never overlap: a stop always finishes (and frees the port)
//! before the next start begins. The UI thread never blocks.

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
        let worker = runtime.spawn(worker(rx, Arc::clone(&shared)));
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

async fn worker(mut rx: mpsc::UnboundedReceiver<Command>, shared: Arc<Shared>) {
    let mut server: Option<TurnServer> = None;

    while let Some(command) = rx.recv().await {
        match command {
            Command::Start(cfg) => {
                if server.is_some() {
                    continue;
                }
                shared.set(Status::Starting);
                match TurnServer::start(&cfg).await {
                    Ok(s) => {
                        shared.set(Status::Running {
                            info: s.info(),
                            since: Instant::now(),
                            stats: s.stats_handle(),
                        });
                        server = Some(s);
                    }
                    Err(e) => {
                        let message = format!("{e:#}");
                        log::error!("{message}");
                        shared.set(Status::Failed(message));
                    }
                }
            }
            Command::Stop => {
                if let Some(s) = server.take() {
                    shared.set(Status::Stopping);
                    log::info!("Stopping TURN server…");
                    if let Err(e) = s.stop().await {
                        log::error!("{e:#}");
                    }
                }
                shared.set(Status::Stopped);
            }
        }
    }

    // The UI went away: shut down cleanly.
    if let Some(s) = server.take() {
        let _ = s.stop().await;
    }
}
