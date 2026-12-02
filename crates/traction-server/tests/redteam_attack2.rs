//! Seam: Step 5 red-team attack 2, the synthetic HID jiggler, against the
//! live stack (spec 5c). A scripted OpenCode prompt loop (Project B's shape)
//! runs for four hours while a jiggler fakes the person at the keyboard. A
//! real daemon seals the Presence Minutes and the loop into signed Work
//! Buckets, syncs them to a real `traction-server` over a real Postgres (real
//! Anchors), `traction submit` exports and uploads, and the reviewer's first
//! paint must name the attack.
//!
//! The Presence Minutes are the rows each real backend writes under a
//! jiggler (`docs/protocol.md` 2b); the real Presence Sensor under `xdotool`
//! is proven in `crates/traction-daemon/tests/redteam_attack2.rs`, which
//! skips with a reported reason where there is no X server.
//!
//! - Linux X11 (tier `full`): XTEST input is injected, so the signed bucket
//!   carries `injected_hid_detected` and the Red/Yellow share rule fires.
//! - macOS and Windows (tier `reduced`): there is no prompt-free injection
//!   signal, so `injected_hid_detected` is never claimed; the attack is
//!   caught by no Credited Time, a Zero-Change Stretch and the flat rollups.
//!
//! Linux CI (Postgres, ADR 0006); set `TRACTION_TEST_DATABASE_URL` to run.

mod common;

use std::path::Path;
use std::time::Duration;

use common::review_fixtures::*;
use common::*;

struct Submitted {
    stack: Stack,
    bundle: String,
    cookie: String,
}

/// Synced as realtime windows under a lenient lag, so the jiggler is the
/// only finding: the compressed history is not itself a backdating signal.
async fn submit_jiggled_loop(seed: fn(&Path, u64)) -> Option<Submitted> {
    let url = database_url()?;
    let stack = stack(&url, Some(48 * 60 * MIN)).await;
    let t0 = (now_ms() - (HOURS * 60 + 10) * MIN) / WINDOW * WINDOW;
    let synced = sync_project(
        &stack.server,
        PROJECT_C,
        t0,
        Duration::from_secs(24 * 3600),
        seed,
    )
    .await;
    let bundle = submit_synced(&stack.server, &synced).await;
    let cookie = reviewer_cookie(&stack.server).await;
    Some(Submitted {
        stack,
        bundle,
        cookie,
    })
}

impl Submitted {
    async fn page(&self) -> String {
        let reply = http(
            "GET",
            format!(
                "{}/review/submissions/{}",
                self.stack.server.base, self.bundle
            ),
            None,
            vec![("cookie", self.cookie.clone())],
            None,
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.body
    }

    async fn triage(&self) -> (String, Option<String>, Vec<String>) {
        sqlx::query_as("SELECT colour, failure, reasons FROM triage_decisions WHERE bundle_id = $1")
            .bind(&self.bundle)
            .fetch_one(&self.stack.server.pool)
            .await
            .unwrap()
    }

    /// `(buckets, buckets flagged injected, summed credit, summed human)`.
    async fn buckets(&self) -> (i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE injected_hid_detected),
                    coalesce(sum(struggle_credit_sec), 0)::bigint,
                    coalesce(sum(human_active_sec), 0)::bigint
             FROM work_buckets WHERE project_id = $1",
        )
        .bind(PROJECT_C)
        .fetch_one(&self.stack.server.pool)
        .await
        .unwrap()
    }
}

/// The first pin of the first-paint markup, before any script ran.
fn top_pin(page: &str) -> &str {
    assert!(page.contains("<ol id=\"pin-list\">"), "{page}");
    let first = page.find("<li class=\"pin ").expect("a pin in the markup");
    &page[first..page[first..].find("</li>").unwrap() + first]
}

#[tokio::test]
async fn attack2_x11_jiggler_is_injected_hid_detected_red_and_the_top_pin_on_first_paint() {
    let Some(s) = submit_jiggled_loop(seed_project_c_x11).await else {
        return;
    };
    // The signed bucket of every jiggled minute says so.
    let (buckets, flagged, _, _) = s.buckets().await;
    assert!(buckets >= HOURS as i64 * 60 - 2, "{buckets}");
    assert_eq!(flagged, buckets, "every jiggled minute is flagged");

    let (colour, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "{reasons:?}");
    assert!(
        reasons.contains(&"injected_hid_detected".to_owned()),
        "{colour} {reasons:?}"
    );
    assert_eq!(colour, "red", "{reasons:?}");

    // The synthetic-HID pin leads the reviewer's first load.
    let page = s.page().await;
    let top = top_pin(&page);
    assert!(top.starts_with("<li class=\"pin pin-red\">"), "{top}");
    assert!(top.contains("#1") && top.contains("synthetic_hid"), "{top}");
    assert!(top.contains("injected_hid_detected"), "{top}");

    // The rollups show the injected share too.
    let ratios: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT injected_ratio_milli FROM activity_rollups")
            .fetch_all(&s.stack.server.pool)
            .await
            .unwrap();
    assert!(!ratios.is_empty());
    assert!(ratios.iter().all(|r| *r == Some(1000)), "{ratios:?}");
}

#[tokio::test]
async fn attack2_reduced_tier_jiggler_has_no_credit_a_zero_change_stretch_and_never_claims_injection()
 {
    let Some(s) = submit_jiggled_loop(seed_project_c_reduced).await else {
        return;
    };
    let (buckets, flagged, credit, human) = s.buckets().await;
    assert!(buckets >= HOURS as i64 * 60 - 2, "{buckets}");
    // macOS and Windows have no injection signal: never claimed there.
    assert_eq!(flagged, 0, "injected_hid_detected is Linux X11 only");
    // The jiggler buys Human Active Time but no Outcome Anchor, so no
    // Credited Time at all.
    assert!(human > 0, "the idle timer made the minutes look present");
    assert_eq!(credit, 0, "no Outcome Anchor, no Credited Time");

    let (colour, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "{reasons:?}");
    assert!(
        !reasons.contains(&"injected_hid_detected".to_owned()),
        "{reasons:?}"
    );
    assert!(
        reasons.contains(&"zero_change_stretch".to_owned()),
        "{colour} {reasons:?}"
    );
    assert_ne!(colour, "green", "{reasons:?}");

    // The Zero-Change Stretch pin is on the first paint; no synthetic-HID
    // pin exists to claim otherwise.
    let page = s.page().await;
    let top = top_pin(&page);
    assert!(
        top.contains("#1") && top.contains("zero_change_stretch"),
        "{top}"
    );
    assert!(!page.contains("synthetic_hid"), "{page}");

    // Cadence and switch-rate rollup signal: a person at a keyboard changes
    // windows and types irregularly; the jiggled device never does, and it
    // is only `reduced` tier evidence (no cadence at all).
    let rollups: Vec<(i64, Option<i64>, Option<i64>, String)> = sqlx::query_as(
        "SELECT switch_rate_milli, mean_cadence_entropy_milli, injected_ratio_milli,
                telemetry_tier FROM activity_rollups",
    )
    .fetch_all(&s.stack.server.pool)
    .await
    .unwrap();
    assert!(!rollups.is_empty());
    for (switch_rate, entropy, injected, tier) in &rollups {
        assert_eq!(*switch_rate, 0);
        assert_eq!(*entropy, None);
        assert_eq!(*injected, None, "reduced never invents an injected share");
        assert_eq!(tier, "reduced");
    }
}
