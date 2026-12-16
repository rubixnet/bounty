//! Seam: the real `traction-server` over a real Postgres 17 (Linux CI; set
//! `TRACTION_TEST_DATABASE_URL` to run locally). Pairing, the heartbeat,
//! idempotency and `409`, `future_window` / `window_too_old`, partitions,
//! rate limiting, revocation, re-pairing and the SSE live totals.

mod common;

use common::*;
use traction_core::sync::{
    AnchorStatus, ErrorBody, HeartbeatRequest, HeartbeatResponse, ItemKind, ItemRef, SyncMode,
    TimelineMark,
};
use traction_core::{CaptureNonce, HarnessId};
use traction_server::config::Config;
use traction_server::fanout::{LiveEvent, Totals};
use traction_server::token::{hash_secret, hex_encode};

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn recent_window() -> u64 {
    now_ms() / 120_000 * 120_000 - 4 * 120_000
}

fn error_code(reply: &Reply) -> String {
    serde_json::from_str::<ErrorBody>(&reply.body)
        .unwrap()
        .error
}

fn expected_items(request: &HeartbeatRequest) -> Vec<ItemRef> {
    request
        .work_buckets
        .iter()
        .map(|row| {
            (
                ItemKind::WorkBucket,
                row.minute_start_ms,
                Some(&row.project_id),
            )
        })
        .chain(
            request
                .activity_rollups
                .iter()
                .map(|row| (ItemKind::ActivityRollup, row.window_start_ms, None)),
        )
        .chain(request.timeline_marks.iter().map(|row| {
            (
                ItemKind::TimelineMark,
                row.minute_start_ms,
                Some(&row.project_id),
            )
        }))
        .map(|(kind, start_ms, project_id)| ItemRef {
            kind,
            start_ms,
            project_id: project_id.cloned(),
        })
        .collect()
}

async fn wait_for_locks(server: &TestServer, kind: &str, mode: &str, expected: i64) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE locktype = $1 AND mode = $2 AND NOT granted
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .bind(kind)
            .bind(mode)
            .fetch_one(&server.pool)
            .await
            .unwrap();
            if waiting >= expected {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("concurrent requests reached their database lock");
}

#[tokio::test]
async fn pairing_needs_an_explicit_csrf_checked_approval_and_delivers_the_token_once() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(1);
    let start_reply = post_json(
        format!("{}/v1/pairings", server.base),
        None,
        serde_json::json!({"public_key": key.verifying_key().to_hex(), "previous_key_id": null, "device_label": "lap"}).to_string(),
    )
    .await;
    let started: traction_core::sync::PairingStartResponse =
        serde_json::from_str(&start_reply.body).unwrap();
    let poll_body =
        serde_json::json!({"pair_code": started.pair_code, "poll_secret": started.poll_secret})
            .to_string();

    // A GET shows the page and approves nothing.
    let page = http("GET", started.login_url.clone(), None, vec![], None).await;
    assert!(page.body.contains("Approve device") && page.body.contains(&started.pair_code));
    let polled = post_json(
        format!("{}/v1/pairings/poll", server.base),
        None,
        poll_body.clone(),
    )
    .await;
    assert!(polled.body.contains("pending"), "{}", polled.body);

    // A POST without the cookie/field pair, or from a foreign origin, is refused.
    let form = |csrf: &str| {
        Some((
            format!("pair={}&csrf={csrf}", started.pair_code),
            "application/x-www-form-urlencoded",
        ))
    };
    let no_cookie = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![],
        form(&"a".repeat(64)),
    )
    .await;
    assert_eq!(no_cookie.status, 403);
    let csrf = "c".repeat(64);
    let mismatch = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![("cookie", format!("traction_csrf={}", "d".repeat(64)))],
        form(&csrf),
    )
    .await;
    assert_eq!(mismatch.status, 403);
    let foreign = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![
            ("cookie", format!("traction_csrf={csrf}")),
            ("origin", "http://evil.example".into()),
        ],
        form(&csrf),
    )
    .await;
    assert_eq!(foreign.status, 403);
    let still = post_json(
        format!("{}/v1/pairings/poll", server.base),
        None,
        poll_body.clone(),
    )
    .await;
    assert!(still.body.contains("pending"));

    // The real approval.
    let ok = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![("cookie", format!("traction_csrf={csrf}"))],
        form(&csrf),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.body);

    // The wrong poll secret never gets the token.
    let wrong = post_json(
        format!("{}/v1/pairings/poll", server.base),
        None,
        serde_json::json!({"pair_code": started.pair_code, "poll_secret": "0".repeat(64)})
            .to_string(),
    )
    .await;
    assert_eq!(wrong.status, 401);

    let first: traction_core::sync::PairingPollResponse = serde_json::from_str(
        &post_json(
            format!("{}/v1/pairings/poll", server.base),
            None,
            poll_body.clone(),
        )
        .await
        .body,
    )
    .unwrap();
    let token = first
        .device_token
        .expect("the token arrives on the first poll");
    let second: traction_core::sync::PairingPollResponse = serde_json::from_str(
        &post_json(format!("{}/v1/pairings/poll", server.base), None, poll_body)
            .await
            .body,
    )
    .unwrap();
    assert!(second.device_token.is_none(), "the token is delivered once");

    // Only the SHA-256 of the token is stored, and the key is pinned.
    let device_id = first.device_id.unwrap();
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM devices WHERE id = $1")
        .bind(&device_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(stored, hash_secret(&token).to_vec());
    assert_ne!(hex_encode(&stored), token);
    let pinned: String = sqlx::query_scalar("SELECT key_id FROM device_keys WHERE device_id = $1")
        .bind(&device_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(pinned, key.key_id().as_str());
}

#[tokio::test]
async fn a_heartbeat_stores_the_anchor_and_typed_rows_and_is_idempotent() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(2);
    let (token, device_id) = pair(&server, &key, None).await;
    let window = recent_window();
    let request = heartbeat(&key, 0, 'a', window, now_ms());

    let first = send_heartbeat(&server, &token, &request).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let response: HeartbeatResponse = serde_json::from_str(&first.body).unwrap();
    assert_eq!(response.anchor, AnchorStatus::Stored);
    assert_eq!(response.accepted.len(), 3);
    assert!(response.rejected.is_empty());

    let mut conn = server.pool.acquire().await.unwrap();
    let buckets = traction_server::store::fetch_buckets(&mut conn, &device_id)
        .await
        .unwrap();
    assert_eq!(buckets, request.work_buckets);
    let rollups = traction_server::store::fetch_rollups(&mut conn, &device_id)
        .await
        .unwrap();
    assert_eq!(rollups, request.activity_rollups);
    let project: String = sqlx::query_scalar("SELECT project_name FROM projects")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(project, "demo");

    // The same tip again: idempotent, no new rows, the Anchor unchanged.
    let again = send_heartbeat(&server, &token, &request).await;
    assert_eq!(again.status, 200);
    let again: HeartbeatResponse = serde_json::from_str(&again.body).unwrap();
    assert_eq!(again.anchor, AnchorStatus::Duplicate);
    assert_eq!(again.server_received_at_ms, response.server_received_at_ms);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 2);

    // A different entry_hash for the same (key_id, seq) is 409 and changes nothing.
    let mut forged = request.clone();
    forged.tip.entry_hash = "b".repeat(64);
    let conflict = send_heartbeat(&server, &token, &forged).await;
    assert_eq!(conflict.status, 409);
    assert_eq!(error_code(&conflict), "anchor_conflict");
    let stored: String = sqlx::query_scalar("SELECT entry_hash FROM anchors")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(stored, "a".repeat(64));
}

