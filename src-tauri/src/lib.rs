//! Neuron — backend entry point.
//!
//! Feature `desktop` (default): the desktop app and the `neuron` command line. Without it, only the core shared
//! with the phone app (mobile/): remote layer as a client, database, events, attachments (see [`client`]).

// Core, also in the phone app.
pub mod attachments;
pub mod client;
pub mod db;
pub mod error;
pub mod events;
pub mod i18n;
pub mod release;
pub mod remote;
pub mod util;

// Desktop app.
#[cfg(feature = "desktop")]
pub mod agents;
#[cfg(feature = "desktop")]
pub mod app_settings;
#[cfg(feature = "desktop")]
pub mod background;
#[cfg(feature = "desktop")]
pub mod cli;
#[cfg(feature = "desktop")]
pub mod clipboard;
#[cfg(feature = "desktop")]
pub mod commands;
#[cfg(feature = "desktop")]
pub mod context;
#[cfg(feature = "desktop")]
pub mod control;
#[cfg(feature = "desktop")]
pub mod desktop;
#[cfg(feature = "desktop")]
pub mod diagnostics;
#[cfg(feature = "desktop")]
pub mod env_path;
#[cfg(feature = "desktop")]
pub mod group;
#[cfg(feature = "desktop")]
pub mod interchat;
#[cfg(feature = "desktop")]
mod launch;
#[cfg(feature = "desktop")]
pub mod memory;
#[cfg(feature = "desktop")]
pub mod notifications;
#[cfg(feature = "desktop")]
pub mod pricing;
#[cfg(feature = "desktop")]
pub mod state;
#[cfg(feature = "desktop")]
pub mod update;
#[cfg(feature = "desktop")]
pub mod usage_import;
#[cfg(feature = "desktop")]
pub mod webkit;

#[cfg(feature = "desktop")]
mod app;
#[cfg(feature = "desktop")]
pub use app::run;
