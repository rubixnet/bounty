//! Installers that wire a Harness into Traction (`traction-daemon install
//! <harness>`).
//!
//! - [`claude_code`]: the Claude Code installer and its report.
//! - `settings`: the `settings.json` hook merge.
//! - `commands`: the `/stop-track` and `/resume-track` command files.
//! - [`opencode`]: the OpenCode installer (plugin and command files).
//! - `token`: the `TRACTION_TOKEN` step both installers share.
//! - `profile`: the `TRACTION_TOKEN` block in shell profiles.
//! - `user_env` (Windows): `TRACTION_TOKEN` under `HKCU\Environment`.
//! - [`autostart`]: user-space login items for the daemon and tray helper.
//! - `version`: the `claude --version` check.
//! - `ordered_json`: a JSON value that keeps the user's key order.

pub mod autostart;
pub mod claude_code;
mod commands;
pub(crate) mod doctor;
pub mod opencode;
mod ordered_json;
mod profile;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod release_process;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod release_receipt;
pub(crate) mod release_upgrade;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod removal;
mod settings;
mod token;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod unix_release;
#[cfg(windows)]
mod user_env;
mod version;
#[cfg(windows)]
pub mod windows_release;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use removal::{run as run_uninstall, run_purge};
pub use settings::BACKUP_SUFFIX;
pub use version::{MIN_ON_FAILURE_VERSION, VERSION_TIMEOUT, Version};