#[tokio::test]
async fn a_duplicate_keeps_its_anchor_and_dates_new_buckets_at_the_retry() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    use traction_core::MINUTE_MS;

    let Some(url) = database_url() else { return };
    let now = 1_795_694_400_000;
    let window = now - 2 * MINUTE_MS;
    let clock = Arc::new(AtomicU64::new(now * 1_000));
    let read_clock = Arc::clone(&clock);
    let server = start(
        &url,
        Config::default(),
        Some(Arc::new(move || read_clock.load(Ordering::Relaxed))),
    )
    .await;
    let key = device_key(18);
    let (token, device) = pair(&server, &key, None).await;
    let mut request = heartbeat(&key, 0, 'a', window, now);
    let second = request.work_buckets.pop().unwrap();
    let first = send_heartbeat(&server, &token, &request).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let first: HeartbeatResponse = serde_json::from_str(&first.body).unwrap();

    let later = now + server.state.config.anchor_policy.capture_nonce_rotation_ms;
    clock.store(later * 1_000, Ordering::Relaxed);
    request.sent_at_ms = later;
    request.work_buckets.push(second);
    let retry = send_heartbeat(&server, &token, &request).await;
    assert_eq!(retry.status, 200, "{}", retry.body);
    let retry: HeartbeatResponse = serde_json::from_str(&retry.body).unwrap();
    assert_eq!(retry.anchor, AnchorStatus::Duplicate);
    assert_eq!(retry.server_received_at_ms, first.server_received_at_ms);
    let nonce = retry.capture_nonce.unwrap();
    assert_eq!(nonce.issued_at_ms, later);
    assert_ne!(nonce.id, first.capture_nonce.unwrap().id);
    let late: Vec<bool> =
        sqlx::query_scalar("SELECT late_anchor FROM work_buckets ORDER BY minute_start_ms")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(late, [false, true]);
    let (anchor_sent, anchor_skew, device_skew, flagged): (i64, i64, i64, bool) = sqlx::query_as(
        "SELECT a.sent_at_ms, a.skew_ms, d.skew_ms, d.clock_skew
         FROM anchors a JOIN devices d ON d.id = a.device_id WHERE d.id = $1",
    )
    .bind(&device)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(
        (anchor_sent, anchor_skew, device_skew, flagged),
        (i64::try_from(now).unwrap(), 0, 0, false)
    );

    request.tip.window_start_ms += 2 * MINUTE_MS;
    request
        .work_buckets
        .push(bucket(request.tip.window_start_ms, 10));
    let conflict = send_heartbeat(&server, &token, &request).await;
    assert_eq!(
        (conflict.status, error_code(&conflict).as_str()),
        (409, "anchor_conflict")
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn batched_anchor_writes_keep_first_rows_and_per_bucket_timing() {
    let Some(url) = database_url() else { return };
    let now = now_ms();
    let server = start(&url, Config::default(), Some(fixed_clock(now))).await;
    let key = device_key(16);
    let (token, device_id) = pair(&server, &key, None).await;
    let window = recent_window();
    let old_window = window - 30 * 60_000;
    let mut request = heartbeat(&key, 0, 'a', window, now);
    let old_bucket = bucket(old_window, 10);
    request.work_buckets.push(old_bucket.clone());
    request.work_buckets.push(bucket(old_window, 15));
    let old_rollup = rollup(old_window);
    request.activity_rollups.push(old_rollup.clone());
    let mut conflicting_rollup = old_rollup.clone();
    conflicting_rollup.switch_rate_milli += 1;
    request.activity_rollups.push(conflicting_rollup);

    let mark = |minute_start_ms, harnesses| TimelineMark {
        project_id: PROJECT.into(),
        minute_start_ms,
        mutations_manual: 1,
        mutations_harness: 2,
        turns_started: 3,
        tool_failures: 4,
        harnesses,
    };
    let recent_mark = mark(
        window,
        vec![
            HarnessId::ClaudeCode,
            HarnessId::CodexCli,
            HarnessId::Community,
        ],
    );
    request.timeline_marks = vec![recent_mark, mark(old_window, vec![])];
    let mut conflicting_mark = request.timeline_marks[0].clone();
    conflicting_mark.mutations_manual = 99;
    request.timeline_marks.push(conflicting_mark);

    let first = send_heartbeat(&server, &token, &request).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let first: HeartbeatResponse = serde_json::from_str(&first.body).unwrap();
    assert_eq!(first.accepted, expected_items(&request));
    assert!(first.rejected.is_empty());

    // Resending the same Anchor can fill in a missing item. Existing rows
    // keep the payload and timing flags from their first write.
    request.sync_mode = SyncMode::OfflineBuffered;
    let offline_bucket = bucket(old_window + 60_000, 20);
    request.work_buckets.push(offline_bucket.clone());
    let retry = send_heartbeat(&server, &token, &request).await;
    assert_eq!(retry.status, 200, "{}", retry.body);
    let retry: HeartbeatResponse = serde_json::from_str(&retry.body).unwrap();
    assert_eq!(retry.anchor, AnchorStatus::Duplicate);
    assert_eq!(retry.server_received_at_ms, first.server_received_at_ms);
    assert_eq!(retry.accepted, expected_items(&request));

    let mut conn = server.pool.acquire().await.unwrap();
    let stored = traction_server::store::fetch_buckets(&mut conn, &device_id)
        .await
        .unwrap();
    assert_eq!(
        stored,
        [
            old_bucket,
            offline_bucket,
            request.work_buckets[0].clone(),
            request.work_buckets[1].clone()
        ]
    );
    let timing: Vec<(bool, bool)> = sqlx::query_as(
        "SELECT late_anchor, offline_buffered FROM work_buckets ORDER BY minute_start_ms",
    )
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    assert_eq!(
        timing,
        [(true, false), (false, true), (false, false), (false, false)]
    );
    let rollups = traction_server::store::fetch_rollups(&mut conn, &device_id)
        .await
        .unwrap();
    assert_eq!(rollups, [old_rollup, request.activity_rollups[0].clone()]);
    let marks: Vec<(i64, Vec<String>)> = sqlx::query_as(
        "SELECT mutations_manual, harnesses FROM timeline_marks ORDER BY minute_start_ms",
    )
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    assert_eq!(
        marks,
        [
            (1, vec![]),
            (
                1,
                vec!["claude-code".into(), "codex-cli".into(), "community".into()]
            )
        ]
    );
}

#[tokio::test]
async fn each_batch_can_exceed_postgres_scalar_bind_limit_within_the_body_cap() {
    let Some(url) = database_url() else { return };
    use traction_core::MINUTE_MS;
    let now = 1_795_694_400_000;
    let tip = now - 2 * MINUTE_MS;
    let config = Config::default();
    let body_cap = config.anchor_policy.max_body_bytes;
    let server = start(&url, config, Some(fixed_clock(now))).await;
    let key = device_key(17);
    let (token, _) = pair(&server, &key, None).await;
    let request = |seq| HeartbeatRequest {
        work_buckets: vec![],
        activity_rollups: vec![],
        ..heartbeat(&key, seq, 'a', tip, now)
    };
    // Exceed 65,535 binds in each statement even if user/device are shared.
    let mut buckets = request(0);
    buckets.work_buckets = (0..2_850)
        .map(|i| bucket(tip - i * MINUTE_MS, 10))
        .collect();
    let mut rollups = request(1);
    rollups.activity_rollups = (0..5_500)
        .map(|i| rollup(tip - i * 2 * MINUTE_MS))
        .collect();
    let mut marks = request(2);
    marks.timeline_marks = (0..9_400)
        .map(|i| TimelineMark {
            project_id: PROJECT.into(),
            minute_start_ms: tip - i * MINUTE_MS,
            mutations_manual: 1,
            mutations_harness: 0,
            turns_started: 0,
            tool_failures: 0,
            harnesses: vec![],
        })
        .collect();
    for request in [buckets, rollups, marks] {
        let body = serde_json::to_string(&request).unwrap();
        assert!(body.len() <= body_cap, "{} > {body_cap}", body.len());
        let reply = post_json(
            format!("{}/v1/anchors", server.base),
            Some(token.clone()),
            body,
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let reply: HeartbeatResponse = serde_json::from_str(&reply.body).unwrap();
        assert_eq!(reply.accepted, expected_items(&request));
        assert!(reply.rejected.is_empty());
    }
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM work_buckets), (SELECT count(*) FROM activity_rollups),
                (SELECT count(*) FROM timeline_marks)",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(counts, (2_850, 5_500, 9_400));
}

#[tokio::test]
async fn server_received_at_is_monotonic_per_device() {
    let Some(url) = database_url() else { return };
    // A frozen clock: every heartbeat arrives "at the same instant".
    let now = now_ms();
    let server = start(&url, Config::default(), Some(fixed_clock(now))).await;
    let key = device_key(3);
    let (token, device) = pair(&server, &key, None).await;
    let mut connections = Vec::new();
    for _ in 0..server.pool.options().get_max_connections() {
        let mut conn = server.pool.acquire().await.unwrap();
        sqlx::query("SET default_transaction_isolation = 'repeatable read'")
            .execute(&mut *conn)
            .await
            .unwrap();
        connections.push(conn);
    }
    drop(connections);
    let window = now / 120_000 * 120_000 - 120_000;
    let a = heartbeat(&key, 0, 'a', window - 120_000, now);
    let b = heartbeat(&key, 1, 'b', window, now);
    let mut gate = server.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&device)
        .execute(&mut *gate)
        .await
        .unwrap();
    let (first, retry, distinct, ()) = tokio::join!(
        send_heartbeat(&server, &token, &a),
        send_heartbeat(&server, &token, &a),
        send_heartbeat(&server, &token, &b),
        async {
            wait_for_locks(&server, "advisory", "ExclusiveLock", 3).await;
            gate.commit().await.unwrap();
        },
    );
    let response = |reply: Reply| {
        assert_eq!(reply.status, 200, "{}", reply.body);
        serde_json::from_str::<HeartbeatResponse>(&reply.body).unwrap()
    };
    let (first, retry, distinct) = (response(first), response(retry), response(distinct));
    assert_eq!(first.server_received_at_ms, retry.server_received_at_ms);
    assert!(matches!(
        (first.anchor, retry.anchor),
        (AnchorStatus::Stored, AnchorStatus::Duplicate)
            | (AnchorStatus::Duplicate, AnchorStatus::Stored)
    ));
    assert_eq!(distinct.anchor, AnchorStatus::Stored);
    let micros: Vec<i64> =
        sqlx::query_scalar("SELECT server_received_us FROM anchors ORDER BY server_received_us")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let frozen_us = i64::try_from(now * 1_000).unwrap();
    assert_eq!(micros, [frozen_us, frozen_us + 1]);
}

