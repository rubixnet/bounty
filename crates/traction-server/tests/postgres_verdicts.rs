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
        frame_static: Default::default(),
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

// ---- Export (spec 5b-4, ticket 12) ----

const NOTE_CANARY: &str = "CANARY-NOTE-7f3a";
const USER_CANARY: &str = "canary-username-9b1c";
const PATH_CANARY: &str = "/home/canary-user/secret-project";

/// Gives the seeded bundle a Linked Repo, a path-like Project, a username
/// and device label, so a leak into the export would show.
async fn plant_canaries(server: &TestServer, bundle: &str, private: bool) {
    let (user, project, device): (String, String, String) =
        sqlx::query_as("SELECT user_id, project_id, device_id FROM bundles WHERE id = $1")
            .bind(bundle)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    sqlx::query("UPDATE users SET display_name = $2 WHERE id = $1")
        .bind(&user)
        .bind(USER_CANARY)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE devices SET label = $2 WHERE id = $1")
        .bind(&device)
        .bind(USER_CANARY)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO projects (user_id, project_id, project_name, root_path, home_relative_path,
                               os_username, updated_at_ms)
         VALUES ($1, $2, $3, $3, $3, $4, 1)",
    )
    .bind(&user)
    .bind(&project)
    .bind(PATH_CANARY)
    .bind(USER_CANARY)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         VALUES ($1, $2, 1, 'octo/public-repo', 1, 1, $3, 1)",
    )
    .bind(&user)
    .bind(&project)
    .bind(private)
    .execute(&server.pool)
    .await
    .unwrap();
}

async fn get_export(server: &TestServer, browser: &Browser, bundle: &str) -> Reply {
    let host = server.base.trim_start_matches("http://").to_owned();
    http(
        "GET",
        format!("{}/v1/review/submissions/{bundle}/export", server.base),
        None,
        browser.headers(&host, false),
        None,
    )
    .await
}

#[tokio::test]
async fn the_export_never_carries_a_note_path_username_or_device_id() {
    let Some(url) = database_url() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config("rev", &["rev"]);
    cfg.export.dir = Some(dir.path().to_string_lossy().into_owned());
    let server = start(&url, cfg, None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    plant_canaries(&server, &bundle, false).await;
    let mut verdict = approve();
    verdict["note"] = NOTE_CANARY.into();
    assert_eq!(
        post(&server, &browser, &bundle, verdict, true).await.status,
        201
    );

    let reply = get_export(&server, &browser, &bundle).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let written = std::fs::read_to_string(dir.path().join("b1.json")).unwrap();
    for text in [&reply.body, &written] {
        for canary in [
            NOTE_CANARY,
            USER_CANARY,
            PATH_CANARY,
            "canary-user",
            "\"owner\"",
            "\"rev\"",
            "d-b1",
            "u-owner",
            "u-rev",
        ] {
            assert!(!text.contains(canary), "{canary} leaked: {text}");
        }
    }
    let value: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(
        value["repo_url"],
        Value::Null,
        "the legacy audit has no pinned repo identity"
    );
    assert_eq!(value["logged_sec"], 100);
    assert_eq!(value["approved_sec"], 100);
    assert_eq!(value["verdict"]["kind"], "approve");
    assert_eq!(value["triage"]["colour"], "yellow");
    assert_eq!(value["engine_id"], "heuristic");
    assert_eq!(value["verification"]["verified"], true);
    assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), value);
    // The note is still stored for the Fraud Squad.
    let note: Option<String> = sqlx::query_scalar("SELECT note FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(note.as_deref(), Some(NOTE_CANARY));
}

#[tokio::test]
async fn the_export_get_needs_a_reviewer_session_and_legacy_repo_links_are_withheld() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let bundle = seed(&server, "owner", "b1").await;
    plant_canaries(&server, &bundle, true).await;
    let path = format!("{}/v1/review/submissions/{bundle}/export", server.base);
    let anon = http("GET", path, None, vec![], None).await;
    assert_eq!(anon.status, 401);
    let browser = sign_in(&server).await;
    let reply = get_export(&server, &browser, &bundle).await;
    assert_eq!(reply.status, 200);
    let value: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(value["repo_url"], Value::Null);
    assert_eq!(value["verdict"], Value::Null);
    assert_eq!(value["approved_sec"], Value::Null);
}

