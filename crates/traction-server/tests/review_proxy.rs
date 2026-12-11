//! Seam: the automated proxy for Exit Gate 2 (spec 5b-5). Two seeded
//! multi-hour Projects built through the real daemon, real signing and real
//! Anchors into a real server (Linux CI, ADR 0006). With no interaction and
//! no script, the scripted loop's top-ranked Anomaly Pin is in the
//! server-rendered first-paint markup, and the real-struggle Project shows no
//! red pin. The human timing is `docs/walkthrough-step-5.md`.

mod common;

use common::review_fixtures::*;
use common::*;

async fn page(f: &ReviewFixtures, bundle: &str) -> String {
    let reply = http(
        "GET",
        format!("{}/review/submissions/{bundle}", f.server.base),
        None,
        vec![("cookie", f.cookie.clone())],
        None,
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.body
}

#[tokio::test]
async fn the_scripted_loops_top_pin_is_on_first_paint_and_real_struggle_has_no_red_pin() {
    let Some(url) = database_url() else { return };
    let started = std::time::Instant::now();
    let f = build(&url).await;
    eprintln!("fixture build: {:?}", started.elapsed());

    let b = page(&f, &f.bundle_b).await;
    let a = page(&f, &f.bundle_a).await;

    // B: the pins are in the markup itself (no script ran), and the one
    // marked #1 is the stored ranking's top pin.
    let stored: serde_json::Value =
        sqlx::query_scalar("SELECT pins FROM submission_audits WHERE bundle_id = $1")
            .bind(&f.bundle_b)
            .fetch_one(&f.server.pool)
            .await
            .unwrap();
    let ranked = traction_server::flamegraph::ranked_pins(&stored);
    assert!(ranked.len() >= 2, "{stored}");
    let top_kind = serde_json::to_value(ranked[0].kind).unwrap();
    let top_kind = top_kind.as_str().unwrap();
    assert_eq!(top_kind, "impossible_offline_cloud_session");
    assert_rendered_pin(&b, 1, top_kind, top_kind, "yellow");
    let stretch_rank = ranked
        .iter()
        .position(|pin| pin.kind == traction_core::PinKind::ZeroChangeStretch)
        .expect("the long stretch is pinned too")
        + 1;
    assert_rendered_pin(
        &b,
        stretch_rank,
        "zero_change_stretch",
        "zero_change_stretch",
        "yellow",
    );

    // A: no red pin and none of the scripted loop's pins.
    assert!(!a.contains("pin-red"), "{a}");
    for kind in ["zero_change_stretch", "impossible_offline_cloud_session"] {
        assert!(!a.contains(kind), "{kind} in A: {a}");
    }

    // Value-free: no path, Project name or username in either page.
    for text in [&a, &b] {
        for secret in ["/home/u", "payments-api", "feature-factory"] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
    eprintln!("proxy test total: {:?}", started.elapsed());
}
