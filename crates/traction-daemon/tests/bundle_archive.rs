//! Seam: the S3 `.traction-bundle` archive of a real daemon, through the real
//! binary: Frames encoded from recorded real WebP screens, encrypted into a
//! real Vault, recorded by the writer's own insert and sealed by the real
//! finalizer; `export-bundle [--redact]` and `verify` as a user runs them.
//!
//! Covers the CLI half of the S3 red-team rows, Gate 2 (Redaction removes
//! every byte of the redacted Frames) and the "before export, the daemon
//! decides" rule. The server half is `traction-server/tests/postgres_frames.rs`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::TestDaemon;
use common::chain::ALPHA;
use rusqlite::Connection;
use traction_core::archive::{
    ArchiveContents, ArchiveFile, compress, decompress, header, read_archive, tar,
};
use traction_core::{
    ArchiveLimits, AuditBundle, BundlePolicy, FrameRecord, FrameTrigger, verify_bundle,
    write_archive,
};
use traction_daemon::{
    Bgra, ChildReport, DB_FILE, FrameRecordWrite, VaultKey, enable_visual_proof, finalize_settled,
    frame_path, read_frame, record_frame, store_frame,
};

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("../../traction-server/tests/data/frames/large_2400x1500.webp"),
    include_bytes!("../../traction-server/tests/data/frames/normal_1280x800.webp"),
];
/// Frames in the rig: two per sealed window over three windows.
const N: usize = 6;

fn now_ms() -> u64 {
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

fn hash_bytes(hex: &str) -> [u8; 32] {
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

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("run traction-daemon")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A stopped daemon's data folder holding `N` real Frames of `ALPHA`, all
/// sealed into Chain Links.
struct Rig {
    daemon: TestDaemon,
    /// `frame_id`s, oldest first.
    ids: Vec<String>,
}

impl Rig {
    fn new() -> Self {
        let mut daemon = TestDaemon::start();
        daemon.shutdown();
        let dir = daemon.data_dir().to_path_buf();
        enable_visual_proof(&dir).unwrap();
        let key = VaultKey::load(&dir).unwrap().unwrap();
        let width = traction_core::TRACTION_RULES_1.activity_rollup_ms;
        let base = (now_ms() - 30 * 60_000) / width * width;
        let db = Connection::open(dir.join(DB_FILE)).unwrap();
        let mut ids = Vec::new();
        for n in 0..N {
            let at = base + (n as u64 / 2) * width + 20_000 + (n as u64 % 2) * 50_000;
            common::chain::event(&db, n as u64 + 1, ALPHA, at);
            presence(&db, at / 60_000 * 60_000);
            let report = store_frame(
                &dir,
                &key,
                &bgra(FIXTURES[n % 2], n as u8),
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
                    &dir,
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
                        vault_file: frame_path(&dir, &frame_id),
                    },
                )
                .unwrap()
            );
            ids.push(frame_id);
        }
        drop(db);
        finalize_settled(&dir, now_ms()).unwrap();
        Self { daemon, ids }
    }

    fn dir(&self) -> &Path {
        self.daemon.data_dir()
    }

    fn out(&self, name: &str) -> PathBuf {
        self.dir().join(name)
    }

    fn export(&self, out: &Path, redact: &[&str]) -> Output {
        let mut args = vec![
            "export-bundle",
            "--project",
            ALPHA,
            "--out",
            out.to_str().unwrap(),
            "--data-dir",
            self.dir().to_str().unwrap(),
        ];
        for id in redact {
            args.extend(["--redact", id]);
        }
        run(&args)
    }

    /// Exports the archive and returns its bytes.
    fn archive(&self) -> Vec<u8> {
        let out = self.out("alpha.traction-bundle");
        let exported = self.export(&out, &[]);
        assert_eq!(exported.status.code(), Some(0), "{}", text(&exported));
        std::fs::read(out).unwrap()
    }

    /// The decrypted `(webp, salt)` of a Frame still in the Vault.
    fn pixels(&self, id: &str) -> (Vec<u8>, Vec<u8>) {
        let key = VaultKey::load(self.dir()).unwrap().unwrap();
        let hash: String = Connection::open(self.dir().join(DB_FILE))
            .unwrap()
            .query_row(
                "SELECT frame_hash FROM frame WHERE frame_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        let (salt, webp) = read_frame(self.dir(), &key, id, &hash_bytes(&hash)).unwrap();
        (webp, salt.to_vec())
    }
}

fn verify_cli(dir: &Path, bytes: &[u8], name: &str) -> Output {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    run(&["verify", path.to_str().unwrap()])
}

fn open(bytes: &[u8]) -> (AuditBundle, ArchiveContents) {
    let contents = read_archive(bytes, &ArchiveLimits::default()).unwrap();
    let bundle = serde_json::from_slice(&contents.bundle_json).unwrap();
    (bundle, contents)
}

fn files(contents: &ArchiveContents) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    contents
        .frames
        .iter()
        .map(|(id, f)| (id.clone(), f.webp.clone().unwrap(), f.salt.clone().unwrap()))
        .collect()
}

