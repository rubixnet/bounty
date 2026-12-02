//! Seam: the Verdict log (spec 5b-3) over a real Postgres 17 (Linux CI, ADR
//! 0006): append-only, `approve`/`deflate`/`flag` with closed reason codes,
//! latest wins with history kept, no self-review, CSRF + `Origin` on writes,
//! and no effect on Work Buckets, Anchors or the Triage decision.

mod common;

use common::*;
use serde_json::{Value, json};
use traction_server::config::Config;
use traction_server::decision::{MinuteEvidence, Slot, TriageInput};

fn config(dev_sub: &str, reviewers: &[&str]) -> Config {
    let mut config = Config::default();
    config.auth.dev_sub = dev_sub.into();
    config.roles.reviewers = reviewers.iter().map(|s| (*s).to_owned()).collect();
    config
}

struct Browser {
    session: String,
    csrf: String,
}

impl Browser {
    fn headers(&self, host: &str, with_csrf: bool) -> Vec<(&'static str, String)> {
        let mut h = vec![(
            "cookie",
            format!(
                "traction_review={}; traction_review_csrf={}",
                self.session, self.csrf
            ),
        )];
        if with_csrf {
            h.push(("x-csrf-token", self.csrf.clone()));
            h.push(("origin", format!("http://{host}")));
        }
        h
    }
}

fn cookie_value(reply: &Reply, name: &str) -> String {
    let line = reply
        .set_cookies
        .iter()
        .find(|c| c.starts_with(&format!("{name}=")))
        .expect("cookie");
    line.split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_owned()
}

async fn sign_in(server: &TestServer) -> Browser {
    let reply = http(
        "GET",
        format!("{}/auth/review", server.base),
        None,
        vec![],
        None,
    )
    .await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    Browser {
        session: cookie_value(&reply, "traction_review"),
        csrf: cookie_value(&reply, "traction_review_csrf"),
    }
}

