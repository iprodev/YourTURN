//! # YourTURN
//!
//! A standalone WebRTC TURN/STUN server with a one-click desktop GUI and a
//! command-line interface, built on the pure-Rust `turn` crate.
//!
//! The library is split into a UI-independent core
//! ([`config`], [`net`], [`auth`], [`server`], [`relay`], [`stream`], [`api`],
//! [`controller`], [`info`], [`logging`], [`yourfile`]) and the two front ends ([`cli`] and, with the `gui` feature,
//! `gui`). Both binaries call [`app::run`].

pub mod api;
pub mod app;
pub mod auth;
pub mod cli;
pub mod config;
pub mod controller;
#[cfg(feature = "gui")]
pub mod gui;
pub mod info;
pub mod logging;
pub mod net;
pub mod relay;
pub mod server;
pub mod stream;
pub mod yourfile;

pub use config::{Config, RuntimeConfig};
pub use info::ServerInfo;
pub use server::{SessionInfo, Stats, TurnServer};

/// Display name.
pub const APP_NAME: &str = "YourTURN";
/// Version from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
