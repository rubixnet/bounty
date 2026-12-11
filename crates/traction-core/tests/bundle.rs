//! Seam: the pure Audit Bundle builder and verifier of `traction-core`, in
//! both containers (bare JSON and the `.traction-bundle` archive), with the
//! S3 red-team rows against real (fixture) Frame files.

mod chain_fixture;

use chain_fixture::*;
use serde_json::Value;
use traction_core::archive::{ArchiveFile, compress, header, tar};
use traction_core::{
    ArchiveLimits, AuditBundle, BundleChain, BundleError, BundleInput, BundlePolicy, ChainError,
    FrameEntry, PayloadPart, RedactionReason, VAULT_RETENTION_MS, build_bundle, verify_bundle,
    write_archive,
};

fn bundle_with(
    fix: &Fixture,
    signer_seed: u8,
    frames: Vec<FrameEntry>,
    exported_at_ms: u64,
) -> AuditBundle {
    let chains = fix
        .chains
        .iter()
        .zip(&fix.keys)
        .map(|(links, key)| BundleChain {
            public_key: key.to_hex(),
            links: links.clone(),
        })
        .collect();
    build_bundle(
        &key(signer_seed),
        BundleInput {
            project_id: ALPHA.to_owned(),
            chains,
            work_buckets: fix.rows.work_buckets.clone(),
            commits: fix.rows.commits.clone(),
            rollups: fix.rows.rollups.clone(),
            frames,
            exported_at_ms,
        },
    )
    .expect("builds")
}

fn bundle_bytes(fix: &Fixture, signer_seed: u8) -> Vec<u8> {
    bundle_with(fix, signer_seed, Vec::new(), 42).to_canonical_bytes()
}

/// Every Frame of the fixture as an entry; `redact` lists `(index, reason)`.
fn entries(fix: &Fixture, redact: &[(usize, RedactionReason)]) -> Vec<FrameEntry> {
    fix.rows
        .frames
        .clone()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(i, record)| {
            let reason = redact.iter().find(|(j, _)| *j == i).map(|(_, r)| *r);
            FrameEntry {
                record,
                redacted: reason.is_some(),
                reason,
            }
        })
        .collect()
}

/// The archive of `bundle` with the files of every unredacted entry.
fn archive(fix: &Fixture, bundle: &AuditBundle) -> Vec<u8> {
    write_archive(&bundle.to_canonical_bytes(), &files_of(fix, bundle))
}

fn files_of(fix: &Fixture, bundle: &AuditBundle) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    fix.frame_files
        .iter()
        .filter(|(id, _, _)| {
            bundle
                .frames
                .iter()
                .any(|f| f.record.frame_id == *id && !f.redacted)
        })
        .cloned()
        .collect()
}

fn framed() -> (Fixture, AuditBundle) {
    let fix = build_framed(&[(7, 4)], 2);
    let bundle = bundle_with(&fix, 7, entries(&fix, &[]), 42);
    (fix, bundle)
}

fn chain_error(result: Result<traction_core::BundleReport, BundleError>) -> ChainError {
    match result.expect_err("must fail") {
        BundleError::Chain(error) => error,
        other => panic!("expected a chain error, got {other:?}"),
    }
}

fn verify(bytes: &[u8]) -> Result<traction_core::BundleReport, BundleError> {
    verify_bundle(bytes, &BundlePolicy::default())
}

#[test]
fn a_built_bundle_verifies_and_carries_only_its_project() {
    let fix = build(&[(7, 4)]);
    let bytes = bundle_bytes(&fix, 7);
    let report = verify(&bytes).expect("verifies");
    assert_eq!(report.bundle_schema, 2);
    assert_eq!(report.chain.chains.len(), 1);
    assert_eq!(report.chain.chains[0].links, 4);
    assert!(!report.frame_files_checked, "bare JSON has no files");
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["frames"], serde_json::json!([]));
    assert_eq!(json["manifest"]["bundle_schema"], 2);
    assert_eq!(json["manifest"]["frame_count"], 0);
    // Other Projects appear only as opaque ids inside link payloads.
    assert!(
        json["project_rows"]["work_buckets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["project_id"] == ALPHA)
    );
}