#[tokio::test]
async fn future_and_too_old_windows_are_422_and_the_wrong_key_is_403() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(4);
    let (token, _) = pair(&server, &key, None).await;
    let now = now_ms();

    let future = heartbeat(&key, 0, 'a', now / 120_000 * 120_000 + 3 * 120_000, now);
    let reply = send_heartbeat(&server, &token, &future).await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (422, "future_window")
    );

    let age = 46 * 24 * 60 * 60 * 1000;
    let old = heartbeat(&key, 1, 'a', (now - age) / 120_000 * 120_000, now);
    let reply = send_heartbeat(&server, &token, &old).await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (422, "window_too_old")
    );

    let stranger = device_key(99);
    let reply = send_heartbeat(
        &server,
        &token,
        &heartbeat(&stranger, 0, 'a', recent_window(), now),
    )
    .await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (403, "key_not_pinned")
    );

    let reply = post_json(
        format!("{}/v1/anchors", server.base),
        Some(token.clone()),
        "{\"tip\": 1}".into(),
    )
    .await;
    assert_eq!(reply.status, 400);
    let reply = send_heartbeat(&server, "0".repeat(64).as_str(), &future).await;
    assert_eq!(reply.status, 401);
}

#[tokio::test]
async fn invalid_items_are_rejected_with_codes_and_a_too_old_item_alongside_a_good_tip() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(5);
    let (token, _) = pair(&server, &key, None).await;
    let now = now_ms();
    let window = recent_window();
    let mut request = heartbeat(&key, 0, 'a', window, now);
    request.work_buckets[0].human_active_sec = 99;
    let old_minute = (now - 50 * 24 * 60 * 60 * 1000) / 60_000 * 60_000;
    request.work_buckets.push(bucket(old_minute, 10));
    let mut bad_axis = bucket(window, 10);
    bad_axis.struggle_axes.comfort_delta = 1_001;
    request.work_buckets.push(bad_axis);
    let mut bad_struggle = bucket(window, 10);
    bad_struggle.verified_struggle = 1_001;
    request.work_buckets.push(bad_struggle);
    let mut bad_minutes = rollup(window);
    bad_minutes.minutes_observed = 3;
    request.activity_rollups.push(bad_minutes);
    let mut bad_ratio = rollup(window);
    bad_ratio.injected_ratio_milli = Some(1_001);
    request.activity_rollups.push(bad_ratio);
    let mut bad_shares = rollup(window);
    bad_shares.category_share_milli.ide = 501;
    bad_shares.category_share_milli.terminal = 500;
    request.activity_rollups.push(bad_shares);
    let reply = send_heartbeat(&server, &token, &request).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let response: HeartbeatResponse = serde_json::from_str(&reply.body).unwrap();
    let codes: Vec<&str> = response.rejected.iter().map(|r| r.code.as_str()).collect();
    assert_eq!(
        codes,
        [
            "human_active_over_minute",
            "window_too_old",
            "struggle_out_of_range",
            "struggle_out_of_range",
            "minutes_observed_over_window",
            "injected_ratio_out_of_range",
            "category_share_out_of_range",
        ]
    );
    assert_eq!(response.accepted.len(), 2);
}

