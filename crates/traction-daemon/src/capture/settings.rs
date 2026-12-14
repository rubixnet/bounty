//! The Visual Proof Mode flag: `<data-dir>/visual_proof.json`, written by
//! `traction-daemon visual-proof enable|disable` and read by the scheduler
//! on every slot, so a running daemon follows it without a restart. Off by
//! default (no file). Enabling creates `vault.key`; the `enable` *command*
//! (not [`enable`]) also asks macOS for Screen Recording access, the only
//! place anything does (see [`super::permission`]).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::vault::VaultKey;
use super::{DEFAULT_WEBP_QUALITY, grab, permission};
use crate::audit::Outcome;
use crate::local_state::write_atomically;

/// The flag file in the data folder.
pub const VISUAL_PROOF_FILE: &str = "visual_proof.json";

const USAGE: &str = "usage: traction-daemon visual-proof enable|disable|status [--data-dir <path>]";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualProof {
    pub enabled: bool,
    #[serde(default)]
    pub generation: u64,
    /// Lossy WebP quality (0–100).
    #[serde(default = "default_quality")]
    pub webp_quality: f32,
}

fn default_quality() -> f32 {
    DEFAULT_WEBP_QUALITY
}

impl Default for VisualProof {
    fn default() -> Self {
        Self {
            enabled: false,
            generation: 0,
            webp_quality: DEFAULT_WEBP_QUALITY,
        }
    }
}

impl VisualProof {
    /// The stored flag; missing or unreadable is off (fail closed).
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(data_dir.join(VISUAL_PROOF_FILE))
            .ok()
            .and_then(|bytes| Self::parse(&bytes))
            .unwrap_or_default()
    }

    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|settings| (0.0..=100.0).contains(&settings.webp_quality))
    }

    fn store(&self, data_dir: &Path) -> io::Result<()> {
        let text = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_atomically(data_dir, VISUAL_PROOF_FILE, &text)
    }
}

/// Serializes a permission change with acceptance of a completed Frame.
pub(super) fn permission_lock(data_dir: &Path) -> io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("visual_proof.lock"))?;
    file.lock()?;
    Ok(file)
}

fn set_enabled(data_dir: &Path, enabled: bool) -> io::Result<()> {
    let _lock = permission_lock(data_dir)?;
    let mut proof = VisualProof::load(data_dir);
    proof.enabled = enabled;
    proof.generation = getrandom::u64().map_err(|e| io::Error::other(e.to_string()))?;
    proof.store(data_dir)
}

/// Turns Visual Proof Mode on, creating the Vault and its key first.
pub fn enable(data_dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    VaultKey::load_or_create(data_dir)?;
    set_enabled(data_dir, true)
}

/// Turns Visual Proof Mode off. Stored Frames stay (their records are sealed).
pub fn disable(data_dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    set_enabled(data_dir, false)
}

/// `traction-daemon visual-proof enable|disable|status [--data-dir <path>]`.
pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<Outcome, String> {
    let action = args
        .next()
        .and_then(|a| a.into_string().ok())
        .ok_or(USAGE)?;
    let mut data_dir: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let data_dir = match data_dir {
        Some(dir) => dir,
        None => {
            crate::DaemonConfig::default_for_user()
                .map_err(|e| e.to_string())?
                .data_dir
        }
    };
    let fail = |e: io::Error| format!("cannot update {VISUAL_PROOF_FILE}: {e}");
    let stdout = match action.as_str() {
        "enable" => {
            // The one place that may ask the OS for screen capture access.
            if let Err(why) = grab::support() {
                return Ok(Outcome {
                    stdout: format!("visual proof: unsupported({why}); left off\n"),
                    code: 1,
                });
            }
            enable(&data_dir).map_err(fail)?;
            if permission::request_access() {
                "visual proof: on\n".to_owned()
            } else {
                "visual proof: enabled, but the OS has not granted screen capture yet \
                 (permission_missing); no Frames are taken until it does\n"
                    .to_owned()
            }
        }
        "disable" => {
            disable(&data_dir).map_err(fail)?;
            "visual proof: off\n".to_owned()
        }
        "status" => format!("visual proof: {}\n", permission::status(&data_dir)),
        _ => return Err(USAGE.to_owned()),
    };
    Ok(Outcome { stdout, code: 0 })
}