#[test]
fn a_bundle_signed_by_a_key_that_is_not_the_newest_chains_is_not_built() {
    let fix = build(&[(7, 3)]);
    let chains = vec![BundleChain {
        public_key: fix.keys[0].to_hex(),
        links: fix.chains[0].clone(),
    }];
    let err = build_bundle(
        &key(9),
        BundleInput {
            project_id: ALPHA.to_owned(),
            chains,
            work_buckets: Vec::new(),
            commits: Vec::new(),
            rollups: Vec::new(),
            frames: Vec::new(),
            exported_at_ms: 1,
        },
    )
    .expect_err("foreign key");
    assert_eq!(err.code(), "key_is_not_current");
}

#[test]
fn an_edited_manifest_fails_its_signature_and_junk_is_malformed() {
    let fix = build(&[(7, 3)]);
    let mut json: Value = serde_json::from_slice(&bundle_bytes(&fix, 7)).unwrap();
    json["manifest"]["exported_at_ms"] = 43.into();
    let err = chain_error(verify(&serde_json::to_vec(&json).unwrap()));
    assert_eq!(err, ChainError::ManifestSignatureInvalid);
    assert_eq!(err.code(), "manifest_signature_invalid");

    assert_eq!(verify(b"not json"), Err(BundleError::Malformed));
}

#[test]
fn a_manifest_that_lists_other_chains_than_it_ships_is_a_mismatch() {
    let fix = build(&[(7, 3), (9, 2)]);
    let mut json: Value = serde_json::from_slice(&bundle_bytes(&fix, 9)).unwrap();
    json["chains"].as_array_mut().unwrap().remove(0);
    let err = chain_error(verify(&serde_json::to_vec(&json).unwrap()));
    assert_eq!(err, ChainError::ManifestChainsMismatch);
}

/// A 3a (schema 1) bundle: the same bytes the Step 3a builder wrote, with no
/// Frame fields in the manifest.
fn schema_1(fix: &Fixture) -> Vec<u8> {
    let mut json: Value = serde_json::from_slice(&bundle_bytes(fix, 7)).unwrap();
    let manifest = json["manifest"].as_object_mut().unwrap();
    for field in [
        "frames_digest",
        "frame_count",
        "redacted_count",
        "expired_count",
        "signature",
    ] {
        manifest.remove(field);
    }
    manifest.insert("bundle_schema".into(), 1.into());
    let body = Value::Object(manifest.clone());
    let signature = traction_core::sign_manifest(&key(7), &body).unwrap();
    json["manifest"]["signature"] = signature.into();
    traction_core::canonical_json(&json).unwrap()
}

#[test]
fn schema_1_still_verifies_in_either_container() {
    let fix = build(&[(7, 3)]);
    let v1 = schema_1(&fix);
    let report = verify(&v1).expect("bare schema 1");
    assert_eq!(report.bundle_schema, 1);
    let report = verify(&write_archive(&v1, &[])).expect("archived schema 1");
    assert_eq!(report.bundle_schema, 1);
    assert_eq!(report.frames.frame_count, 0);

    // Schema 1 with Frame fields, or schema 2 without them, is malformed.
    let mut json: Value = serde_json::from_slice(&v1).unwrap();
    json["manifest"]["frame_count"] = 0.into();
    assert_eq!(
        verify(&serde_json::to_vec(&json).unwrap()),
        Err(BundleError::Malformed)
    );
    let mut json: Value = serde_json::from_slice(&bundle_bytes(&fix, 7)).unwrap();
    json["manifest"]
        .as_object_mut()
        .unwrap()
        .remove("expired_count");
    assert_eq!(
        verify(&serde_json::to_vec(&json).unwrap()),
        Err(BundleError::Malformed)
    );
}

#[test]
fn schema_1_requires_every_sealed_frame_digest_to_be_empty() {
    let fix = build_framed(&[(7, 2)], 1);
    assert!(matches!(
        chain_error(verify(&schema_1(&fix))),
        ChainError::PayloadHashMismatch {
            part: PayloadPart::Frames,
            ..
        }
    ));
}