#[tokio::test]
async fn invalid_tips_and_project_metadata_receive_client_errors_before_any_writes() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(19);
    let (token, device) = pair(&server, &key, None).await;
    let mut request = heartbeat(&key, 0, 'a', recent_window(), now_ms());
    request.projects[0].project_home_relative_path = Some("project\0path".into());
    let reply = send_heartbeat(&server, &token, &request).await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (422, "invalid_project_metadata")
    );
    request.projects[0].project_home_relative_path = None;
    request.sent_at_ms = u64::MAX;
    let reply = send_heartbeat(&server, &token, &request).await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (422, "value_out_of_range")
    );
    request.sent_at_ms = now_ms();
    sqlx::query("UPDATE device_keys SET public_key = $1 WHERE device_id = $2")
        .bind(device_key(20).verifying_key().to_hex())
        .bind(device)
        .execute(&server.pool)
        .await
        .unwrap();
    let reply = send_heartbeat(&server, &token, &request).await;
    assert_eq!(
        (reply.status, error_code(&reply).as_str()),
        (403, "key_not_pinned")
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM anchors")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn partitions_are_created_at_startup_and_on_demand_with_no_default() {
    let Some(url) = database_url() else { return };
    let now = 1_793_491_200_000; // 2026-11-01 00:00 UTC
    let server = start(&url, Config::default(), Some(fixed_clock(now))).await;
    let names = |table: &'static str| {
        let pool = server.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT c.relname FROM pg_inherits i
                 JOIN pg_class c ON c.oid = i.inhrelid
                 JOIN pg_class p ON p.oid = i.inhparent
                 WHERE p.relname = $1 ORDER BY c.relname",
            )
            .bind(table)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    let months = traction_server::partition::standard_window(now);
    let tables = [
        "work_buckets",
        "activity_rollups",
        "anchors",
        "timeline_marks",
    ];
    for table in tables {
        let found = names(table).await;
        assert_eq!(found.len(), 4, "{table}: {found:?}");
        for month in months {
            let suffix = format!("{table}_{:04}_{:02}", month.year, month.month);
            assert!(found.contains(&suffix), "{suffix} missing from {found:?}");
        }
    }
    let defaults: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_class WHERE relispartition AND pg_get_expr(relpartbound, oid) = 'DEFAULT'",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(defaults, 0);

    // September is inside the backlog allowance and outside the startup window.
    let key = device_key(6);
    let (token, device_id) = pair(&server, &key, None).await;
    let window = now - 35 * 24 * 60 * 60 * 1000;
    for table in tables {
        assert!(!names(table).await.contains(&format!("{table}_2026_09")));
    }
    let request = heartbeat(&key, 0, 'a', window, now);
    let live_key = device_key(27);
    let (live_token, _) = pair(&server, &live_key, None).await;
    let live = heartbeat(&live_key, 0, 'a', now - 120_000, now);
    let mut gate = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE projects IN SHARE MODE")
        .execute(&mut *gate)
        .await
        .unwrap();
    let (active, (reply, ())) = tokio::join!(send_heartbeat(&server, &live_token, &live), async {
        wait_for_locks(&server, "relation", "RowExclusiveLock", 1).await;
        tokio::join!(send_heartbeat(&server, &token, &request), async {
            // Partition creation waits on devices while the active heartbeat
            // holds its telemetry locks and finishes the Project upsert.
            wait_for_locks(&server, "relation", "ShareRowExclusiveLock", 1).await;
            gate.commit().await.unwrap();
        })
    });
    assert_eq!(active.status, 200, "{}", active.body);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let mut conn = server.pool.acquire().await.unwrap();
    assert_eq!(
        traction_server::store::fetch_buckets(&mut conn, &device_id)
            .await
            .unwrap(),
        request.work_buckets
    );
    for table in tables {
        let found = names(table).await;
        assert_eq!(found.len(), 5);
        assert!(found.contains(&format!("{table}_2026_09")));
    }
}