/// 100 submitted seconds: two minutes of 60 s and 40 s of evidence.
fn input() -> Value {
    let slot = Slot {
        minutes: 2,
        human_active_sec: 100,
        minute_evidence: vec![
            MinuteEvidence {
                minute_start_ms: 0,
                time_sec: 60,
                ..Default::default()
            },
            MinuteEvidence {
                minute_start_ms: 60_000,
                time_sec: 40,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    serde_json::to_value(TriageInput {
        submission_ref: "ref".into(),
        verification: Default::default(),
        flags: Default::default(),
        slots: vec![slot],
        review: Default::default(),
        frame_timing: Default::default(),
        frames: vec![],
    })
    .unwrap()
}

/// A submitted bundle owned by the user with `sub`, plus a Work Bucket and an
/// Anchor that a Verdict must never touch. Returns the bundle id.
async fn seed(server: &TestServer, sub: &str, bundle: &str) -> String {
    let user: String = sqlx::query_scalar(
        "INSERT INTO users (id, sub, display_name) VALUES ($1, $2, $2)
         ON CONFLICT (sub) DO UPDATE SET display_name = EXCLUDED.display_name RETURNING id",
    )
    .bind(format!("u-{sub}"))
    .bind(sub)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    let device = format!("d-{bundle}");
    sqlx::query("INSERT INTO devices (id, user_id, label, token_hash) VALUES ($1, $2, 'l', $3)")
        .bind(&device)
        .bind(&user)
        .bind(device.as_bytes().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO bundles (id, user_id, device_id, project_id, blob_key, size_bytes, status,
                              created_at_ms, expires_at_ms, completed_at_ms)
         VALUES ($1, $2, $3, 'proj', $1, 10, 'submitted', 1, 2, 3)",
    )
    .bind(bundle)
    .bind(&user)
    .bind(&device)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO triage_decisions (bundle_id, colour, reasons, engine_id, rubric_version,
                                       input, decided_at_ms)
         VALUES ($1, 'yellow', ARRAY['x'], 'heuristic', 'v', $2, 3)",
    )
    .bind(bundle)
    .bind(input())
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO submission_audits (bundle_id, created_at_ms) VALUES ($1, 3)")
        .bind(bundle)
        .execute(&server.pool)
        .await
        .unwrap();
    let minute = i64::try_from(server.state.now_ms() / 60_000 * 60_000).unwrap();
    sqlx::query(
        "INSERT INTO work_buckets VALUES ($1, $2, 'proj', $3, 'r1', 1, 2, 3, 4, 5, 6,
                false, false, 'full', false, 7, 8, 9, 10, 11, 12)",
    )
    .bind(&user)
    .bind(&device)
    .bind(minute)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO anchors VALUES ($1, 'k', 1, 'hash', 0, 'realtime', 1, 1, now())")
        .bind(&device)
        .execute(&server.pool)
        .await
        .unwrap();
    bundle.to_owned()
}

async fn post(
    server: &TestServer,
    browser: &Browser,
    bundle: &str,
    body: Value,
    with_csrf: bool,
) -> Reply {
    let host = server.base.trim_start_matches("http://").to_owned();
    let headers = browser.headers(&host, with_csrf);
    http(
        "POST",
        format!("{}/v1/review/submissions/{bundle}/verdicts", server.base),
        None,
        headers,
        Some((body.to_string(), "application/json")),
    )
    .await
}

async fn get_json(server: &TestServer, browser: &Browser, path: &str) -> Value {
    let host = server.base.trim_start_matches("http://").to_owned();
    let reply = http(
        "GET",
        format!("{}{path}", server.base),
        None,
        browser.headers(&host, false),
        None,
    )
    .await;
    assert_eq!(reply.status, 200, "{path}: {}", reply.body);
    serde_json::from_str(&reply.body).unwrap()
}

fn approve() -> Value {
    json!({ "kind": "approve", "reasons": ["verified_clean"] })
}

#[tokio::test]
async fn the_latest_verdict_wins_and_the_history_stays() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;

    let list = get_json(&server, &browser, "/v1/review/submissions").await;
    assert_eq!(list["submissions"][0]["verdict_state"], "unreviewed");

    let flag = json!({ "kind": "flag", "reasons": ["synthetic_input", "chain_failure"],
                       "note": "looked odd" });
    let first = post(&server, &browser, &bundle, flag, true).await;
    assert_eq!(first.status, 201, "{}", first.body);
    let list = get_json(&server, &browser, "/v1/review/submissions").await;
    assert_eq!(list["submissions"][0]["verdict_state"], "flagged");

    let deflate = json!({ "kind": "deflate", "reasons": ["zero_change_stretch"],
                          "approved_sec": 99 });
    assert_eq!(
        post(&server, &browser, &bundle, deflate, true).await.status,
        201
    );
    let done = post(&server, &browser, &bundle, approve(), true).await;
    assert_eq!(done.status, 201);

    let list = get_json(&server, &browser, "/v1/review/submissions").await;
    assert_eq!(list["submissions"][0]["verdict_state"], "approved");
    let only = get_json(&server, &browser, "/v1/review/submissions?unreviewed=true").await;
    assert!(only["submissions"].as_array().unwrap().is_empty());

    let detail = get_json(
        &server,
        &browser,
        &format!("/v1/review/submissions/{bundle}"),
    )
    .await;
    assert_eq!(detail["verdict_state"], "approved");
    let history = detail["verdicts"].as_array().unwrap();
    let kinds: Vec<_> = history
        .iter()
        .map(|v| v["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["approve", "deflate", "flag"], "newest first");
    assert_eq!(history[2]["note"], "looked odd");
    assert_eq!(
        history[2]["reasons"],
        json!(["synthetic_input", "chain_failure"])
    );
    assert_eq!(history[1]["approved_sec"], 99);

    let log = get_json(
        &server,
        &browser,
        &format!("/v1/review/submissions/{bundle}/verdicts"),
    )
    .await;
    assert_eq!(log["verdict_state"], "approved");
    assert_eq!(log["verdicts"].as_array().unwrap().len(), 3);
    assert_eq!(log["submitted_sec"], 100);

    // The review page carries the Verdict panel the script fills in.
    let host = server.base.trim_start_matches("http://").to_owned();
    let page = http(
        "GET",
        format!("{}/review/submissions/{bundle}", server.base),
        None,
        browser.headers(&host, false),
        None,
    )
    .await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("id=\"verdict\""), "{}", page.body);
}

#[tokio::test]
async fn a_deflation_must_be_below_the_submitted_seconds() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    let deflate =
        |sec: u64| json!({ "kind": "deflate", "reasons": ["other_reviewed"], "approved_sec": sec });
    // 60 + 40 submitted seconds.
    let at = post(&server, &browser, &bundle, deflate(100), true).await;
    assert_eq!(at.status, 422);
    assert!(
        at.body.contains("approved_sec_not_below_submitted"),
        "{}",
        at.body
    );
    assert_eq!(
        post(&server, &browser, &bundle, deflate(500), true)
            .await
            .status,
        422
    );
    assert_eq!(
        post(&server, &browser, &bundle, deflate(99), true)
            .await
            .status,
        201
    );
    let report = get_json(
        &server,
        &browser,
        &format!("/v1/review/submissions/{bundle}"),
    )
    .await;
    assert_eq!(report["submitted_sec"], 100);
}