#[tokio::test]
async fn files_are_written_for_the_latest_approve_or_deflate_only_and_stay_idempotent() {
    let Some(url) = database_url() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config("rev", &["rev"]);
    cfg.export.dir = Some(dir.path().to_string_lossy().into_owned());
    let server = start(&url, cfg, None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    let file = dir.path().join("b1.json");

    // A flag writes no file but shows in the GET report.
    let flag = json!({ "kind": "flag", "reasons": ["synthetic_input"] });
    assert_eq!(
        post(&server, &browser, &bundle, flag, true).await.status,
        201
    );
    assert!(!file.exists());
    let report: Value =
        serde_json::from_str(&get_export(&server, &browser, &bundle).await.body).unwrap();
    assert_eq!(report["verdict"]["kind"], "flag");
    assert_eq!(report["approved_hours"], Value::Null);

    // A deflation exports its approved seconds.
    let deflate = json!({ "kind": "deflate", "reasons": ["zero_change_stretch"],
                          "approved_sec": 50 });
    assert_eq!(
        post(&server, &browser, &bundle, deflate, true).await.status,
        201
    );
    let exported: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(exported["approved_sec"], 50);
    assert_eq!(exported["verdict"]["kind"], "deflate");

    // The file is exactly the GET document for the latest Verdict, one file.
    let get = get_export(&server, &browser, &bundle).await.body;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), get);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn a_later_flag_removes_the_stale_file_and_a_new_approve_brings_it_back() {
    let Some(url) = database_url() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config("rev", &["rev"]);
    cfg.export.dir = Some(dir.path().to_string_lossy().into_owned());
    let server = start(&url, cfg, None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    let file = dir.path().join("b1.json");

    let approve = approve();
    assert_eq!(
        post(&server, &browser, &bundle, approve.clone(), true)
            .await
            .status,
        201
    );
    assert!(file.exists());

    let flag = json!({ "kind": "flag", "reasons": ["synthetic_input"] });
    assert_eq!(
        post(&server, &browser, &bundle, flag, true).await.status,
        201
    );
    assert!(!file.exists());

    assert_eq!(
        post(&server, &browser, &bundle, approve, true).await.status,
        201
    );
    let exported: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(exported["verdict"]["kind"], "approve");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

// ---- Unified Projects DB (Airtable) export (spec 5b-4, ticket 13) ----

fn configure_github(cfg: &mut Config, fake: &common::github::FakeGithub, path: &std::path::Path) {
    let key = path.join("github-app-key.pem");
    std::fs::write(&key, common::github::APP_KEY_PEM).unwrap();
    cfg.github.api_base_url = fake.base.clone();
    cfg.github.app_id = common::github::APP_ID.into();
    cfg.github.private_key_file = Some(key.to_string_lossy().into_owned());
}

async fn pin_repo_identity(server: &TestServer, bundle: &str) {
    sqlx::query("UPDATE bundles SET repo_identity = $2 WHERE id = $1")
        .bind(bundle)
        .bind(json!({
            "id": 1296269, "full_name": "octocat/Hello-World",
            "installation_id": 4242, "project_id": "proj"
        }))
        .execute(&server.pool)
        .await
        .unwrap();
}

/// A config with the Airtable exporter pointed at the local fake, its token
/// in a file (never inline).
fn airtable_config(fake: &common::airtable::FakeAirtable, dir: &std::path::Path) -> Config {
    let token = dir.join("airtable-token");
    std::fs::write(&token, common::airtable::TOKEN).unwrap();
    let mut cfg = config("rev", &["rev"]);
    let db = &mut cfg.export.unified_projects_db;
    db.enabled = true;
    db.base_url = fake.base.clone();
    db.base_id = common::airtable::BASE_ID.into();
    db.program = "Traction".into();
    db.token_file = Some(token.to_string_lossy().into_owned());
    cfg
}

#[tokio::test]
async fn the_airtable_request_never_carries_a_note_path_username_or_device_id() {
    let Some(url) = database_url() else { return };
    let fake = common::airtable::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let github = common::github::start().await;
    let mut cfg = airtable_config(&fake, dir.path());
    configure_github(&mut cfg, &github, dir.path());
    let server = start(&url, cfg, Some(fixed_clock(1_795_694_400_000))).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    plant_canaries(&server, &bundle, false).await;
    pin_repo_identity(&server, &bundle).await;
    let mut verdict = approve();
    verdict["note"] = NOTE_CANARY.into();
    assert_eq!(
        post(&server, &browser, &bundle, verdict, true).await.status,
        201
    );

    let sent = fake.all_bodies();
    assert!(!sent.is_empty());
    for canary in [
        NOTE_CANARY,
        USER_CANARY,
        PATH_CANARY,
        "canary-user",
        "owner",
        "rev",
        "d-b1",
        "u-owner",
        "u-rev",
    ] {
        assert!(!sent.contains(canary), "{canary} leaked: {sent}");
    }
    let records = fake.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0]["Code URL"],
        "https://github.com/octocat/Hello-World"
    );
    assert_eq!(records[0]["YSWS-Name"], "Traction");
    // 100 logged seconds, two decimals.
    assert_eq!(records[0]["Hours Spent"], 0.03);
}