#[tokio::test]
async fn a_row_outside_every_partition_is_a_structured_error_not_a_default() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let err = sqlx::query(
        "INSERT INTO anchors (device_id, key_id, seq, entry_hash, window_start_ms, sync_mode,
            sent_at_ms, server_received_us, server_received_at)
         VALUES ('d','k',0,'h',0,'realtime',0,0,'1990-01-01+00')",
    )
    .execute(&server.pool)
    .await
    .unwrap_err();
    assert!(traction_server::error::ApiError::database(&err).code == "no_partition");
}

#[tokio::test]
async fn the_rate_limit_answers_429_with_retry_after() {
    let Some(url) = database_url() else { return };
    let mut config = Config::default();
    config.anchor_policy.rate_limit_burst = 2;
    config.anchor_policy.rate_limit_refill_ms = 60_000;
    let server = start(&url, config, None).await;
    let key = device_key(7);
    let (token, _) = pair(&server, &key, None).await;
    let request = heartbeat(&key, 0, 'a', recent_window(), now_ms());
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);
    let limited = send_heartbeat(&server, &token, &request).await;
    assert_eq!(limited.status, 429);
    assert!(
        limited
            .retry_after
            .as_deref()
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|s| s >= 1)
    );
}

#[tokio::test]
async fn revoking_a_device_stops_new_anchors_but_keeps_its_keys() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(8);
    let (token, device_id) = pair(&server, &key, None).await;
    let request = heartbeat(&key, 0, 'a', recent_window(), now_ms());
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);

    let revoke = http(
        "DELETE",
        format!("{}/v1/devices/{device_id}", server.base),
        Some(token.clone()),
        vec![],
        None,
    )
    .await;
    assert_eq!(revoke.status, 204);
    let next = heartbeat(&key, 1, 'c', recent_window() + 120_000, now_ms());
    assert_eq!(send_heartbeat(&server, &token, &next).await.status, 401);
    let keys: i64 = sqlx::query_scalar("SELECT count(*) FROM device_keys WHERE device_id = $1")
        .bind(&device_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(keys, 1);
    let anchors: i64 = sqlx::query_scalar("SELECT count(*) FROM anchors")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(anchors, 1);
}