#[test]
fn a_pinned_predecessor_cannot_sign_for_the_tip() {
    let fix = build(&[(7, 2), (9, 2)]);
    let mut bundle = bundle_with(&fix, 9, Vec::new(), T0);
    let old = key(7);
    let body = &mut bundle.manifest.body;
    body.public_key = old.verifying_key().to_hex();
    body.key_id = old.key_id();
    bundle.manifest.signature =
        traction_core::sign_manifest(&old, &serde_json::to_value(body).unwrap()).unwrap();
    for trusted_keys in [None, Some(fix.keys.clone())] {
        let policy = BundlePolicy {
            trusted_keys,
            ..BundlePolicy::default()
        };
        assert!(matches!(
            verify_bundle(&bundle.to_canonical_bytes(), &policy),
            Err(BundleError::Chain(ChainError::ManifestChainsMismatch))
        ));
    }
}

#[test]
fn the_salt_file_has_a_fixed_length() {
    let (fix, bundle) = framed();
    let mut files = files_of(&fix, &bundle);
    let (_, webp, salt) = &mut files[0];
    webp.push(salt.remove(0));
    assert_eq!(
        frame_error(verify(&write_archive(&bundle.to_canonical_bytes(), &files))).0,
        "frame_hash_mismatch"
    );
}

#[test]
fn an_exported_frame_predating_genesis_fails_verification() {
    let (fix, mut bundle) = framed();
    let mut extra = bundle.frames[0].clone();
    extra.record.captured_at_ms = T0 - 1;
    extra.record.frame_id = format!("{}-00", T0 - 1);
    bundle.frames.push(extra);
    bundle
        .frames
        .sort_by(|a, b| a.record.frame_id.cmp(&b.record.frame_id));
    let body = &mut bundle.manifest.body;
    body.frame_count = Some(bundle.frames.len());
    body.frames_digest = Some(traction_core::frames_digest(&bundle.frames));
    bundle.manifest.signature =
        traction_core::sign_manifest(&key(7), &serde_json::to_value(body).unwrap()).unwrap();
    assert!(matches!(
        chain_error(verify(&archive(&fix, &bundle))),
        ChainError::UnanchoredRow { .. }
    ));
}

#[test]
fn a_framed_archive_verifies_and_reports_from_the_entries() {
    let fix = build_framed(&[(7, 5)], 2);
    let bundle = bundle_with(
        &fix,
        7,
        entries(
            &fix,
            &[(2, RedactionReason::User), (6, RedactionReason::User)],
        ),
        42,
    );
    let report = verify(&archive(&fix, &bundle)).expect("verifies");
    assert!(report.frame_files_checked);
    assert_eq!(bundle.frames.len(), 10);
    assert_eq!(
        bundle
            .frames
            .iter()
            .filter(|f| f.reason == Some(RedactionReason::OutOfScope))
            .count(),
        6
    );
    assert_eq!(report.frames.frame_count, 4);
    assert_eq!(report.frames.redacted_user, 2);
    assert_eq!(report.frames.redacted_user_pct(), 50.0);
    assert_eq!(report.frames.expired_pct(), 0.0);
    assert_eq!(bundle.manifest.body.redacted_count, Some(2));

    // The bare JSON of the same bundle checks records but not files.
    let report = verify(&bundle.to_canonical_bytes()).expect("json verifies");
    assert!(!report.frame_files_checked);
}

#[test]
fn an_expired_claim_counts_only_once_the_frame_is_old_enough() {
    let fix = build_framed(&[(7, 4)], 1);
    let redact = [(1, RedactionReason::Expired), (3, RedactionReason::Expired)];
    let captured = fix.rows.frames.as_ref().unwrap()[1].captured_at_ms;
    // Exported 45 days after Frame 1: Frame 1 may have expired, Frame 3
    // (four minutes younger) may not.
    let bundle = bundle_with(
        &fix,
        7,
        entries(&fix, &redact),
        captured + VAULT_RETENTION_MS,
    );
    let bytes = archive(&fix, &bundle);
    let policy = |at| BundlePolicy {
        verified_at_ms: Some(at),
        ..BundlePolicy::default()
    };
    assert_eq!(
        verify_bundle(&bytes, &policy(captured))
            .unwrap()
            .frames
            .expired,
        0
    );
    let report = verify_bundle(&bytes, &policy(captured + VAULT_RETENTION_MS)).unwrap();
    assert_eq!(report.frames.expired, 1);
    assert_eq!(report.frames.redacted_user, 1);
    assert_eq!(report.frames.expired_claims_too_young, 1);
    assert_eq!(
        bundle.manifest.body.expired_count,
        Some(2),
        "the manifest says what the daemon claimed"
    );
}