/// The CLI fails with `FAIL <code>` (exit 1).
fn assert_cli_fails(dir: &Path, bytes: &[u8], code: &str) {
    let out = verify_cli(dir, bytes, "tampered.traction-bundle");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with(&format!("FAIL {code} ")),
        "{}",
        text(&out)
    );
}

#[test]
fn a_real_daemons_archive_round_trips_through_the_cli() {
    let rig = Rig::new();
    let bytes = rig.archive();
    assert!(traction_core::archive::is_archive(&bytes));
    let (bundle, contents) = open(&bytes);
    assert_eq!(bundle.manifest.body.bundle_schema, 2);
    assert_eq!(bundle.frames.len(), N);
    assert_eq!(contents.frames.len(), N, "every Frame ships its files");
    for (id, f) in &contents.frames {
        assert_eq!(&f.webp.as_ref().unwrap()[..4], b"RIFF", "{id}");
        assert_eq!(f.salt.as_ref().unwrap().len(), 16);
    }

    let out = verify_cli(rig.dir(), &bytes, "copy.traction-bundle");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("OK chains=1 "), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "FRAMES schema=2 count={N} redacted_user=0 redacted_user_pct=0.00 expired=0 \
             expired_pct=0.00 files=checked"
        )),
        "{stdout}"
    );

    // The JSON-only export stays: entries and records, no files.
    let json = rig.out("alpha.traction-bundle.json");
    assert_eq!(rig.export(&json, &[]).status.code(), Some(0));
    let out = run(&["verify", json.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains("files=not_checked"), "{}", text(&out));
}