#[tokio::test]
async fn a_queued_heartbeat_rechecks_revocation_and_token_rotation() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(21);
    let (mut token, device) = pair(&server, &key, None).await;
    let request = heartbeat(&key, 0, 'a', recent_window(), now_ms());

    for revoke in [false, true] {
        let mut gate = server.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(&device)
            .execute(&mut *gate)
            .await
            .unwrap();
        let (reply, next_token) = tokio::join!(send_heartbeat(&server, &token, &request), async {
            wait_for_locks(&server, "advisory", "ExclusiveLock", 1).await;
            let next = if revoke {
                let reply = http(
                    "DELETE",
                    format!("{}/v1/devices/{device}", server.base),
                    Some(token.clone()),
                    vec![],
                    None,
                )
                .await;
                assert_eq!(reply.status, 204);
                None
            } else {
                let (next, paired_device) = pair(&server, &key, None).await;
                assert_eq!(paired_device, device);
                Some(next)
            };
            gate.commit().await.unwrap();
            next
        });
        assert_eq!(reply.status, 401, "{}", reply.body);
        if let Some(next_token) = next_token {
            token = next_token;
        }
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM anchors")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn account_deletion_cascades_to_telemetry_from_an_in_flight_heartbeat() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(22);
    let (token, _) = pair(&server, &key, None).await;
    let window = recent_window();
    let mut request = heartbeat(&key, 0, 'a', window, now_ms());
    request.timeline_marks.push(TimelineMark {
        project_id: PROJECT.into(),
        minute_start_ms: window,
        mutations_manual: 1,
        mutations_harness: 0,
        turns_started: 0,
        tool_failures: 0,
        harnesses: vec![],
    });
    let mut gate = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE projects IN SHARE MODE")
        .execute(&mut *gate)
        .await
        .unwrap();

    let (heartbeat, (deleted, ())) = tokio::join!(
        send_heartbeat(&server, &token, &request),
        async {
            // The heartbeat has written all telemetry and is about to write Projects.
            wait_for_locks(&server, "relation", "RowExclusiveLock", 1).await;
            tokio::join!(
                http(
                    "DELETE",
                    format!("{}/v1/me", server.base),
                    Some(token.clone()),
                    vec![],
                    None
                ),
                async {
                    tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        let waiting: bool = sqlx::query_scalar(
                            "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database()
                             AND wait_event_type = 'Lock' AND query LIKE 'DELETE FROM users WHERE id = %')",
                        ).fetch_one(&server.pool).await.unwrap();
                        if waiting { break; }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }).await.expect("account deletion is waiting for the heartbeat");
                    gate.commit().await.unwrap();
                }
            )
        }
    );
    assert_eq!(heartbeat.status, 200, "{}", heartbeat.body);
    assert_eq!(deleted.status, 204, "{}", deleted.body);
    for table in [
        "anchors",
        "work_buckets",
        "activity_rollups",
        "timeline_marks",
    ] {
        let count: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&server.pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}

#[tokio::test]
async fn re_pairing_a_successor_chain_keeps_every_historical_key_trusted() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let old = device_key(10);
    let (old_token, device_id) = pair(&server, &old, None).await;
    let new = device_key(11);
    let (new_token, same_device) =
        pair(&server, &new, Some(old.key_id().as_str().to_owned())).await;
    assert_eq!(
        same_device, device_id,
        "the successor key joins the same device"
    );
    assert_ne!(old_token, new_token);

    let ids: Vec<String> =
        sqlx::query_scalar("SELECT key_id FROM device_keys WHERE device_id = $1 ORDER BY key_id")
            .bind(&device_id)
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let mut expected = vec![
        old.key_id().as_str().to_owned(),
        new.key_id().as_str().to_owned(),
    ];
    expected.sort();
    assert_eq!(ids, expected);

    // The new token anchors under either key; the old token no longer works.
    let window = recent_window();
    assert_eq!(
        send_heartbeat(
            &server,
            &new_token,
            &heartbeat(&old, 0, 'a', window, now_ms())
        )
        .await
        .status,
        200
    );
    assert_eq!(
        send_heartbeat(
            &server,
            &new_token,
            &heartbeat(&new, 0, 'b', window + 120_000, now_ms())
        )
        .await
        .status,
        200
    );
    assert_eq!(
        send_heartbeat(
            &server,
            &old_token,
            &heartbeat(&old, 1, 'c', window + 240_000, now_ms())
        )
        .await
        .status,
        401
    );
}

#[tokio::test]
async fn a_key_paired_to_another_account_is_refused() {
    let Some(url) = database_url() else { return };
    let mut config = Config::default();
    config.auth.dev_sub = "someone-else".into();
    let server = start(&url, config, None).await;
    let key = device_key(12);
    let (_, device_id) = pair(&server, &key, None).await;
    // Move the device to another user, then try to pair the same key as the dev user.
    sqlx::query("INSERT INTO users (id, sub, display_name) VALUES ('other','another','Other')")
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE devices SET user_id = 'other' WHERE id = $1")
        .bind(&device_id)
        .execute(&server.pool)
        .await
        .unwrap();
    let started = post_json(
        format!("{}/v1/pairings", server.base), None,
        serde_json::json!({"public_key": key.verifying_key().to_hex(), "previous_key_id": null, "device_label": "x"}).to_string(),
    ).await;
    let started: traction_core::sync::PairingStartResponse =
        serde_json::from_str(&started.body).unwrap();
    let csrf = "e".repeat(64);
    let approve = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![("cookie", format!("traction_csrf={csrf}"))],
        Some((
            format!("pair={}&csrf={csrf}", started.pair_code),
            "application/x-www-form-urlencoded",
        )),
    )
    .await;
    assert_eq!(approve.status, 409);
}

#[tokio::test]
async fn concurrent_pairing_approvals_pin_one_public_key_to_one_account() {
    use axum::{Form, Json, extract::State, http::HeaderMap};
    use std::sync::Arc;
    use traction_core::sync::PairingStartRequest;
    use traction_server::pairing;

    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let mut config = Config::default();
    config.auth.dev_sub = "second-account".into();
    let other = Arc::new(common::build_state(server.pool.clone(), config, None));
    let key = device_key(23).verifying_key().to_hex();
    let start = |state| {
        pairing::start(
            State(state),
            Json(PairingStartRequest {
                public_key: key.clone(),
                previous_key_id: None,
                device_label: "test".into(),
                build: None,
            }),
        )
    };
    let Json(a) = start(Arc::clone(&server.state)).await.unwrap();
    let Json(b) = start(Arc::clone(&other)).await.unwrap();
    let approve = |state, code| {
        let csrf = "f".repeat(64);
        let mut headers = HeaderMap::new();
        headers.insert("cookie", format!("traction_csrf={csrf}").parse().unwrap());
        let form = serde_json::from_value(serde_json::json!({"pair": code, "csrf": csrf})).unwrap();
        pairing::approve(State(state), headers, Form(form))
    };

    let mut gate = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE device_keys IN SHARE MODE")
        .execute(&mut *gate)
        .await
        .unwrap();
    let (a, b, ()) = tokio::join!(
        approve(Arc::clone(&server.state), a.pair_code),
        approve(other, b.pair_code),
        async {
            // Both approvals have chosen a device while the public key is unowned.
            wait_for_locks(&server, "relation", "RowExclusiveLock", 2).await;
            gate.commit().await.unwrap();
        },
    );
    let mut statuses = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM device_keys), (SELECT count(*) FROM devices),
                (SELECT count(*) FROM pairings WHERE approved_device_id IS NOT NULL)",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
}