// ---- red-team rows (spec S3) -------------------------------------------

/// Rebuilds the archive from a `bundle.json` value and a file list.
fn repack(json: &Value, files: &[(String, Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    write_archive(&traction_core::canonical_json(json).unwrap(), files)
}

fn frame_error(result: Result<traction_core::BundleReport, BundleError>) -> (String, String) {
    let err = result.expect_err("must fail");
    (
        err.code().to_owned(),
        err.frame_id().unwrap_or("-").to_owned(),
    )
}

#[test]
fn swapping_two_frames_files_is_a_hash_mismatch() {
    let (fix, bundle) = framed();
    let mut files = files_of(&fix, &bundle);
    let (a, b) = (files[0].clone(), files[1].clone());
    files[0] = (a.0.clone(), b.1, b.2);
    files[1] = (b.0, a.1, a.2);
    let bytes = write_archive(&bundle.to_canonical_bytes(), &files);
    assert_eq!(
        frame_error(verify(&bytes)),
        ("frame_hash_mismatch".into(), a.0)
    );
}

#[test]
fn a_flipped_byte_in_a_webp_or_a_salt_is_a_hash_mismatch() {
    let (fix, bundle) = framed();
    for target in [1usize, 2] {
        let mut files = files_of(&fix, &bundle);
        let file = if target == 1 {
            &mut files[3].1
        } else {
            &mut files[3].2
        };
        file[5] ^= 0x01;
        let bytes = write_archive(&bundle.to_canonical_bytes(), &files);
        assert_eq!(
            frame_error(verify(&bytes)),
            ("frame_hash_mismatch".into(), files[3].0.clone())
        );
    }
}

#[test]
fn files_deleted_after_export_are_missing() {
    let (fix, bundle) = framed();
    let mut files = files_of(&fix, &bundle);
    let gone = files.remove(2).0;
    let bytes = write_archive(&bundle.to_canonical_bytes(), &files);
    assert_eq!(frame_error(verify(&bytes)), ("frame_missing".into(), gone));

    // Only one of the two files left is still missing.
    let raw = {
        let full = files_of(&fix, &bundle);
        let json = bundle.to_canonical_bytes();
        let mut list = vec![ArchiveFile {
            name: "bundle.json".into(),
            bytes: &json,
        }];
        for (id, webp, salt) in &full {
            list.push(ArchiveFile {
                name: format!("frames/{id}.webp"),
                bytes: webp,
            });
            if id != &full[0].0 {
                list.push(ArchiveFile {
                    name: format!("frames/{id}.salt"),
                    bytes: salt,
                });
            }
        }
        tar(&list)
    };
    assert_eq!(frame_error(verify(&compress(&raw))).0, "frame_missing");
}

#[test]
fn stripping_files_and_flipping_the_entry_breaks_the_manifest() {
    let (fix, bundle) = framed();
    let mut json: Value = serde_json::from_slice(&bundle.to_canonical_bytes()).unwrap();
    json["frames"][2]["redacted"] = true.into();
    json["frames"][2]["reason"] = "user".into();
    let mut files = files_of(&fix, &bundle);
    files.remove(2);
    assert_eq!(
        verify(&repack(&json, &files)),
        Err(BundleError::ManifestFramesMismatch)
    );

    // Re-signing the edited manifest with another key: its signature no
    // longer verifies under the device key it names.
    let mut fixed = bundle.clone();
    fixed.frames[2].redacted = true;
    fixed.frames[2].reason = Some(RedactionReason::User);
    let mut body = fixed.manifest.body.clone();
    body.frames_digest = Some(traction_core::frames_digest(&fixed.frames));
    body.redacted_count = Some(1);
    fixed.manifest.signature =
        traction_core::sign_manifest(&key(99), &serde_json::to_value(&body).unwrap()).unwrap();
    fixed.manifest.body = body;
    let err = chain_error(verify(&write_archive(&fixed.to_canonical_bytes(), &files)));
    assert_eq!(err, ChainError::ManifestSignatureInvalid);
}

#[test]
fn a_dropped_entry_breaks_the_manifest() {
    let (fix, bundle) = framed();
    let mut json: Value = serde_json::from_slice(&bundle.to_canonical_bytes()).unwrap();
    json["frames"].as_array_mut().unwrap().remove(3);
    let mut files = files_of(&fix, &bundle);
    files.remove(3);
    assert_eq!(
        verify(&repack(&json, &files)),
        Err(BundleError::ManifestFramesMismatch)
    );
}

#[test]
fn a_record_removed_from_a_window_fails_that_links_frame_digest() {
    // The device signs an export whose records lack one Frame (a tampered
    // local table): the manifest matches, the sealed `frame_digest` does not.
    let fix = build_framed(&[(7, 4)], 2);
    let mut list = entries(&fix, &[]);
    list.remove(5);
    let bundle = bundle_with(&fix, 7, list, 42);
    let err = chain_error(verify(&archive(&fix, &bundle)));
    assert_eq!(
        err,
        ChainError::PayloadHashMismatch {
            seq: 2,
            part: PayloadPart::Frames
        }
    );
}

#[test]
fn an_extra_file_is_unexpected() {
    let (fix, bundle) = framed();
    let mut files = files_of(&fix, &bundle);
    let (extra, webp, salt) = frame_of_window(9, 0);
    files.push((extra.frame_id.clone(), webp, salt));
    assert_eq!(
        frame_error(verify(&write_archive(&bundle.to_canonical_bytes(), &files))),
        ("frame_unexpected".into(), extra.frame_id)
    );

    // A redacted entry whose files still ship is unexpected too.
    let redacted = bundle_with(&fix, 7, entries(&fix, &[(2, RedactionReason::User)]), 42);
    let leaky = write_archive(&redacted.to_canonical_bytes(), &files_of(&fix, &bundle));
    assert_eq!(frame_error(verify(&leaky)).0, "frame_unexpected");
}

#[test]
fn bombs_traversal_and_links_are_malformed() {
    let (fix, bundle) = framed();
    let json = bundle.to_canonical_bytes();

    // A zstd bomb: decompresses past the cap from a few KB.
    let limits = ArchiveLimits::for_blob_max(1024 * 1024);
    let policy = BundlePolicy {
        limits,
        ..BundlePolicy::default()
    };
    let bomb = compress(&vec![0u8; 5 * 1024 * 1024]);
    assert!(bomb.len() < 64 * 1024, "{}", bomb.len());
    assert_eq!(verify_bundle(&bomb, &policy), Err(BundleError::Malformed));

    let with_extra = |extra: [u8; 512]| {
        let mut raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: &json,
        }]);
        raw.truncate(raw.len() - 1024);
        raw.extend_from_slice(&extra);
        raw.resize(raw.len() + 1024, 0);
        compress(&raw)
    };
    let id = &fix.frame_files[0].0;
    for extra in [
        header(&format!("../frames/{id}.webp"), 0, b'0', ""),
        header(&format!("frames/../{id}.webp"), 0, b'0', ""),
        header(&format!("frames/{id}.webp"), 0, b'2', "/etc/passwd"),
        header(&format!("frames/{id}.webp"), 0, b'1', "bundle.json"),
    ] {
        assert_eq!(verify(&with_extra(extra)), Err(BundleError::Malformed));
    }
}

/// `frames_digest` over a fixed entry list (format vector; cross-checked
/// against Python `hashlib` and `json.dumps(sort_keys=True,
/// separators=(",", ":"))` when committed).
#[test]
fn frames_digest_vector() {
    let (record, _, _) = frame_of_window(0, 0);
    let frames = vec![
        FrameEntry {
            record: record.clone(),
            redacted: false,
            reason: None,
        },
        FrameEntry {
            record: frame_of_window(0, 1).0,
            redacted: true,
            reason: Some(RedactionReason::Expired),
        },
    ];
    let canonical = String::from_utf8(
        traction_core::canonical_json(&serde_json::to_value(&frames).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(canonical.starts_with(r#"[{"reason":null,"record":{"captured_at_ms":"#));
    assert_eq!(traction_core::frames_digest(&frames), FRAMES_DIGEST_VECTOR);
}

const FRAMES_DIGEST_VECTOR: &str =
    "de1a9d14e52edd02512bf28fdf6a29c557403775e910f0eeb08eb908e3c05507";
