use std::sync::Arc;

use tokio::time::Duration;
use webrtc_util::Conn;

use super::guard::Limits;
use crate::engine::auth::*;
use crate::engine::error::*;
use crate::engine::observer::Observer;
use crate::engine::relay::*;

/// One socket clients talk to.
pub struct ListenerConfig {
    /// Where requests arrive and answers leave. Datagrams, or something
    /// that looks like them.
    pub conn: Arc<dyn Conn + Send + Sync>,
    /// Whether clients reach `conn` over connections (TCP, TLS), so that
    /// the address of a request is known to be real. Over UDP it is not,
    /// and answers to requests without valid credentials are limited.
    pub connection_oriented: bool,
    /// Opens the relay sockets of this listener's allocations.
    pub relays: Arc<dyn RelayAddressGenerator>,
    /// Follows this listener's allocations.
    pub observer: Arc<dyn Observer>,
}

/// What a [`Server`](super::Server) is made of.
pub struct ServerConfig {
    pub listeners: Vec<ListenerConfig>,
    pub realm: String,
    /// Knows the users.
    pub auth_handler: Arc<dyn AuthHandler>,
    /// How long a channel stays bound unless refreshed. Zero means the
    /// usual ten minutes.
    pub channel_bind_timeout: Duration,
    pub limits: Limits,
}

impl ServerConfig {
    pub fn validate(&self) -> Result<()> {
        if self.listeners.is_empty() {
            return Err(Error::ErrNoAvailableConns);
        }
        Ok(())
    }
}
