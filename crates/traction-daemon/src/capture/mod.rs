//! Visual Proof Mode (Step 3b, S1). Everything that touches pixels runs in
//! the short-lived `traction-daemon capture-frame` child ([`child`]); the
//! daemon only schedules it ([`scheduler`]), reads its one JSON line
//! ([`runner`]) and hands the Frame Record to the single writer.

use std::time::Duration;

pub mod child;
pub mod engine;
pub mod grab;
pub mod image;
pub mod nonce;
pub mod permission;
pub mod policy;
pub mod retention;
pub mod runner;
pub mod schedule;
pub mod scheduler;
pub mod settings;
pub mod triggers;
pub mod vault;

/// A new screen whose dHash is within this many bits of the previous
/// Frame's is a duplicate: skipped before encoding.
pub const DHASH_SKIP_DISTANCE: u32 = 3;

/// The daemon kills a `capture-frame` child after this long.
pub const CAPTURE_CHILD_TIMEOUT: Duration = Duration::from_secs(10);

/// A Project is **active** when a `FILE_MUTATION` or Harness event for it
/// happened this recently (S2, Q4). Frames are taken only while one is.
pub const CAPTURE_ACTIVE_WINDOW: Duration = Duration::from_secs(5 * 60);

/// One shared floor under every trigger: no two capture attempts closer than
/// this (S2, Q10).
pub const CAPTURE_MIN_GAP: Duration = Duration::from_secs(20);

/// The last Capture Nonce keeps seeding the schedule this long after the
/// server issued it (the server keeps it that long); after that, offline
/// devices fall back to local jitter until a fresh nonce arrives.
pub const CAPTURE_NONCE_MAX_AGE: Duration =
    Duration::from_millis(traction_core::CAPTURE_NONCE_MAX_AGE_MS);

/// A `TURN_START` or `TOOL_FAIL` event older than this when the scheduler
/// sees it (a backfilled transcript) no longer describes the screen and
/// triggers nothing.
pub const TRIGGER_FRESHNESS: Duration = Duration::from_secs(10);

/// Frames' pixels are deleted this long after capture (S2, Q11), unless the
/// Project is pinned or has a pending submission. Frame Records stay.
pub const VAULT_RETENTION: Duration = Duration::from_millis(traction_core::VAULT_RETENTION_MS);

/// The Vault's default size cap in bytes (2 GB); `[capture] vault_max_bytes`.
pub const DEFAULT_VAULT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// How often the retention job runs.
pub const RETENTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

pub use traction_core::{SCHEDULE_BASE_MS, SCHEDULE_JITTER_MS};

/// Lossy WebP quality (0–100). Measured on 720p frames: see the ticket's
/// comment and `docs/protocol.md` section 4.
pub const DEFAULT_WEBP_QUALITY: f32 = 15.0;