#[tokio::test]
async fn the_sse_total_goes_up_after_a_heartbeat() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(13);
    let (token, _) = pair(&server, &key, None).await;
    let addr = server.addr;
    let sse_token = token.clone();
    let reader = tokio::task::spawn_blocking(move || {
        let mut sse = Sse::connect(addr, &sse_token);
        let first = sse.next();
        (sse, first)
    });
    let (sse, first) = reader.await.unwrap();
    assert_eq!(first.0, "totals");
    assert_eq!(
        first.1,
        r#"{"agent_compute_sec":0,"human_active_sec":0,"struggle_credit_sec":0}"#
    );

    let request = heartbeat(&key, 0, 'a', recent_window(), now_ms());
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);
    let (_, (event, data)) = tokio::task::spawn_blocking(move || {
        let mut sse = sse;
        let next = sse.next();
        (sse, next)
    })
    .await
    .unwrap();
    assert_eq!(event, "totals");
    // 40 + 30 s of Human Active Time in the two buckets.
    assert!(data.contains(r#""human_active_sec":70"#), "{data}");
}

#[tokio::test]
async fn live_totals_are_best_effort_and_duplicates_do_not_publish() {
    use std::time::Duration;

    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let key = device_key(24);
    let (token, device) = pair(&server, &key, None).await;
    let user: String = sqlx::query_scalar("SELECT user_id FROM devices WHERE id = $1")
        .bind(&device)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let mut subscriber = server.state.fanout.subscribe(&user);
    let window = recent_window();
    let request = heartbeat(&key, 0, 'a', window, now_ms());
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);
    let event = tokio::time::timeout(Duration::from_secs(5), subscriber.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, LiveEvent::Totals(_)));
    assert_eq!(send_heartbeat(&server, &token, &request).await.status, 200);
    assert!(
        tokio::time::timeout(Duration::from_millis(250), subscriber.recv())
            .await
            .is_err()
    );

    // Break the totals read independently of the write transaction.
    sqlx::query("ALTER TABLE project_aliases RENAME TO unavailable_aliases")
        .execute(&server.pool)
        .await
        .unwrap();
    let next = heartbeat(&key, 1, 'b', window + 120_000, now_ms());
    let reply = send_heartbeat(&server, &token, &next).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let ack: HeartbeatResponse = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(ack.accepted, expected_items(&next));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 4);
}

