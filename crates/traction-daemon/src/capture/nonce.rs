//! The Capture Nonce on disk: `<data-dir>/capture_nonce.json`, owner-only,
//! written by the sync client when a heartbeat reply carries one and read by
//! the capture scheduler. It lives nowhere else: not in SQLite, a bundle or a
//! log (`CaptureNonce`'s `Debug` never prints the secret).

use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use traction_core::CaptureNonce;

use crate::local_state::write_owner_only;

/// The data file holding the last nonce the server issued.
pub const CAPTURE_NONCE_FILE: &str = "capture_nonce.json";

/// A nonce and when the daemon received it (`t₀` is the first window
/// boundary strictly after that time).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredNonce {
    pub nonce: CaptureNonce,
    pub received_at_ms: u64,
}

impl StoredNonce {
    /// The stored nonce; missing or malformed is none (local jitter).
    pub fn load(data_dir: &Path) -> Option<Self> {
        let bytes = std::fs::read(data_dir.join(CAPTURE_NONCE_FILE)).ok()?;
        let stored: Self = serde_json::from_slice(&bytes).ok()?;
        stored.nonce.key().ok()?;
        Some(stored)
    }

    /// Whether the nonce may still seed a schedule at `now_ms`: for
    /// `max_age` after the server issued it (`CAPTURE_NONCE_MAX_AGE`, by
    /// the daemon's clock), because the server still holds it that long.
    pub fn usable_at(&self, now_ms: u64, max_age: Duration) -> bool {
        let age_limit = u64::try_from(max_age.as_millis()).unwrap_or(u64::MAX);
        now_ms < self.nonce.issued_at_ms.saturating_add(age_limit)
    }
}

/// Stores a nonce the heartbeat reply delivered at `received_at_ms`. The
/// nonce already stored (same `id`) is kept as is, so a repeated reply never
/// moves `t₀`; a malformed nonce is refused.
pub fn store(data_dir: &Path, nonce: &CaptureNonce, received_at_ms: u64) -> io::Result<()> {
    nonce
        .key()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if StoredNonce::load(data_dir).is_some_and(|s| s.nonce.id == nonce.id) {
        return Ok(());
    }
    let text = serde_json::to_vec(&StoredNonce {
        nonce: nonce.clone(),
        received_at_ms,
    })
    .map_err(io::Error::other)?;
    std::fs::create_dir_all(data_dir)?;
    write_owner_only(data_dir, CAPTURE_NONCE_FILE, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nonce(id: &str) -> CaptureNonce {
        CaptureNonce {
            id: id.into(),
            nonce: "ab".repeat(32),
            issued_at_ms: 1_000_000,
        }
    }

    #[test]
    fn a_nonce_round_trips_and_a_repeat_keeps_the_first_receipt_time() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(StoredNonce::load(dir.path()), None);
        store(dir.path(), &nonce("cn-1"), 5_000).unwrap();
        store(dir.path(), &nonce("cn-1"), 99_000).unwrap();
        let stored = StoredNonce::load(dir.path()).unwrap();
        assert_eq!(stored.received_at_ms, 5_000, "t0 does not move");
        store(dir.path(), &nonce("cn-2"), 99_000).unwrap();
        assert_eq!(StoredNonce::load(dir.path()).unwrap().nonce.id, "cn-2");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(CAPTURE_NONCE_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "owner-only");
        }
    }

    #[test]
    fn a_malformed_nonce_is_refused_and_a_corrupt_file_is_no_nonce() {
        let dir = tempfile::tempdir().unwrap();
        let bad = CaptureNonce {
            nonce: "xyz".into(),
            ..nonce("cn-1")
        };
        assert!(store(dir.path(), &bad, 1).is_err());
        assert_eq!(StoredNonce::load(dir.path()), None);
        std::fs::write(dir.path().join(CAPTURE_NONCE_FILE), b"{not json").unwrap();
        assert_eq!(StoredNonce::load(dir.path()), None);
    }

    #[test]
    fn a_nonce_is_usable_for_seven_days_after_issue() {
        let stored = StoredNonce {
            nonce: nonce("cn-1"),
            received_at_ms: 0,
        };
        let week = Duration::from_secs(7 * 86_400);
        assert!(stored.usable_at(1_000_000 + 7 * 86_400_000 - 1, week));
        assert!(!stored.usable_at(1_000_000 + 7 * 86_400_000, week));
    }
}
