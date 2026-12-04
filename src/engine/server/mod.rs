pub mod config;
pub mod guard;
mod integrity;
pub mod request;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use config::*;
use guard::Guard;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Duration;
use webrtc_util::Conn;

use crate::engine::allocation::manager::Manager;
use crate::engine::allocation::reservation::Reservations;
use crate::engine::auth::AuthHandler;
use crate::engine::error::*;
use crate::engine::proto::lifetime::DEFAULT_LIFETIME;

const INBOUND_MTU: usize = crate::engine::proto::UDP_RECEIVE_BUFFER_SIZE;

/// What handling a request of one listener needs.
pub(crate) struct Context {
    pub conn: Arc<dyn Conn + Send + Sync>,
    pub connection_oriented: bool,
    pub manager: Arc<Manager>,
    pub auth_handler: Arc<dyn AuthHandler>,
    pub guard: Arc<Guard>,
    pub realm: String,
    pub channel_bind_timeout: Duration,
}

/// A running TURN server: one task per listener, each handling the requests
/// of its clients one after the other.
pub struct Server {
    stop: watch::Sender<bool>,
    listeners: tokio::sync::Mutex<Vec<JoinHandle<()>>>,
    managers: Vec<Arc<Manager>>,
    reservations: Arc<Reservations>,
}

impl Server {
    /// Starts serving on every listener of `config`.
    pub async fn new(config: ServerConfig) -> Result<Self> {
        config.validate()?;
        let realm = if config.realm.is_empty() {
            config.realm
        } else {
            crate::engine::auth::prepare_realm(&config.realm)?
        };
        let channel_bind_timeout = if config.channel_bind_timeout.is_zero() {
            DEFAULT_LIFETIME
        } else {
            config.channel_bind_timeout
        };
        let guard = Arc::new(Guard::new(&config.limits));
        let reservations = Arc::new(Reservations::default());
        let ids = Arc::new(AtomicU64::new(0));
        let (stop, _) = watch::channel(false);

        let mut listeners = Vec::new();
        let mut managers = Vec::new();
        for listener in config.listeners {
            let local_addr = listener.conn.local_addr()?;
            let manager = Arc::new(Manager::new(
                local_addr,
                listener.relays,
                listener.observer,
                Arc::clone(&reservations),
                Arc::clone(&ids),
                config.limits,
            ));
            managers.push(Arc::clone(&manager));
            let context = Context {
                conn: listener.conn,
                connection_oriented: listener.connection_oriented,
                manager,
                auth_handler: Arc::clone(&config.auth_handler),
                guard: Arc::clone(&guard),
                realm: realm.clone(),
                channel_bind_timeout,
            };
            listeners.push(tokio::spawn(read_loop(context, stop.subscribe())));
        }

        Ok(Server {
            stop,
            listeners: tokio::sync::Mutex::new(listeners),
            managers,
            reservations,
        })
    }

    /// How many allocations there are right now.
    pub fn allocations(&self) -> usize {
        self.managers.iter().map(|m| m.len()).sum()
    }

    /// Stops the server: ends every allocation and lets go of the
    /// listeners. When this returns, no task of the server is left.
    pub async fn close(&self) -> Result<()> {
        self.stop.send_replace(true);
        let listeners = std::mem::take(&mut *self.listeners.lock().await);
        for listener in listeners {
            let _ = listener.await;
        }
        self.reservations.clear().await;
        Ok(())
    }
}

async fn read_loop(context: Context, mut stop: watch::Receiver<bool>) {
    let mut buf = vec![0u8; INBOUND_MTU];
    loop {
        let (n, addr) = tokio::select! {
            received = context.conn.recv_from(&mut buf) => match received {
                Ok(received) => received,
                Err(err) => {
                    log::debug!("a listener stopped: {err}");
                    break;
                }
            },
            // Also when the server was dropped without being closed.
            _ = stop.wait_for(|stop| *stop) => break,
        };
        if let Err(err) = request::handle(&context, addr, &buf[..n]).await {
            log::debug!("could not handle a message from {addr}: {err}");
        }
    }
    context.manager.close().await;
    let _ = context.conn.close().await;
}
