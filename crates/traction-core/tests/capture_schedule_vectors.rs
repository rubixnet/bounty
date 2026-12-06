//! Published vectors for the Capture Nonce schedule (Step 3b S2, choice E).
//! Cross-checked against an independent implementation (Python `hmac` +
//! `hashlib`): a change here is a format break, because the server recomputes
//! the daemon's scheduled times from the same nonce.

use traction_core::{
    CAPTURE_NONCE_LEN, CaptureNonce, CaptureNonceError, first_slot_after, jitter_interval_ms,
    next_slot, schedule_interval_ms, slot_on_schedule, slots_between,
};

const T0: u64 = 1_800_000_120_000;

fn key_ascending() -> [u8; CAPTURE_NONCE_LEN] {
    std::array::from_fn(|i| i as u8)
}

#[test]
fn the_schedule_matches_the_published_vectors() {
    let vectors: [([u8; 32], [u64; 5]); 3] = [
        (
            key_ascending(),
            [
                1_800_000_120_000,
                1_800_000_206_302,
                1_800_000_289_546,
                1_800_000_367_414,
                1_800_000_445_873,
            ],
        ),
        (
            [0; 32],
            [
                1_800_000_120_000,
                1_800_000_203_615,
                1_800_000_268_177,
                1_800_000_345_536,
                1_800_000_424_334,
            ],
        ),
        (
            [0xff; 32],
            [
                1_800_000_120_000,
                1_800_000_197_143,
                1_800_000_276_348,
                1_800_000_359_463,
                1_800_000_430_815,
            ],
        ),
    ];
    for (key, expected) in vectors {
        let mut t = T0;
        for want in expected {
            assert_eq!(t, want);
            t = next_slot(&key, t);
        }
        assert_eq!(
            slots_between(&key, T0, T0, expected[4]),
            expected,
            "slots_between walks the same schedule"
        );
        assert!(slot_on_schedule(&key, T0, expected[3]));
        assert!(!slot_on_schedule(&key, T0, expected[3] + 1));
        assert!(!slot_on_schedule(&key, T0, expected[0] - 1));
    }
    assert_eq!(schedule_interval_ms(&key_ascending(), T0), 86_302);
}

#[test]
fn intervals_stay_in_range_and_t0_is_strictly_after_receipt() {
    let key = key_ascending();
    for t in (0..2_000).map(|i| i * 7_919) {
        assert!((60_000..=89_999).contains(&schedule_interval_ms(&key, t)));
    }
    assert_eq!(first_slot_after(0), 120_000);
    assert_eq!(first_slot_after(119_999), 120_000);
    assert_eq!(first_slot_after(120_000), 240_000, "strictly after");
    assert_eq!(first_slot_after(T0 - 1), T0);
}

#[test]
fn local_jitter_uses_the_same_reduction_over_raw_bytes() {
    let mut r = [0u8; 32];
    assert_eq!(jitter_interval_ms(&r), 60_000);
    r[..8].copy_from_slice(&29_999u64.to_be_bytes());
    assert_eq!(jitter_interval_ms(&r), 89_999);
    r[..8].copy_from_slice(&u64::MAX.to_be_bytes());
    assert_eq!(jitter_interval_ms(&r), 60_000 + u64::MAX % 30_000);
    r[..8].fill(0);
    r[8..].fill(0xff);
    assert_eq!(jitter_interval_ms(&r), 60_000, "only the first 8 bytes");
}

#[test]
fn a_nonce_is_32_lowercase_hex_bytes_and_never_prints_its_secret() {
    let key = key_ascending();
    let nonce = CaptureNonce {
        id: "cn-1".into(),
        nonce: CaptureNonce::hex(&key),
        issued_at_ms: 1,
    };
    assert_eq!(nonce.key(), Ok(key));
    assert!(!format!("{nonce:?}").contains(&nonce.nonce));
    for bad in [
        "",
        &"0".repeat(63),
        &"0".repeat(65),
        &"A".repeat(64),
        &"g".repeat(64),
    ] {
        let n = CaptureNonce {
            nonce: bad.to_owned(),
            ..nonce.clone()
        };
        assert_eq!(n.key(), Err(CaptureNonceError::Nonce), "{bad}");
    }
    for bad in ["", "a b", "a/b", &"x".repeat(65)] {
        let n = CaptureNonce {
            id: bad.to_owned(),
            ..nonce.clone()
        };
        assert_eq!(n.key(), Err(CaptureNonceError::Id), "{bad:?}");
    }
    let json = serde_json::to_string(&nonce).unwrap();
    assert!(serde_json::from_str::<CaptureNonce>(&json).is_ok());
    let extra = json.replace('}', ",\"x\":1}");
    assert!(serde_json::from_str::<CaptureNonce>(&extra).is_err());
}
