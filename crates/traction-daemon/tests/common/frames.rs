//! Real Frames in a stopped daemon's data folder: recorded real WebP screens
//! encoded, salted and encrypted into a real Vault by the capture child's own
//! post-grab path, recorded by the writer's own insert and sealed by the real
//! finalizer. Shared by the S3 archive tests and the S4 `/submit` tests.
#![allow(dead_code)]

use std::path::Path;

use rusqlite::Connection;
use traction_core::{FrameRecord, FrameTrigger};
use traction_daemon::{
    Bgra, ChildReport, DB_FILE, FrameRecordWrite, VaultKey, enable_visual_proof, finalize_settled,
    frame_path, read_frame, record_frame, store_frame,
};

use super::chain::ALPHA;

const FIXTURES: [&[u8]; 2] = [
    include_bytes!("../../../traction-server/tests/data/frames/large_2400x1500.webp"),
    include_bytes!("../../../traction-server/tests/data/frames/normal_1280x800.webp"),
];

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn bgra(bytes: &[u8], shade: u8) -> Bgra {
    let image = webp::Decoder::new(bytes).decode().expect("fixture decodes");
    let channels = if image.is_alpha() { 4 } else { 3 };
    Bgra {
        width: image.width(),
        height: image.height(),
        pixels: image
            .chunks_exact(channels)
            .flat_map(|p| [p[2], p[1].wrapping_add(shade), p[0], 0xFF])
            .collect(),
    }
}

pub fn hash_bytes(hex: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

/// One active presence minute, so the finalizer derives a Work Bucket.
fn presence(db: &Connection, minute_start_ms: u64) {
    let category = serde_json::to_string(&traction_core::CategorySec {
        ide: 30,
        terminal: 30,
        ..traction_core::CategorySec::default()
    })
    .unwrap();
    db.execute(
        "INSERT OR IGNORE INTO presence_minute
             (minute_start_ms, key_events, pointer_events, injected_events, active_subslots,
              cadence_entropy_milli, category_sec, category_switches, idle_sec, telemetry_tier)
         VALUES (?1, 30, 30, 0, 4, 2500, ?2, 2, 0, 'full')",
        rusqlite::params![i64::try_from(minute_start_ms).unwrap(), category],
    )
    .unwrap();
}

/// Seeds `n` real Frames of [`ALPHA`] into the stopped daemon's data folder
/// `dir` (two per window, starting 30 minutes ago) and seals them. Returns
/// the `frame_id`s, oldest first.
pub fn seed_sealed_frames(dir: &Path, n: usize) -> Vec<String> {
    seed_project_frames(dir, n, |_| ALPHA)
}

pub fn seed_project_frames(
    dir: &Path,
    n: usize,
    project: impl Fn(usize) -> &'static str,
) -> Vec<String> {
    enable_visual_proof(dir).unwrap();
    let key = VaultKey::load(dir).unwrap().unwrap();
    let width = traction_core::TRACTION_RULES_1.activity_rollup_ms;
    let base = (now_ms() - 30 * 60_000) / width * width;
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    let mut ids = Vec::new();
    for i in 0..n {
        let at = base + (i as u64 / 2) * width + 20_000 + (i as u64 % 2) * 50_000;
        super::chain::event(&db, i as u64 + 1, project(i), at);
        presence(&db, at / 60_000 * 60_000);
        let report = store_frame(
            dir,
            &key,
            &bgra(FIXTURES[i % 2], i as u8),
            None,
            at,
            traction_daemon::DEFAULT_WEBP_QUALITY,
        );
        let ChildReport::Written {
            frame_id,
            frame_hash,
            width,
            height,
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert!(
            record_frame(
                dir,
                FrameRecordWrite {
                    record: FrameRecord {
                        frame_id: frame_id.clone(),
                        frame_hash,
                        captured_at_ms: at,
                        trigger: FrameTrigger::Scheduled,
                        scheduled_at_ms: Some(at - 300),
                        nonce_id: None,
                    },
                    width,
                    height,
                    vault_file: frame_path(dir, &frame_id),
                },
            )
            .unwrap()
        );
        ids.push(frame_id);
    }
    drop(db);
    finalize_settled(dir, now_ms()).unwrap();
    ids
}

/// The decrypted `(webp, salt)` of a Frame still in the Vault.
pub fn pixels(dir: &Path, id: &str) -> (Vec<u8>, Vec<u8>) {
    let key = VaultKey::load(dir).unwrap().unwrap();
    let hash: String = Connection::open(dir.join(DB_FILE))
        .unwrap()
        .query_row(
            "SELECT frame_hash FROM frame WHERE frame_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let (salt, webp) = read_frame(dir, &key, id, &hash_bytes(&hash)).unwrap();
    (webp, salt.to_vec())
}

/// `needle` occurs in `haystack`.
pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
