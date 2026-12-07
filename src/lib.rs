//! `upgr` is one frontend for every package manager on a system.
//!
//! The crate is layered so each part can be used and tested on its own:
//!
//! - `manager` defines the `Manager` trait, the built-in
//!   backends and config-defined custom backends. Managers only *describe*
//!   commands and parse output; they never run anything themselves.
//! - `exec` runs those descriptions, handling privilege escalation,
//!   output capture, streaming and cancellation.
//! - `resolve` works out which source a bare package name refers to.
//! - `diagnose` explains failures in plain language for both frontends.
//! - [`engine`] ties configuration, managers and the runner together into the
//!   operations both frontends need.
//! - `automation` describes rules that react to updates, schedules and
//!   finished tasks; `service` runs them in the background with a tray icon
//!   and desktop notifications.
//! - [`cli`] and `gui` (behind the `gui` feature) are thin frontends on top.

// Automations, the service and much of the engine exist for the GUI and the
// background service. A build without one of them leaves parts unused, which
// is expected; the full build still catches dead code.
#![cfg_attr(
    not(all(feature = "gui", feature = "background")),
    allow(dead_code, unused_imports, unreachable_pub)
)]

mod automation;
pub mod cli;
pub mod config;
mod diagnose;
pub mod engine;
mod error;
mod exec;
#[cfg(feature = "gui")]
pub mod gui;
mod human;
mod icon;
mod manager;
mod resolve;
mod service;

pub use error::{Error, Result};
