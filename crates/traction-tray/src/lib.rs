//! The Traction Tray Helper: menu, icon and hotkey for Device Pause.
//!
//! A bus client only: it never records anything, never starts, restarts or
//! stops the daemon, and never sends a time (the daemon stamps pause and
//! resume itself). Excluded from the Cargo workspace so the workspace never
//! needs GTK; see `Cargo.toml`.

pub mod client;
pub mod hotkey;
pub mod icon;
pub mod lock;
pub mod menu;
pub mod settings;
pub mod time;
pub mod worker;
