//! The TURN protocol engine: requests, allocations, permissions, channels.
//!
//! This is the server side of the [`turn`](https://crates.io/crates/turn)
//! crate 0.17.3 of the WebRTC.rs project (MIT license, see `LICENSE-MIT` in
//! this directory), kept in this repository so that YourTURN decides how
//! sessions are admitted, counted and ended. The protocol handling is
//! theirs; what differs:
//!
//! * nonces are signed, not stored: a flood of requests without credentials
//!   costs nothing to keep and cannot slow other requests down;
//! * wrong passwords are counted per client address, and an address that
//!   keeps guessing is paused ([`server::guard`]);
//! * answers to requests without credentials are limited per address, so the
//!   server is of no use for reflecting traffic at somebody else;
//! * an [`Observer`](observer::Observer) admits, sees and can refuse every
//!   allocation (quotas), and learns when one ends;
//! * a relay socket is opened for a known client
//!   ([`RelayAddressGenerator`](relay::RelayAddressGenerator));
//! * an allocation made with time-limited credentials ends when they expire;
//! * permissions and channels per allocation are limited;
//! * the listening socket is never closed on behalf of one allocation.

pub mod allocation;
pub mod auth;
pub mod error;
pub mod observer;
pub mod proto;
pub mod relay;
pub mod server;

pub use error::Error;
