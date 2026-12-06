//! `traction-rules/2`: the signed `WorkBucket` carries `file_mutations` and
//! `agent_cloud_sec`; sealed `traction-rules/1` rows keep verifying, byte
//! for byte, under the ID they were sealed with.

mod chain_fixture;

use chain_fixture::*;
use proptest::prelude::*;
use traction_core::sync::{IngestError, validate_work_bucket};
use traction_core::{
    ChainError, KeyedChain, PayloadPart, TRACTION_RULES_2, VerifyPolicy, WorkBucket,
    canonical_json, verify_chains,
};

fn canon(b: &WorkBucket) -> Vec<u8> {
    canonical_json(&serde_json::to_value(b).unwrap()).unwrap()
}

fn verify(fix: &Fixture) -> Result<traction_core::ChainReport, ChainError> {
    let chains: Vec<KeyedChain> = fix
        .chains
        .iter()
        .zip(&fix.keys)
        .map(|(links, key)| KeyedChain {
            key: key.clone(),
            links: links.clone(),
        })
        .collect();
    verify_chains(&chains, &fix.rows, &VerifyPolicy::default())
}

fn code(b: &WorkBucket) -> Option<&'static str> {
    validate_work_bucket(b).err().map(|e| e.code())
}

fn aligned_bucket(rules2: bool) -> WorkBucket {
    let mut b = bucket_under(rules2, &format!("dir:{}", "a".repeat(64)), T0, 2);
    b.agent_compute_sec = 40;
    b.idle_autonomous_sec = 2;
    b.human_active_sec = 20;
    b.struggle_credit_sec = 18;
    if rules2 {
        b.agent_cloud_sec = Some(20);
    }
    b
}

#[test]
fn a_rules1_bucket_serializes_without_the_new_fields() {
    let json = String::from_utf8(canon(&bucket(ALPHA, T0, 1))).unwrap();
    assert!(!json.contains("file_mutations"), "{json}");
    assert!(!json.contains("agent_cloud_sec"), "{json}");
    let json = String::from_utf8(canon(&bucket_under(true, ALPHA, T0, 1))).unwrap();
    assert!(json.contains("\"file_mutations\":4"), "{json}");
    assert!(json.contains("\"agent_cloud_sec\":"), "{json}");
}

#[test]
fn a_rules1_row_read_with_the_fields_absent_is_no_evidence() {
    let b = bucket(ALPHA, T0, 1);
    let back: WorkBucket = serde_json::from_slice(&canon(&b)).unwrap();
    assert_eq!(back.file_mutations, None);
    assert_eq!(back.agent_cloud_sec, None);
    assert_eq!(back, b);
}

#[test]
fn an_unknown_field_is_still_refused() {
    let mut v = serde_json::to_value(bucket(ALPHA, T0, 1)).unwrap();
    v["file_mutation"] = 1.into();
    assert!(serde_json::from_value::<WorkBucket>(v).is_err());
}

#[test]
fn a_rules2_chain_verifies() {
    let fix = build_mixed(&[(7, 4)], 0);
    assert!(verify(&fix).is_ok());
    assert!(
        fix.rows
            .work_buckets
            .iter()
            .all(|b| b.ruleset_id == TRACTION_RULES_2.ruleset_id && b.file_mutations.is_some())
    );
}

#[test]
fn a_mixed_chain_verifies_rules1_rows_then_rules2_rows() {
    let fix = build_mixed(&[(7, 5)], 2);
    let ids: std::collections::BTreeSet<&str> = fix
        .rows
        .work_buckets
        .iter()
        .map(|b| b.ruleset_id.as_str())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(verify(&fix).is_ok());
    // Across two chains too: the second chain is wholly rules/2.
    let fix = build_mixed(&[(1, 2), (2, 2)], 2);
    assert!(verify(&fix).is_ok());
}

#[test]
fn tampering_a_rules2_field_fails_with_a_row_digest_mismatch() {
    for field in ["file_mutations", "agent_cloud_sec", "both"] {
        let mut fix = build_mixed(&[(7, 4)], 0);
        let row = &mut fix.rows.work_buckets[0];
        if field != "agent_cloud_sec" {
            *row.file_mutations.as_mut().unwrap() += 1;
        }
        if field != "file_mutations" {
            *row.agent_cloud_sec.as_mut().unwrap() += 1;
        }
        let err = verify(&fix).unwrap_err();
        assert_eq!(err.code(), "payload_hash_mismatch", "{field}");
        assert!(matches!(
            err,
            ChainError::PayloadHashMismatch {
                part: PayloadPart::Project(_),
                ..
            }
        ));
    }
}

#[test]
fn stripping_a_rules2_field_fails_verification() {
    let mut fix = build_mixed(&[(7, 4)], 0);
    fix.rows.work_buckets[1].file_mutations = None;
    assert_eq!(verify(&fix).unwrap_err().code(), "payload_hash_mismatch");
}

#[test]
fn a_rules2_field_smuggled_onto_a_rules1_row_is_refused() {
    // The chain rejects it (the row digest no longer matches) ...
    let mut fix = build_mixed(&[(7, 4)], u64::MAX);
    fix.rows.work_buckets[0].file_mutations = Some(5);
    assert_eq!(verify(&fix).unwrap_err().code(), "payload_hash_mismatch");
    // ... and ingest validation names it.
    let mut b = aligned_bucket(false);
    assert_eq!(code(&b), None);
    b.file_mutations = Some(1);
    assert_eq!(code(&b), Some("evidence_not_carried"));
    let mut b = aligned_bucket(false);
    b.agent_cloud_sec = Some(0);
    assert_eq!(code(&b), Some("evidence_not_carried"));
}

#[test]
fn rules2_validation_enforces_presence_and_bounds() {
    assert_eq!(code(&aligned_bucket(true)), None);
    let mut b = aligned_bucket(true);
    b.agent_cloud_sec = Some(b.agent_compute_sec);
    assert_eq!(code(&b), None, "cloud may equal agent compute");
    b.agent_cloud_sec = Some(b.agent_compute_sec + 1);
    assert_eq!(code(&b), Some("cloud_over_agent_compute"));
    let mut b = aligned_bucket(true);
    b.file_mutations = Some(TRACTION_RULES_2.file_mutations_per_minute_max);
    assert_eq!(code(&b), None);
    b.file_mutations = Some(TRACTION_RULES_2.file_mutations_per_minute_max + 1);
    assert_eq!(code(&b), Some("file_mutations_over_minute"));
    let mut b = aligned_bucket(true);
    b.file_mutations = None;
    assert_eq!(code(&b), Some("evidence_missing"));
    let mut b = aligned_bucket(true);
    b.agent_cloud_sec = None;
    assert_eq!(code(&b), Some("evidence_missing"));
    let mut b = aligned_bucket(true);
    b.ruleset_id = "traction-rules/3".into();
    assert_eq!(validate_work_bucket(&b), Err(IngestError::UnknownRuleset));
}

proptest! {
    #[test]
    fn both_fields_round_trip_and_canonicalize_stably(
        mutations in 0u32..=TRACTION_RULES_2.file_mutations_per_minute_max,
        cloud in 0u32..=60,
    ) {
        let mut b = aligned_bucket(true);
        b.agent_compute_sec = 60;
        b.file_mutations = Some(mutations);
        b.agent_cloud_sec = Some(cloud);
        prop_assert_eq!(code(&b), None);
        let bytes = canon(&b);
        let back: WorkBucket = serde_json::from_slice(&bytes).unwrap();
        prop_assert_eq!(&back, &b);
        prop_assert_eq!(canon(&back), bytes);
    }
}