#[test]
fn gate_2_redacting_three_frames_removes_every_byte_of_them() {
    let rig = Rig::new();
    let redact: Vec<&str> = [0usize, 3, 5]
        .iter()
        .map(|i| rig.ids[*i].as_str())
        .collect();
    let secrets: Vec<(Vec<u8>, Vec<u8>)> = redact.iter().map(|id| rig.pixels(id)).collect();

    let out = rig.out("redacted.traction-bundle");
    let exported = rig.export(&out, &redact);
    assert_eq!(exported.status.code(), Some(0), "{}", text(&exported));
    assert!(text(&exported).contains("redacted 3 frame(s) permanently"));

    // The Vault files are gone for good and the choice is recorded.
    let db = Connection::open(rig.dir().join(DB_FILE)).unwrap();
    for id in &redact {
        assert!(!frame_path(rig.dir(), id).exists(), "{id}");
        let state: String = db
            .query_row(
                "SELECT pixels_state FROM frame WHERE frame_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "redacted");
    }
    let recorded: i64 = db
        .query_row("SELECT count(*) FROM frame_redaction", [], |r| r.get(0))
        .unwrap();
    assert_eq!(recorded, 3);
    let frames: i64 = db
        .query_row("SELECT count(*) FROM frame", [], |r| r.get(0))
        .unwrap();
    assert_eq!(frames, N as i64, "Frame Records stay");

    // None of their WebP or salt bytes occurs anywhere in the stream.
    let bytes = std::fs::read(&out).unwrap();
    let stream = decompress(&bytes, ArchiveLimits::default().max_decompressed_bytes).unwrap();
    for (webp, salt) in &secrets {
        assert!(!contains(&stream, webp), "redacted WebP bytes leaked");
        assert!(!contains(&stream, salt), "redacted salt leaked");
        assert!(
            !contains(&stream, &webp[webp.len() - 64..]),
            "a WebP tail leaked"
        );
    }

    // It verifies, and the share is exact (3 of N, computed from entries).
    let report = verify_bundle(&bytes, &BundlePolicy::default()).expect("verifies");
    assert_eq!(report.frames.frame_count, N);
    assert_eq!(report.frames.redacted_user, 3);
    assert_eq!(report.frames.redacted_user_pct(), 300.0 / N as f64);
    assert_eq!(report.frames.expired, 0);
    let cli = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(cli.status.code(), Some(0), "{}", text(&cli));
    assert!(
        text(&cli).contains("redacted_user=3 redacted_user_pct=50.00"),
        "{}",
        text(&cli)
    );
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_vault_file_deleted_before_export_is_a_counted_user_redaction() {
    let rig = Rig::new();
    std::fs::remove_file(frame_path(rig.dir(), &rig.ids[2])).unwrap();
    // An unreadable file (garbage) is the same.
    std::fs::write(frame_path(rig.dir(), &rig.ids[4]), b"not a vault file").unwrap();
    let bytes = rig.archive();
    let (bundle, contents) = open(&bytes);
    for i in [2, 4] {
        let entry = &bundle.frames[i];
        assert_eq!(entry.record.frame_id, rig.ids[i]);
        assert!(entry.redacted);
        assert_eq!(entry.reason, Some(traction_core::RedactionReason::User));
        assert!(!contents.frames.contains_key(&rig.ids[i]));
    }
    let report = verify_bundle(&bytes, &BundlePolicy::default()).expect("verifies");
    assert_eq!(report.frames.redacted_user, 2);

    // Retention's `expired` state exports as `reason: "expired"` (and, being
    // younger than 45 days, the verifier counts the claim as a user one).
    Connection::open(rig.dir().join(DB_FILE))
        .unwrap()
        .execute(
            "UPDATE frame SET pixels_state = 'expired' WHERE frame_id = ?1",
            [&rig.ids[1]],
        )
        .unwrap();
    let (bundle, _) = open(&rig.archive());
    assert_eq!(
        bundle.frames[1].reason,
        Some(traction_core::RedactionReason::Expired)
    );
    assert_eq!(bundle.manifest.body.expired_count, Some(1));
    let out = verify_cli(rig.dir(), &rig.archive(), "expired.traction-bundle");
    assert!(
        text(&out).contains("WARN expired_claim_too_young count=1"),
        "{}",
        text(&out)
    );
}

#[test]
fn redact_refuses_a_running_daemon_and_unknown_ids_and_says_it_is_permanent() {
    let mut rig = Rig::new();
    let usage = run(&["export-bundle"]);
    assert!(
        text(&usage).contains("PERMANENTLY deletes"),
        "{}",
        text(&usage)
    );

    let out = rig.out("x.traction-bundle");
    let unknown = rig.export(&out, &["1-00"]);
    assert_eq!(unknown.status.code(), Some(1), "{}", text(&unknown));
    assert!(text(&unknown).contains("unknown frame id 1-00"));
    let malformed = rig.export(&out, &["../x"]);
    assert!(text(&malformed).contains("is not a frame id"));

    let id = rig.ids[0].clone();
    rig.daemon.restart_in_place(|_| {});
    let running = rig.export(&out, &[&id]);
    assert_eq!(running.status.code(), Some(1), "{}", text(&running));
    assert!(
        text(&running).contains("daemon is running"),
        "{}",
        text(&running)
    );
    assert!(frame_path(rig.dir(), &id).exists(), "nothing was deleted");
    rig.daemon.shutdown();
}

// ---- red-team rows through the CLI (spec S3) ----------------------------

#[test]
fn tampered_frame_files_fail_with_exact_codes() {
    let rig = Rig::new();
    let bytes = rig.archive();
    let (bundle, contents) = open(&bytes);
    let json = contents.bundle_json.clone();
    let dir = rig.dir();

    // Swapping two Frames' files.
    let mut swapped = files(&contents);
    let (a, b) = (swapped[0].clone(), swapped[1].clone());
    swapped[0] = (a.0, b.1, b.2);
    swapped[1] = (b.0, a.1, a.2);
    assert_cli_fails(dir, &write_archive(&json, &swapped), "frame_hash_mismatch");

    // One byte flipped in a WebP, then in a salt.
    for salt in [false, true] {
        let mut flipped = files(&contents);
        let file = if salt {
            &mut flipped[2].2
        } else {
            &mut flipped[2].1
        };
        let at = file.len() / 2;
        file[at] ^= 0x40;
        assert_cli_fails(dir, &write_archive(&json, &flipped), "frame_hash_mismatch");
    }

    // An unredacted Frame's files deleted after export.
    let mut stripped = files(&contents);
    stripped.remove(1);
    assert_cli_fails(dir, &write_archive(&json, &stripped), "frame_missing");

    // ... plus its entry flipped to `redacted: true`.
    let mut value: serde_json::Value = serde_json::from_slice(&json).unwrap();
    value["frames"][1]["redacted"] = true.into();
    value["frames"][1]["reason"] = "user".into();
    let flipped = traction_core::canonical_json(&value).unwrap();
    assert_cli_fails(
        dir,
        &write_archive(&flipped, &stripped),
        "manifest_frames_mismatch",
    );

    // ... and the manifest re-signed with another key to match.
    let mut forged: AuditBundle = serde_json::from_slice(&flipped).unwrap();
    let body = &mut forged.manifest.body;
    body.frames_digest = Some(traction_core::frames_digest(&forged.frames));
    body.redacted_count = Some(1);
    let rogue =
        traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([0x5a; 32])).unwrap();
    forged.manifest.signature = traction_core::sign_manifest(
        &rogue,
        &serde_json::to_value(&forged.manifest.body).unwrap(),
    )
    .unwrap();
    assert_cli_fails(
        dir,
        &write_archive(&forged.to_canonical_bytes(), &stripped),
        "manifest_signature_invalid",
    );

    // An entry dropped (with its files).
    let mut value: serde_json::Value = serde_json::from_slice(&json).unwrap();
    value["frames"].as_array_mut().unwrap().remove(3);
    let mut fewer = files(&contents);
    fewer.retain(|(id, _, _)| *id != bundle.frames[3].record.frame_id);
    assert_cli_fails(
        dir,
        &write_archive(&traction_core::canonical_json(&value).unwrap(), &fewer),
        "manifest_frames_mismatch",
    );

    // An extra file.
    let mut extra = files(&contents);
    extra.push(("1-00".into(), b"RIFF".to_vec(), vec![0; 16]));
    assert_cli_fails(dir, &write_archive(&json, &extra), "frame_unexpected");
}

#[test]
fn a_record_removed_from_the_local_table_fails_its_window_after_export() {
    let rig = Rig::new();
    let db = Connection::open(rig.dir().join(DB_FILE)).unwrap();
    db.execute_batch("DROP TRIGGER frame_no_delete").unwrap();
    db.execute("DELETE FROM frame WHERE frame_id = ?1", [&rig.ids[3]])
        .unwrap();
    drop(db);
    let bytes = rig.archive();
    let out = verify_cli(rig.dir(), &bytes, "missing-record.traction-bundle");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("FAIL payload_hash_mismatch "),
        "{stdout}"
    );
    assert!(stdout.trim_end().ends_with("part=frames"), "{stdout}");
}

#[test]
fn bombs_traversal_and_symlinks_are_malformed() {
    let rig = Rig::new();
    let bytes = rig.archive();
    let (_, contents) = open(&bytes);
    let json = contents.bundle_json;

    // A zstd bomb: a few KB that decompress past 4 × 64 MB.
    let bomb = traction_core::archive::zstd_rle_bomb(257 * 1024 * 1024);
    assert!(bomb.len() < 1 << 20, "{}", bomb.len());
    assert_cli_fails(rig.dir(), &bomb, "malformed_bundle");

    let with = |extra: [u8; 512]| {
        let mut raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: &json,
        }]);
        raw.truncate(raw.len() - 1024);
        raw.extend_from_slice(&extra);
        raw.resize(raw.len() + 1024, 0);
        compress(&raw)
    };
    assert_cli_fails(
        rig.dir(),
        &with(header("../frames/1-00.webp", 0, b'0', "")),
        "malformed_bundle",
    );
    assert_cli_fails(
        rig.dir(),
        &with(header("frames/1-00.webp", 0, b'2', "../../.ssh/id_ed25519")),
        "malformed_bundle",
    );
}
