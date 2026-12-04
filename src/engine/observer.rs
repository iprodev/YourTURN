//! How the program around the engine follows, limits and ends allocations.

use std::net::SocketAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;

use webrtc_util::Conn;

use crate::engine::allocation::manager::Manager;
use crate::engine::allocation::{Allocation, AllocationInfo};

/// Why a new allocation is turned away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// This client or user has as many as it may have
    /// (486 Allocation Quota Reached).
    Quota,
    /// The server as a whole is full (508 Insufficient Capacity).
    Capacity,
}

/// Why an allocation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Its client gave it back.
    Released,
    /// Nobody refreshed it, or its time-limited credentials ran out.
    Expired,
    /// Its relay socket stopped working.
    RelayStopped,
    /// Ended from outside, with its [`AllocationHandle`].
    Stopped,
    /// The server is closing.
    Shutdown,
}

/// Ends an allocation from outside the engine.
#[derive(Clone)]
pub struct AllocationHandle {
    pub(crate) manager: Weak<Manager>,
    pub(crate) allocation: Weak<Allocation>,
}

impl AllocationHandle {
    /// Ends the allocation. When this returns, its client has none any
    /// more and may ask for a new one; the relay socket is closed a moment
    /// later, and [`Observer::closed`] is told ([`Ended::Stopped`]).
    pub fn end(&self) {
        let Some(allocation) = self.allocation.upgrade() else {
            return;
        };
        if let Some(manager) = self.manager.upgrade() {
            manager.forget(&allocation);
        }
        allocation.stop();
    }
}

/// Why a login failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginFailure {
    UnknownUser,
    ExpiredCredentials,
    WrongPassword,
}

/// Follows the allocations of one listener. Every method is called from the
/// listener's own task and must return quickly.
pub trait Observer: Send + Sync {
    /// Whether `username` at `client` could get one more allocation right
    /// now. Asked before a relay socket is opened; [`Observer::open`] has
    /// the last word.
    fn admit(&self, _client: SocketAddr, _username: &str) -> Result<(), Refusal> {
        Ok(())
    }

    /// An allocation is about to start on `relay`; `handle` ends it.
    /// Refusing it here closes the relay socket again and nothing else
    /// happens.
    fn open(
        &self,
        _info: &AllocationInfo,
        _relay: &Arc<dyn Conn + Send + Sync>,
        _handle: AllocationHandle,
    ) -> Result<(), Refusal> {
        Ok(())
    }

    /// An allocation that [`Observer::open`] accepted is over. Called once.
    fn closed(&self, _info: &AllocationInfo, _relay: &Arc<dyn Conn + Send + Sync>, _why: Ended) {}

    /// A request with credentials was rejected. `paused` is set when this
    /// failure made the engine ignore logins from that address for a while.
    fn login_failed(
        &self,
        _client: SocketAddr,
        _username: &str,
        _why: LoginFailure,
        _paused: Option<Duration>,
    ) {
    }
}

/// An observer that lets everything pass.
pub struct Unobserved;

impl Observer for Unobserved {}