#[tokio::test]
async fn airtable_gets_approvals_and_deflations_only_and_a_later_flag_leaves_the_record() {
    let Some(url) = database_url() else { return };
    let fake = common::airtable::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let github = common::github::start().await;
    let mut cfg = airtable_config(&fake, dir.path());
    configure_github(&mut cfg, &github, dir.path());
    let server = start(&url, cfg, Some(fixed_clock(1_795_694_400_000))).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    plant_canaries(&server, &bundle, false).await;
    pin_repo_identity(&server, &bundle).await;

    // A flag first: nothing is sent.
    let flag = json!({ "kind": "flag", "reasons": ["synthetic_input"] });
    assert_eq!(
        post(&server, &browser, &bundle, flag.clone(), true)
            .await
            .status,
        201
    );
    assert_eq!(fake.request_count(), 0);

    // A deflation, then an approval of the same submission: one record.
    let deflate = json!({ "kind": "deflate", "reasons": ["zero_change_stretch"],
                          "approved_sec": 36 });
    assert_eq!(
        post(&server, &browser, &bundle, deflate, true).await.status,
        201
    );
    assert_eq!(fake.records()[0]["Hours Spent"], 0.01);
    assert_eq!(
        post(&server, &browser, &bundle, approve(), true)
            .await
            .status,
        201
    );
    assert_eq!(fake.records().len(), 1);
    assert_eq!(fake.records()[0]["Hours Spent"], 0.03);

    // A later flag sends nothing and deletes nothing.
    let before = fake.request_count();
    assert_eq!(
        post(&server, &browser, &bundle, flag, true).await.status,
        201
    );
    assert_eq!(fake.request_count(), before);
    assert_eq!(fake.records().len(), 1);
}

#[tokio::test]
async fn an_airtable_outage_or_a_private_repo_never_undoes_the_verdict() {
    let Some(url) = database_url() else { return };
    let fake = common::airtable::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let github = common::github::start().await;
    let mut cfg = airtable_config(&fake, dir.path());
    configure_github(&mut cfg, &github, dir.path());
    let server = start(&url, cfg, Some(fixed_clock(1_795_694_400_000))).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "b1").await;
    // A private repo: its URL is withheld, so nothing can be exported.
    plant_canaries(&server, &bundle, true).await;
    pin_repo_identity(&server, &bundle).await;
    *github.state.repo_private.lock().unwrap() = true;
    assert_eq!(
        post(&server, &browser, &bundle, approve(), true)
            .await
            .status,
        201
    );
    assert_eq!(fake.request_count(), 0);

    // Public again, but Airtable is down: the Verdict is stored regardless.
    *github.state.repo_private.lock().unwrap() = false;
    *fake.state.fail_with.lock().unwrap() = vec![503];
    assert_eq!(
        post(&server, &browser, &bundle, approve(), true)
            .await
            .status,
        201
    );
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM verdicts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(stored, 2);
    assert!(fake.records().is_empty());
}

#[tokio::test]
async fn the_triage_colour_check_constraint_carries_the_colour_name() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"]), None).await;
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint
         WHERE conrelid = 'triage_decisions'::regclass AND contype = 'c'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert!(
        names.iter().any(|n| n == "triage_decisions_colour_check"),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.contains("verdict")),
        "stale name in {names:?}"
    );
}

#[tokio::test]
async fn waiting_exports_read_the_latest_verdict_inside_the_bundle_lock() {
    let Some(url) = database_url() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config("rev", &["rev"]);
    cfg.export.dir = Some(dir.path().to_string_lossy().into_owned());
    let server = start(&url, cfg, None).await;
    let browser = sign_in(&server).await;
    let bundle = seed(&server, "owner", "concurrent").await;
    let file = dir.path().join("concurrent.json");
    let mut blocker = server.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 4817))")
        .bind(&bundle)
        .execute(&mut *blocker)
        .await
        .unwrap();
    let wait_count = async |expected| {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let count: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM verdicts WHERE bundle_id = $1")
                        .bind(&bundle)
                        .fetch_one(&server.pool)
                        .await
                        .unwrap();
                if count == expected {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    };
    let (approved, flagged, ()) = tokio::join!(
        post(&server, &browser, &bundle, approve(), true),
        async {
            wait_count(1).await;
            post(
                &server,
                &browser,
                &bundle,
                json!({"kind": "flag", "reasons": ["synthetic_input"]}),
                true,
            )
            .await
        },
        async {
            wait_count(2).await;
            assert!(!file.exists());
            blocker.commit().await.unwrap();
        },
    );
    assert_eq!(approved.status, 201);
    assert_eq!(flagged.status, 201);
    assert!(!file.exists());
}
