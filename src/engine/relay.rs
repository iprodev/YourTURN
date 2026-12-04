use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use webrtc_util::Conn;

use crate::engine::error::Result;

/// A relay socket and the address clients are told it has.
pub type Relay = (Arc<dyn Conn + Send + Sync>, SocketAddr);

/// Opens the relay socket of a new allocation.
#[async_trait]
pub trait RelayAddressGenerator: Send + Sync {
    /// Whether relays of this address family can be opened.
    fn supports_family(&self, _use_ipv4: bool) -> bool {
        true
    }

    /// Opens a relay socket for `client` (the address its request came
    /// from). `requested_port` 0 means any port.
    async fn allocate_conn(
        &self,
        client: SocketAddr,
        use_ipv4: bool,
        requested_port: u16,
    ) -> Result<Relay>;
}
