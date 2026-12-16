//! First-paint checks for the two curated four-hour Projects. The ignored
//! launcher serves the same submissions for the human walkthrough in
//! docs/walkthrough-step-5.md.

mod common;

use common::review_fixtures::*;
use common::*;

async fn page(server: &TestServer, cookie: &str, bundle: &str) -> String {
    let reply = http(
        "GET",
        format!("{}/review/submissions/{bundle}", server.base),
        None,
        vec![("cookie", cookie.into())],
        None,
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.body
}

#[tokio::test]
async fn both_walkthrough_submissions_explain_their_ranked_findings_on_first_paint() {
    let Some(url) = database_url() else { return };
    let f = build(&url, None).await;
    let server = &f.stack.server;
    let cookie = reviewer_cookie(server).await;
    let b = page(server, &cookie, &f.bundle_b).await;
    let a = page(server, &cookie, &f.bundle_a).await;

    assert!(b.contains("<strong>4 findings</strong>"), "{b}");
    assert!(a.contains("<strong>1 finding</strong>"), "{a}");
    for (html, bundle, expected_codes) in [
        (
            &b,
            &f.bundle_b,
            &["impossible_offline_cloud_session", "zero_change_stretch"][..],
        ),
        (&a, &f.bundle_a, &["self_built"][..]),
    ] {
        assert!(html.contains("<strong class=\"colour colour-yellow\">yellow</strong>"));
        let stored: serde_json::Value =
            sqlx::query_scalar("SELECT pins FROM submission_audits WHERE bundle_id = $1")
                .bind(bundle)
                .fetch_one(&server.pool)
                .await
                .unwrap();
        let ranked = traction_server::flamegraph::ranked_pins(&stored);
        // The buffering reason is displayed after the stored pins on B.
        let buffered = usize::from(bundle == &f.bundle_b);
        assert_eq!(
            html.matches("<li class=\"pin ").count(),
            ranked.len() + buffered
        );
        for (i, pin) in ranked.iter().enumerate() {
            let item = rendered_pin(html, i + 1);
            if let Some(code) = expected_codes.get(i) {
                assert_eq!(&pin.reason_code, code);
            }
            let severity = serde_json::to_value(pin.severity).unwrap();
            let kind = serde_json::to_value(pin.kind).unwrap();
            assert_rendered_pin(
                html,
                i + 1,
                kind.as_str().unwrap(),
                &pin.reason_code,
                severity.as_str().unwrap(),
            );
            assert!(item.contains(&format!("data-start-ms=\"{}\"", pin.start_ms)));
            assert!(item.contains(&format!("data-end-ms=\"{}\"", pin.end_ms)));
            assert!(item.contains(&format!("Duration {} min", pin.minutes)));
        }
    }

    assert_rendered_pin(&b, 4, "engine_reason", "offline_buffered", "info");
    let buffered = rendered_pin(&b, 4);
    assert!(buffered.contains("Activity synced later"), "{buffered}");
    assert!(
        buffered.contains("Severity Informational · Duration 120 min"),
        "{buffered}"
    );
    assert!(
        buffered.contains("Manual work and local AI can legitimately happen offline."),
        "{buffered}"
    );

    for (html, rank, title, description) in [
        (
            &b,
            1,
            "Cloud AI time marked offline",
            "which the server marked as offline",
        ),
        (
            &b,
            2,
            "Activity without file changes",
            "without any recorded file changes or commits",
        ),
        (
            &a,
            1,
            "Build signature unavailable",
            "could not verify a CI build signature",
        ),
    ] {
        let (button, details) = rendered_pin(html, rank).split_once("</button>").unwrap();
        assert!(
            button.contains(title) && button.contains(description),
            "{button}"
        );
        assert!(button.contains("Severity Yellow"), "{button}");
        assert!(details.starts_with("<details "), "{details}");
        assert!(!button.contains("<code"), "{button}");
    }

    // Value-free: no path, Project name or username in either page.
    for text in [&a, &b] {
        for secret in ["/home/u", "payments-api", "feature-factory"] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
}

#[tokio::test]
#[ignore = "interactive facilitator launcher for the timed human walkthrough"]
async fn serve_timed_walkthrough() {
    let url = database_url().expect("set TRACTION_TEST_DATABASE_URL");
    let f = build(&url, None).await;
    let origin = &f.stack.server.base;
    let mut projects = [("A", &f.bundle_a), ("B", &f.bundle_b)];
    if traction_server::token::random_hex(1).as_bytes()[0] >= b'8' {
        projects.swap(0, 1);
    }
    println!("Facilitator only. Sign in at {origin}/auth/review");
    for (index, (project, bundle)) in projects.into_iter().enumerate() {
        println!(
            "URL {} (Project {project}): {origin}/review/submissions/{bundle}",
            index + 1
        );
    }
    println!("Press Enter after the walkthrough to stop the fixture server.");
    tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()))
        .await
        .unwrap()
        .unwrap();
}