#[tokio::test]
async fn bad_requests_are_refused_and_nothing_is_stored() {
    let Some(url) = database_url() else { return };
    let mut cfg = config("rev", &["rev"]);
    cfg.review.note_max_chars = 10;
    let server = start(&url, cfg, None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    for body in [
        json!({ "kind": "ban", "reasons": ["verified_clean"] }),
        json!({ "kind": "approve", "reasons": ["because_i_said"] }),
        json!({ "kind": "approve", "reasons": [] }),
        json!({ "kind": "approve", "reasons": ["verified_clean"], "approved_sec": 5 }),
        json!({ "kind": "approve", "reasons": ["verified_clean"], "note": "x".repeat(11) }),
        json!({ "kind": "approve", "reasons": ["verified_clean"], "extra": 1 }),
    ] {
        let reply = post(&server, &browser, &bundle, body.clone(), true).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
    }
    let mut ok = approve();
    ok["note"] = "x".repeat(10).into();
    assert_eq!(post(&server, &browser, &bundle, ok, true).await.status, 201);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let unknown = post(&server, &browser, "nope", approve(), true).await;
    assert_eq!(unknown.status, 404);
}

#[tokio::test]
async fn writes_need_the_session_csrf_and_a_same_origin_request() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    let host = server.base.trim_start_matches("http://").to_owned();
    assert_eq!(
        post(&server, &browser, &bundle, approve(), false)
            .await
            .status,
        403
    );

    let mut foreign = browser.headers(&host, true);
    foreign.retain(|(k, _)| *k != "origin");
    foreign.push(("origin", "http://evil.example".into()));
    let reply = http(
        "POST",
        format!("{}/v1/review/submissions/{bundle}/verdicts", server.base),
        None,
        foreign,
        Some((approve().to_string(), "application/json")),
    )
    .await;
    assert_eq!(reply.status, 403);

    let anon = http(
        "POST",
        format!("{}/v1/review/submissions/{bundle}/verdicts", server.base),
        None,
        vec![],
        Some((approve().to_string(), "application/json")),
    )
    .await;
    assert_eq!(anon.status, 401);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn a_reviewer_cannot_verdict_their_own_submission() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev", "other"]), None).await;
    let browser = sign_in(&server).await;
    // The signed-in reviewer owns this bundle.
    let own = seed(&server, "rev", "mine").await;
    let reply = post(&server, &browser, &own, approve(), true).await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(reply.body.contains("self_review"));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    // Someone else's is fine.
    let theirs = seed(&server, "other", "theirs").await;
    assert_eq!(
        post(&server, &browser, &theirs, approve(), true)
            .await
            .status,
        201
    );
}

#[tokio::test]
async fn the_log_is_append_only_in_routes_and_in_the_table() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    assert_eq!(
        post(&server, &browser, &bundle, approve(), true)
            .await
            .status,
        201
    );
    let host = server.base.trim_start_matches("http://").to_owned();
    for method in ["PUT", "PATCH", "DELETE"] {
        for path in [
            format!("/v1/review/submissions/{bundle}/verdicts"),
            format!("/v1/review/submissions/{bundle}/verdicts/1"),
        ] {
            let status = raw_status(&server, method, &path, &browser, &host).await;
            assert!(matches!(status, 404 | 405), "{method} {path}: {status}");
        }
    }
    let update = sqlx::query("UPDATE verdicts SET kind = 'flag'")
        .execute(&server.pool)
        .await;
    assert!(update.is_err(), "the table refuses UPDATE");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

/// Any method, over a raw socket (the shared helper only knows GET/POST).
async fn raw_status(
    server: &TestServer,
    method: &str,
    path: &str,
    browser: &Browser,
    host: &str,
) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Cookie: traction_review={}; traction_review_csrf={}\r\nX-CSRF-Token: {}\r\n\
         Content-Length: 0\r\nConnection: close\r\n\r\n",
        browser.session, browser.csrf, browser.csrf
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).await.unwrap();
    text.split_whitespace().nth(1).unwrap().parse().unwrap()
}

async fn snapshot(server: &TestServer) -> Vec<String> {
    let mut out = Vec::new();
    for table in [
        "work_buckets",
        "anchors",
        "triage_decisions",
        "submission_audits",
    ] {
        let text: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text), '[]'::jsonb)::text
             FROM {table} t"
        )))
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert_ne!(text, "[]", "{table} must have a row to compare");
        out.push(text);
    }
    out
}

#[tokio::test]
async fn a_verdict_leaves_buckets_anchors_and_the_triage_decision_untouched() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    let before = snapshot(&server).await;
    for body in [
        approve(),
        json!({ "kind": "deflate", "reasons": ["other_reviewed"], "approved_sec": 1 }),
        json!({ "kind": "flag", "reasons": ["chain_failure"] }),
    ] {
        assert_eq!(
            post(&server, &browser, &bundle, body, true).await.status,
            201
        );
    }
    assert_eq!(snapshot(&server).await, before);
}