#[tokio::test]
async fn a_lagging_stream_gets_a_resync_event_then_fresh_totals() {
    let Some(url) = database_url() else { return };
    // The server task cannot run while this current-thread test does not
    // await, so a flood of publishes is guaranteed to overflow the channel.
    let server = start(&url, Config::default(), None).await;
    let key = device_key(14);
    let (token, _) = pair(&server, &key, None).await;
    let addr = server.addr;
    let sse_token = token.clone();
    let (sse, first) = tokio::task::spawn_blocking(move || {
        let mut sse = Sse::connect(addr, &sse_token);
        let first = sse.next();
        (sse, first)
    })
    .await
    .unwrap();
    assert_eq!(first.0, "totals");
    let user: String = sqlx::query_scalar("SELECT user_id FROM devices LIMIT 1")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    for sec in 0..500 {
        server.state.fanout.publish(
            &user,
            LiveEvent::Totals(Totals {
                human_active_sec: sec,
                ..Totals::default()
            }),
        );
    }
    let events = tokio::task::spawn_blocking(move || {
        let mut sse = sse;
        (0..2).map(|_| sse.next().0).collect::<Vec<_>>()
    })
    .await
    .unwrap();
    assert_eq!(events, ["resync", "totals"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn buckets_round_trip_exactly_through_the_typed_columns() {
    use proptest::prelude::*;
    use traction_core::{CategoryShareMilli, StruggleAxes, TelemetryTier, WorkBucket};
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    // Partitions for the whole proptest range are created up front.
    traction_server::partition::ensure_months(
        &server.pool,
        &[
            traction_server::partition::Month {
                year: 1970,
                month: 1,
            },
            traction_server::partition::Month {
                year: 1970,
                month: 2,
            },
        ],
    )
    .await
    .unwrap();

    let tier = prop_oneof![
        Just(TelemetryTier::Full),
        Just(TelemetryTier::Reduced),
        Just(TelemetryTier::IdleOnly),
        Just(TelemetryTier::None)
    ];
    sqlx::query("INSERT INTO users (id, sub, display_name) VALUES ('u', 'u', 'User')")
        .execute(&server.pool)
        .await
        .unwrap();
    let bucket_strategy = (
        (0u64..40_000).prop_map(|m| m * 60_000),
        (
            0u32..=60,
            0u32..=60,
            0u32..=60,
            any::<u64>(),
            any::<u32>(),
            any::<u32>(),
        ),
        (any::<bool>(), any::<bool>(), tier.clone(), any::<bool>()),
        (
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
        ),
        "[0-9a-f]{64}",
        // `None`: a `traction-rules/1` row ("no evidence"); `Some`: the
        // `traction-rules/2` change evidence, any counts (the store keeps
        // exactly what it is given).
        proptest::option::of((any::<u32>(), any::<u32>())),
    )
        .prop_map(
            |(
                minute,
                (a, i, h, wait, ch, ca),
                (inj, auto, tier, lim),
                (s1, s2, s3, s4, vs, cr),
                hash,
                evidence,
            )| WorkBucket {
                project_id: format!("git:{hash}"),
                minute_start_ms: minute,
                ruleset_id: if evidence.is_some() {
                    "traction-rules/2".into()
                } else {
                    "traction-rules/1".into()
                },
                agent_compute_sec: a,
                idle_autonomous_sec: i,
                human_active_sec: h,
                permission_wait_ms: wait % (i64::MAX as u64),
                commits_human: ch,
                commits_agent: ca,
                injected_hid_detected: inj,
                auto_approver_suspected: auto,
                telemetry_tier: tier,
                tier_limited: lim,
                struggle_axes: StruggleAxes {
                    steering: s1,
                    specificity: s2,
                    friction: s3,
                    comfort_delta: s4,
                },
                verified_struggle: vs,
                struggle_credit_sec: cr,
                file_mutations: evidence.map(|(m, _)| m),
                agent_cloud_sec: evidence.map(|(_, c)| c),
            },
        );
    let rollup_strategy = (
        (0u64..20_000).prop_map(|w| w * 120_000),
        any::<u32>(),
        (
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
            any::<u32>(),
        ),
        any::<u32>(),
        proptest::option::of(any::<u32>()),
        proptest::option::of(any::<u32>()),
        tier,
    )
        .prop_map(|(w, obs, (a, b, c, d, e), sw, ent, inj, tier)| {
            traction_core::ActivityRollup {
                window_start_ms: w,
                ruleset_id: "traction-rules/1".into(),
                minutes_observed: obs,
                category_share_milli: CategoryShareMilli {
                    ide: a,
                    terminal: b,
                    browser: c,
                    ai_desktop: d,
                    other: e,
                },
                switch_rate_milli: sw,
                mean_cadence_entropy_milli: ent,
                injected_ratio_milli: inj,
                telemetry_tier: tier,
            }
        });

    let mut runner = proptest::test_runner::TestRunner::new(proptest::test_runner::Config {
        cases: 64,
        ..Default::default()
    });
    let n = std::sync::atomic::AtomicU32::new(0);
    runner
        .run(&(bucket_strategy, rollup_strategy), |(bucket, rollup)| {
            let device = format!(
                "dev{}",
                n.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let (got_b, got_r) = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async {
                    let mut conn = server.pool.acquire().await.unwrap();
                    sqlx::query("INSERT INTO devices (id, user_id, label, token_hash) VALUES ($1, 'u', 'test', $2)")
                        .bind(&device).bind(hash_secret(&device).as_slice())
                        .execute(&mut *conn).await.unwrap();
                    traction_server::store::insert_bucket(&mut conn, "u", &device, &bucket)
                        .await
                        .unwrap();
                    traction_server::store::insert_rollup(&mut conn, "u", &device, &rollup)
                        .await
                        .unwrap();
                    (
                        traction_server::store::fetch_buckets(&mut conn, &device)
                            .await
                            .unwrap(),
                        traction_server::store::fetch_rollups(&mut conn, &device)
                            .await
                            .unwrap(),
                    )
                })
            });
            prop_assert_eq!(got_b, vec![bucket]);
            prop_assert_eq!(got_r, vec![rollup]);
            Ok(())
        })
        .unwrap();
}

fn nonce_of(reply: &Reply) -> traction_core::CaptureNonce {
    assert_eq!(reply.status, 200, "{}", reply.body);
    serde_json::from_str::<HeartbeatResponse>(&reply.body)
        .unwrap()
        .capture_nonce
        .expect("every heartbeat reply carries the device's Capture Nonce")
}

/// Step 3b S2: the Capture Nonce is stable within a rotation period, rotates
/// after it, every issued nonce is kept, and `DELETE /v1/me` removes them.
#[tokio::test]
async fn the_heartbeat_reply_carries_a_capture_nonce_that_rotates_and_goes_with_the_account() {
    let Some(url) = database_url() else { return };
    let mut config = Config::default();
    config.anchor_policy.capture_nonce_rotation_ms = 400;
    let server = start(&url, config, None).await;
    let key = device_key(9);
    let (token, _) = pair(&server, &key, None).await;
    let window = recent_window();

    let first = nonce_of(
        &send_heartbeat(&server, &token, &heartbeat(&key, 0, 'a', window, now_ms())).await,
    );
    let again = nonce_of(
        &send_heartbeat(
            &server,
            &token,
            &heartbeat(&key, 1, 'b', window + 120_000, now_ms()),
        )
        .await,
    );
    assert_eq!(first, again, "stable inside the rotation period");
    first
        .key()
        .expect("a well-formed nonce: 32 bytes of lowercase hex");

    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    let rotated = nonce_of(
        &send_heartbeat(
            &server,
            &token,
            &heartbeat(&key, 2, 'c', window + 240_000, now_ms()),
        )
        .await,
    );
    assert_ne!(rotated.id, first.id);
    assert_ne!(rotated.nonce, first.nonce);
    assert!(rotated.issued_at_ms > first.issued_at_ms);

    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM capture_nonces")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 2, "every issued nonce is kept");
    let stored: Vec<u8> = sqlx::query_scalar("SELECT nonce FROM capture_nonces WHERE id = $1")
        .bind(&first.id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(CaptureNonce::hex(&stored.try_into().unwrap()), first.nonce);

    let gone = http(
        "DELETE",
        format!("{}/v1/me", server.base),
        Some(token.clone()),
        vec![],
        None,
    )
    .await;
    assert_eq!(gone.status, 204);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM capture_nonces")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "DELETE /v1/me removes the nonces");
}
