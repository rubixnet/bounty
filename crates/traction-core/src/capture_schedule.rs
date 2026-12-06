//! The Capture Nonce and the scheduled-capture times derived from it (Step 3b
//! S2, spec choice E, `docs/protocol.md` section 4). One implementation used
//! by the daemon (to pick when to capture) and the server (to recheck the
//! scheduled Frames of a submission), so the two cannot drift.
//!
//! ```text
//! mac      = HMAC-SHA256(key = nonce (32 raw bytes), msg = tₖ as u64 big-endian)
//! interval = 60_000 + (u64::from_be_bytes(mac[..8]) % 30_000)     ms, in [60_000, 89_999]
//! tₖ₊₁     = tₖ + interval
//! t₀       = the first 120_000 ms-aligned window boundary strictly after receipt
//! ```
//!
//! Local jitter (before the first nonce, or once the last one is too old)
//! uses the same reduction over 32 CSPRNG bytes instead of the MAC.

use hmac::{Hmac, KeyInit as _, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// Shortest scheduled interval, in ms.
pub const SCHEDULE_BASE_MS: u64 = 60_000;
/// The jitter span above [`SCHEDULE_BASE_MS`]: intervals are in
/// `[60_000, 89_999]`.
pub const SCHEDULE_JITTER_MS: u64 = 30_000;
/// The window length `t₀` is aligned to (the Chain Link window).
pub const SCHEDULE_WINDOW_MS: u64 = 120_000;
/// The daemon keeps seeding its schedule from a nonce this long after
/// `issued_at_ms` (7 days); the server's schedule check uses the same bound.
pub const CAPTURE_NONCE_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// A Capture Nonce is 32 random bytes.
pub const CAPTURE_NONCE_LEN: usize = 32;

/// Slots walked at most when asking whether a time is on a schedule
/// (about two years): a hostile time far in the future costs bounded work.
const MAX_WALK: u64 = 1_000_000;

/// A per-device server secret from which the daemon derives its scheduled
/// capture times. It travels in the heartbeat reply and lives only in daemon
/// memory and an owner-only data file; it never enters a bundle or a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureNonce {
    /// A short server-assigned token, recorded as a Frame's `nonce_id`.
    pub id: String,
    /// The 32 secret bytes, lowercase hex (64 characters).
    pub nonce: String,
    /// When the server issued it (server clock, ms since the Unix epoch).
    pub issued_at_ms: u64,
}

impl std::fmt::Debug for CaptureNonce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureNonce")
            .field("id", &self.id)
            .field("nonce", &"<secret>")
            .field("issued_at_ms", &self.issued_at_ms)
            .finish()
    }
}

/// Why a [`CaptureNonce`] is malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureNonceError {
    /// `id` is empty, over 64 characters or not `[A-Za-z0-9_-]`.
    Id,
    /// `nonce` is not 64 lowercase hex characters.
    Nonce,
}

impl std::fmt::Display for CaptureNonceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CaptureNonceError::Id => "malformed_nonce_id",
            CaptureNonceError::Nonce => "malformed_capture_nonce",
        })
    }
}

impl std::error::Error for CaptureNonceError {}

impl CaptureNonce {
    /// Checks the grammar and returns the 32 key bytes.
    pub fn key(&self) -> Result<[u8; CAPTURE_NONCE_LEN], CaptureNonceError> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !id_ok {
            return Err(CaptureNonceError::Id);
        }
        let hex = self.nonce.as_bytes();
        if hex.len() != CAPTURE_NONCE_LEN * 2 {
            return Err(CaptureNonceError::Nonce);
        }
        let nibble = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        };
        let mut key = [0u8; CAPTURE_NONCE_LEN];
        for (i, byte) in key.iter_mut().enumerate() {
            let (hi, lo) = (nibble(hex[2 * i]), nibble(hex[2 * i + 1]));
            *byte = hi
                .zip(lo)
                .map(|(h, l)| h << 4 | l)
                .ok_or(CaptureNonceError::Nonce)?;
        }
        Ok(key)
    }

    /// The nonce's lowercase hex for 32 raw bytes.
    pub fn hex(key: &[u8; CAPTURE_NONCE_LEN]) -> String {
        key.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// The interval after slot `t_ms` under `key`, in `[60_000, 89_999]`.
pub fn schedule_interval_ms(key: &[u8; CAPTURE_NONCE_LEN], t_ms: u64) -> u64 {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(&t_ms.to_be_bytes());
    let tag = mac.finalize().into_bytes();
    let head: [u8; 8] = tag[..8].try_into().expect("8 bytes");
    SCHEDULE_BASE_MS + u64::from_be_bytes(head) % SCHEDULE_JITTER_MS
}

/// The local-jitter interval for the 32 CSPRNG bytes `r` (no nonce): the
/// same reduction, without the MAC.
pub fn jitter_interval_ms(r: &[u8; 32]) -> u64 {
    let head: [u8; 8] = r[..8].try_into().expect("8 bytes");
    SCHEDULE_BASE_MS + u64::from_be_bytes(head) % SCHEDULE_JITTER_MS
}

/// `t₀`: the first window boundary strictly after `received_ms`.
pub fn first_slot_after(received_ms: u64) -> u64 {
    (received_ms / SCHEDULE_WINDOW_MS + 1) * SCHEDULE_WINDOW_MS
}

/// `tₖ₊₁` after `t_ms`.
pub fn next_slot(key: &[u8; CAPTURE_NONCE_LEN], t_ms: u64) -> u64 {
    t_ms.saturating_add(schedule_interval_ms(key, t_ms))
}

/// Every slot of the schedule starting at `t0_ms` that lies in
/// `[from_ms, to_ms]`, oldest first.
pub fn slots_between(
    key: &[u8; CAPTURE_NONCE_LEN],
    t0_ms: u64,
    from_ms: u64,
    to_ms: u64,
) -> Vec<u64> {
    let mut slots = Vec::new();
    let mut t = t0_ms;
    let mut walked = 0;
    while t <= to_ms && walked < MAX_WALK {
        if t >= from_ms {
            slots.push(t);
        }
        t = next_slot(key, t);
        walked += 1;
    }
    slots
}

/// Whether `t_ms` is a slot of the schedule that starts at `t0_ms`.
pub fn slot_on_schedule(key: &[u8; CAPTURE_NONCE_LEN], t0_ms: u64, t_ms: u64) -> bool {
    let mut t = t0_ms;
    let mut walked = 0;
    while t < t_ms && walked < MAX_WALK {
        t = next_slot(key, t);
        walked += 1;
    }
    t == t_ms
}
